#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
source ci/budgets.env
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0

fail() {
    printf 'CI: %s\n' "$*" >&2
    exit 1
}

require_mac() {
    [[ "$(uname -sm)" == "Darwin arm64" ]] || fail "This check requires Apple silicon macOS."
}

audit() (
    local version=0.22.3 platform sha256 name archive tmp
    case "$(uname -sm)" in
        "Darwin arm64")
            platform=aarch64-apple-darwin
            sha256=be9bf38764d7b87998a27cd1897e507161bd6ac18fca12609cb292b6853ba4c9
            ;;
        "Linux x86_64")
            platform=x86_64-unknown-linux-musl
            sha256=f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c
            ;;
        *) fail "No pinned cargo-deny binary for $(uname -sm)." ;;
    esac
    name="cargo-deny-$version-$platform"
    archive="$name.tar.gz"
    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT
    curl --fail --silent --show-error --location --max-time 60 \
        "https://github.com/EmbarkStudios/cargo-deny/releases/download/$version/$archive" \
        -o "$tmp/$archive"
    (cd "$tmp" && printf '%s  %s\n' "$sha256" "$archive" | shasum -a 256 -c -)
    tar -xzf "$tmp/$archive" -C "$tmp" --strip-components=1 "$name/cargo-deny"
    cargo metadata --locked --all-features --format-version 1 | python3 -c '
import json
import sys
from pathlib import Path

metadata = json.load(sys.stdin)
for name in ("hayro", "hayro-syntax"):
    manifest = Path(metadata["workspace_root"], "vendor", name, "Cargo.toml")
    (package,) = (p for p in metadata["packages"]
                  if p["name"] == name and Path(p["manifest_path"]) == manifest)
    package["source"] = "registry+https://github.com/rust-lang/crates.io-index"
json.dump(metadata, sys.stdout)
' > "$tmp/audit-metadata.json"
    "$tmp/cargo-deny" --metadata-path "$tmp/audit-metadata.json" check advisories licenses
)

policy() {
    cargo fmt --all -- --check
    local count
    count="$(cargo tree --color never --locked --all-features --target aarch64-apple-darwin -e normal,build \
        --prefix none --format '{p}' | tail -n +2 | sed 's/ (\*)$//' | sort -u | wc -l | tr -d ' ')"
    printf 'External macOS crates: %s / %s\n' "$count" "$MAX_EXTERNAL_CRATES"
    (( count <= MAX_EXTERNAL_CRATES )) || fail "External crate budget exceeded."
    audit
}

checks() {
    require_mac
    cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
    cargo test --locked --workspace --all-features
}

bundle() {
    require_mac
    local app exe bytes
    app="$(sh scripts/bundle-macos.sh)"
    exe="$app/Contents/MacOS/griffo"
    [[ -x "$exe" && "$(lipo -archs "$exe")" == arm64 ]] || fail "Expected an executable arm64 Mach-O."
    bytes="$(stat -f %z "$exe")"
    printf 'Release executable: %s / %s bytes\n' "$bytes" "$MAX_BINARY_BYTES"
    (( bytes <= MAX_BINARY_BYTES )) || fail "Release executable exceeds $MAX_BINARY_BYTES bytes."

    python3 - "$app" "$exe" <<'PY'
import json
import os
import plistlib
import subprocess
import sys
import tempfile
import time
from pathlib import Path

app, exe = (Path(arg).resolve(strict=True) for arg in sys.argv[1:])
with (app / "Contents/Info.plist").open("rb") as file:
    info = plistlib.load(file)
if (info.get("CFBundlePackageType"), info.get("CFBundleIdentifier"),
        info.get("CFBundleExecutable")) != ("APPL", "com.elevatesoft.griffo", exe.name):
    sys.exit("Invalid Griffo app bundle metadata")
metadata = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"]
))
package = next(p for p in metadata["packages"] if p["name"] == "griffo")
version, _, beta = package["version"].partition("-beta.")
if (info.get("CFBundleShortVersionString"), info.get("CFBundleVersion"),
        info.get("GriffoDisplayVersion")) != (
        version, str(package["metadata"]["griffo"]["build"]),
        f"{version} beta {beta}" if beta else version):
    sys.exit("Bundle version does not match Cargo.toml")
resources = app / "Contents/Resources"
license_dir = resources / "Licenses"
entries = plistlib.loads((license_dir / "Index.plist").read_bytes())
by_name = {entry["Name"]: entry for entry in entries}
if not entries or entries[0]["Name"] != "Griffo" or entries[0]["Version"] != package["version"]:
    sys.exit("Griffo's notice does not match Cargo.toml")
for name in ("Adobe character maps", "Foxit fonts", "Rust standard library", "yoke"):
    if name not in by_name:
        sys.exit(f"Missing notice: {name}")
for entry in entries:
    if not (license_dir / entry["File"]).read_text(encoding="utf-8").strip():
        sys.exit(f'Empty notice: {entry["Name"]}')
if (info.get("CFBundleIconFile"), info.get("CFBundleIconName")) != ("Griffo", "Griffo"):
    sys.exit("Invalid Griffo icon metadata")
if not (resources / "Assets.car").stat().st_size or (resources / "Griffo.icns").read_bytes()[:4] != b"icns":
    sys.exit("Invalid Griffo icon resource")
if not any(doc.get("CFBundleTypeRole") == "Viewer"
           and "com.adobe.pdf" in doc.get("LSItemContentTypes", [])
           for doc in info.get("CFBundleDocumentTypes", [])):
    sys.exit("Griffo is not registered as a PDF viewer in its Info.plist")

with tempfile.TemporaryDirectory(prefix="griffo-ci-") as tmp:
    fixture, marker, log = (Path(tmp, name) for name in ("ci.pdf", "draw", "app.log"))
    stream = b"1 0 1 rg\n0 0 100 100 re f\n"
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources <<>> /Contents 4 0 R >>",
        b"<< /Length %d >>\nstream\n" % len(stream) + stream + b"endstream",
    ]
    pdf = bytearray(b"%PDF-1.4\n")
    xref = b"0000000000 65535 f \n"
    for i, obj in enumerate(objects, 1):
        xref += b"%010d 00000 n \n" % len(pdf)
        pdf += b"%d 0 obj\n" % i + obj + b"\nendobj\n"
    pdf += b"xref\n0 5\n" + xref + b"trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % len(pdf)
    fixture.write_bytes(pdf)
    with log.open("wb") as output:
        start = time.monotonic()
        app_process = subprocess.Popen([exe, fixture], stdout=output, stderr=output,
                                       env=dict(os.environ, GRIFFO_CI_DRAW_MARKER=str(marker)))
        try:
            while time.monotonic() - start < 20:
                code = app_process.poll()
                if code is not None:
                    raise RuntimeError(f"Griffo exited before drawing the PDF (status {code})")
                if marker.exists() and marker.read_bytes() == b"pdf-drawn\n":
                    print(f"PDF drawn after {(time.monotonic() - start) * 1000:.0f} ms (informational)")
                    break
                time.sleep(0.025)
            else:
                raise RuntimeError("Griffo did not draw the PDF fixture within the 20 s hang guard")
            try:
                code = app_process.wait(timeout=1)
            except subprocess.TimeoutExpired:
                print("Griffo remained running after the draw")
            else:
                raise RuntimeError(f"Griffo exited just after drawing the PDF (status {code})")
        except RuntimeError as error:
            print(log.read_text(errors="replace"), file=sys.stderr, end="")
            sys.exit(str(error))
        finally:
            if app_process.poll() is None:
                app_process.terminate()
                try:
                    app_process.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    app_process.kill()
                    app_process.wait()
PY
}

case "${1:-all}" in
    all) require_mac; policy; checks; bundle ;;
    policy) policy ;;
    checks) checks ;;
    bundle) bundle ;;
    *) fail "Usage: bash scripts/ci.sh [all|policy|checks|bundle]" ;;
esac

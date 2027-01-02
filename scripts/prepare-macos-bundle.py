import html
import json
import os
import plistlib
import re
import shutil
import subprocess
import sys
from pathlib import Path


# Published archives omit these texts. Pin each exception to the audited crate version.
OBJC2_MIT = [
    "macos/notices/objc2-LICENSE.md",
    "macos/notices/objc2-MIT.txt",
    "macos/notices/objc2-original-MIT.txt",
]
UPSTREAM_NOTICES = {
    ("alloc-stdlib", "0.2.4"): ("BSD-3-Clause", ["macos/notices/alloc-stdlib-BSD.txt"]),
    ("dispatch2", "0.3.1"): ("MIT", OBJC2_MIT),
    ("objc2", "0.6.5"): ("MIT", OBJC2_MIT),
    ("objc2-app-kit", "0.3.2"): ("MIT", OBJC2_MIT),
    ("objc2-core-foundation", "0.3.2"): ("MIT", OBJC2_MIT),
    ("objc2-encode", "4.1.0"): ("MIT", OBJC2_MIT),
    ("objc2-foundation", "0.3.2"): ("MIT", OBJC2_MIT),
}
LICENSES = {"MIT": "MIT", "BSD-3-Clause": "BSD-3-Clause", "Apache-2.0": "APACHE",
            "Unicode-3.0": "Unicode-3.0", "Zlib": "ZLIB"}
EMBEDDED = {
    "hayro-cmap": ("Adobe character maps", "BSD 3-Clause", "assets/LICENSE.txt"),
    "hayro-font": ("Foxit fonts", "BSD 3-Clause", "assets/LICENSE_FOXIT"),
    "hayro-interpret": ("Hayro color profiles", "CC0 1.0", "assets/CGATS_LICENSE.txt"),
    "hayro-jpeg2000": ("Hayro JPEG 2000 color profile", "CC0 1.0", "assets/LICENSE.txt"),
}


def runtime_packages(target, metadata):
    tree = subprocess.check_output(
        ["cargo", "tree", "--color", "never", "--locked", "--target", target,
         "--edges", "normal,no-proc-macro", "--prefix", "none", "--format", "{p}"],
        text=True,
    )
    for name, version in sorted({tuple(line.split()[:2]) for line in tree.splitlines()}):
        matches = [p for p in metadata["packages"]
                   if (p["name"], "v" + p["version"]) == (name, version)]
        if len(matches) != 1:
            sys.exit(f"Cannot identify locked package {name} {version} unambiguously")
        yield matches[0]


def notice_files(package):
    key = package["name"], package["version"]
    root = Path(package["manifest_path"]).parent
    expression = (package["license"] or "").replace("/", " OR ")
    alternatives = [part.strip() for part in expression.split(" OR ")]
    preferred = list(LICENSES) + ["BSD-3-Clause AND MIT"]
    chosen = next((license for license in preferred if license in alternatives), None)
    if key == ("brotli-decompressor", "5.0.3") and expression == "BSD-3-Clause OR MIT":
        chosen = "BSD-3-Clause"
    if chosen is None:
        sys.exit(f"Review unhandled license for {' '.join(key)}: {expression}")

    if key in UPSTREAM_NOTICES:
        expected, paths = UPSTREAM_NOTICES[key]
        if chosen != expected:
            sys.exit(f"Review notice override for {' '.join(key)}: {expression}")
        return chosen, list(map(Path, paths))

    paths = []
    for license in chosen.split(" AND "):
        stem = LICENSES[license]
        files = sorted(p for p in root.glob("LICENSE*") if p.is_file())
        specific = [p for p in files if re.fullmatch(
            rf"LICENSE[-_.]{re.escape(stem)}(?:\.(?:txt|md))?", p.name, re.IGNORECASE)]
        generic = [p for p in files if p.name in {"LICENSE", "LICENSE.txt", "LICENSE.md"}]
        declared = package["license_file"]
        matches = specific or ([root / declared] if declared else generic)
        if not matches or (not specific and " AND " in chosen):
            sys.exit(f"Missing {license} notice for {' '.join(key)}")
        paths.extend(matches)
        paths.extend(generic)

    paths.extend(p for p in root.iterdir() if p.is_file()
                 and re.match(r"^(NOTICE|COPYING|COPYRIGHT)(?:$|[._-])", p.name))
    embedded = EMBEDDED.get(package["name"])
    paths.extend(p for p in (root / "assets").rglob("*") if p.is_file()
                 and re.search(r"(?:^|[._-])(LICENSE|NOTICE|COPYRIGHT|COPYING)(?:$|[._-])", p.name)
                 and (embedded is None or p != root / embedded[2]))
    return chosen, sorted(set(paths))


def rust_notices(omit=()):
    rustc = os.environ.get("RUSTC", "rustc")
    version = subprocess.check_output([rustc, "--version"], text=True).split()[1]
    sysroot = Path(subprocess.check_output([rustc, "--print", "sysroot"], text=True).strip())
    for docs in ("share/doc/rust", "share/doc/rustc"):
        root = sysroot / docs
        report = root / "COPYRIGHT-library.html"
        if report.is_file():
            break
    else:
        sys.exit("The active Rust toolchain is missing its standard library copyright report")

    body = report.read_text(encoding="utf-8").partition("<body>")[2]
    licenses = {"MIT", "Apache-2.0"}
    for expression in re.findall(r"<b>License:</b>\s*([^<]+)", body):
        licenses.update(re.findall(r"[\w.-]+", expression))
    body = re.sub(r"</(?:p|h[1-6]|summary)>", "\n\n", body)
    body = re.sub(r"<li>", "\n- ", body)
    texts = [html.unescape(re.sub(r"<[^>]+>", "", body)).strip()]
    for license in sorted(licenses - {"AND", "OR", "WITH"} - set(omit)):
        path = {"MIT": sysroot / "LICENSE-MIT", "Apache-2.0": sysroot / "LICENSE-APACHE"}.get(license)
        if path is None or not path.is_file():
            path = root / "licenses" / f"{license}.txt"
        texts.append(path.read_text(encoding="utf-8"))
    return version, texts


def reflow(text):
    text = re.sub(r"(?m)^[ \t]*// ?", "", text.strip())
    paragraphs = []
    for block in re.split(r"\n\s*\n", text):
        lines = []
        for line in block.splitlines():
            line = line.strip()
            if not line:
                continue
            if not lines or re.match(r"(?i)^(copyright\b|©|[-*#]\s|\d+[.)]\s|\([a-z0-9]+\)\s)", line):
                lines.append(line)
            else:
                lines[-1] += " " + line
        if lines:
            paragraphs.append("\n".join(lines))
    return "\n\n".join(paragraphs)


def write_notices(resources, packages, standard_library_notices=rust_notices):
    directory = resources / "Licenses"
    entries = []
    if directory.exists():
        shutil.rmtree(directory)
    directory.mkdir()

    def add(name, license, stem, texts, version=None):
        filename = stem + ".txt"
        texts = [reflow(text) for text in texts]
        if not texts or not all(texts):
            sys.exit(f"Empty license notice: {name}")
        (directory / filename).write_text("\n\n".join(dict.fromkeys(texts)) + "\n", encoding="utf-8")
        entry = {"Name": name, "License": license, "File": filename}
        if version is not None:
            entry["Version"] = version
        entries.append(entry)

    for package in packages:
        license, paths = notice_files(package)
        if license == "BSD-3-Clause AND MIT":
            license = "MIT AND BSD"
        label = (license.replace("BSD-", "BSD ").replace("Apache-", "Apache ")
                 .replace("Unicode-", "Unicode ").replace(" AND ", " and "))
        name, version = package["name"], package["version"]
        add("Griffo" if name == "griffo" else name, label, f"{name}-{version}",
            [path.read_text(encoding="utf-8") for path in paths], version)
        if name in EMBEDDED:
            asset, label, path = EMBEDDED[name]
            source = Path(package["manifest_path"]).parent / path
            add(asset, label, f"{name}-{version}-assets", [source.read_text(encoding="utf-8")])
    fonts = Path(__file__).parent.parent / "assets/fonts"
    add("JetBrains Mono", "SIL OFL 1.1", "jetbrains-mono",
        [(fonts / "JetBrainsMono-OFL.txt").read_text(encoding="utf-8")])
    add("STIX Two Math", "SIL OFL 1.1", "stix-two-math",
        [(fonts / "STIXTwoMath-OFL.txt").read_text(encoding="utf-8")])
    rust_version, rust_texts = standard_library_notices()
    add("Rust standard library", "MIT or Apache 2.0", "rust-std", rust_texts, rust_version)
    entries.sort(key=lambda entry: (entry["Name"] != "Griffo", entry["Name"].casefold()))
    with (directory / "Index.plist").open("wb") as index:
        plistlib.dump(entries, index)


def main(target, app):
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--filter-platform", target, "--format-version", "1"]
    ))
    root = next(p for p in metadata["packages"] if p["id"] == metadata["resolve"]["root"])
    version = re.fullmatch(r"(\d+\.\d+\.\d+)(?:-beta\.([1-9][0-9]*))?", root["version"])
    build = root["metadata"]["griffo"]["build"]
    if version is None or type(build) is not int or not 1 <= build <= 9999:
        sys.exit("Cargo.toml needs version X.Y.Z[-beta.N] and a build integer from 1 to 9999")
    short, beta = version.groups()
    with Path("macos/Info.plist").open("rb") as source:
        info = plistlib.load(source)
    info.update(
        CFBundleShortVersionString=short,
        CFBundleVersion=str(build),
        GriffoDisplayVersion=f"{short} beta {beta}" if beta else short,
    )
    contents = Path(app) / "Contents"
    resources = contents / "Resources"
    write_notices(resources, runtime_packages(target, metadata))
    with (contents / "Info.plist").open("wb") as dest:
        plistlib.dump(info, dest)


if __name__ == "__main__":
    main(*sys.argv[1:])

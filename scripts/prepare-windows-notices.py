import html
import json
import os
import plistlib
import re
import runpy
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path


def rust_notices():
    rustc = os.environ.get("RUSTC", "rustc")
    version = subprocess.check_output([rustc, "--version"], text=True).split()[1]
    sysroot = Path(subprocess.check_output([rustc, "--print", "sysroot"], text=True).strip())
    folder = sysroot / "share/doc/rust"
    report = (folder / "COPYRIGHT-library.html").read_text(encoding="utf-8")
    body = report.partition("<body>")[2]
    if not body:
        raise ValueError("Rust standard-library copyright report has no body")
    body = re.sub(r"</(?:p|h[1-6]|summary|pre)>", "\n\n", body)
    body = re.sub(r"<li>", "\n- ", body)
    texts = [html.unescape(re.sub(r"<[^>]+>", "", body)).strip()]
    for name in ("MIT.txt", "Apache-2.0.txt"):
        texts.append((folder / "licenses" / name).read_text(encoding="utf-8"))
    return version, texts


def main(target, output):
    shared = runpy.run_path(str(Path(__file__).with_name("prepare-macos-bundle.py")))
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--filter-platform", target, "--format-version", "1"]
    ))
    packages = shared["runtime_packages"](target, metadata)
    output = Path(output)
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        shared["write_notices"](root, packages, rust_notices)
        notices = root / "Licenses"
        entries = plistlib.loads((notices / "Index.plist").read_bytes())
        lines = []
        with zipfile.ZipFile(output, "w", compression=zipfile.ZIP_DEFLATED) as archive:
            def add(filename, data):
                info = zipfile.ZipInfo(filename)
                archive.writestr(info, data, compress_type=zipfile.ZIP_DEFLATED)

            for entry in entries:
                filename = entry["File"]
                lines.append("\t".join((entry["Name"], entry["License"], filename)))
                add(filename, (notices / filename).read_bytes())
            add("index.tsv", "\n".join(lines).encode("utf-8"))
    print(f"Embedded notices: {len(entries)} entries")


if __name__ == "__main__":
    main(*sys.argv[1:])

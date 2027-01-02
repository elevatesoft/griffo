import html
import json
import os
import plistlib
import re
import runpy
import struct
import subprocess
import sys
import tempfile
import zlib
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


def packed_notices(entries, notices):
    texts = {}
    lines = []
    for entry in entries:
        name, license, filename = (entry[key] for key in ("Name", "License", "File"))
        if any(set(field) & {"\t", "\r", "\n"} for field in (name, license, filename)):
            raise ValueError(f"Invalid Windows notice metadata: {name!r}")
        text = (notices / filename).read_bytes()
        text.decode("utf-8")
        number = texts.setdefault(text, len(texts))
        lines.append(f"{name}\t{license}\t{filename}\t{number}")

    def record(data):
        return struct.pack("<I", len(data)) + data

    raw = record("\n".join(lines).encode("utf-8")) + b"".join(map(record, texts))
    if len(raw) > 4 * 1024 * 1024:
        raise ValueError("Windows notice data exceeds its decompression limit")
    return zlib.compress(raw, 9), len(texts)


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
        packed, unique = packed_notices(entries, notices)
        output.write_bytes(packed)
    print(f"Embedded notices: {len(entries)} entries, {unique} distinct texts ({len(packed)} bytes)")


if __name__ == "__main__":
    main(*sys.argv[1:])

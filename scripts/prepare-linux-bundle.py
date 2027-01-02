import importlib.util
import json
import re
import shutil
import subprocess
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
TARGET = "x86_64-unknown-linux-gnu"
# The Linux toolchain does not ship these texts. The first three are only ever alternatives to
# MIT or Apache-2.0, the copyright report prints both Zlib notices in full, and the one MPL-2.0
# crate (fortanix-sgx-abi) is not built for this target.
RUST_OMIT = {"BSL-1.0", "LGPL-2.1-or-later", "Unlicense", "Zlib", "MPL-2.0"}


def prepare(destination):
    spec = importlib.util.spec_from_file_location(
        "notice_tools", ROOT / "scripts/prepare-macos-bundle.py"
    )
    tools = importlib.util.module_from_spec(spec)
    sys.dont_write_bytecode = True
    spec.loader.exec_module(tools)

    metadata = json.loads(subprocess.check_output([
        "cargo", "metadata", "--offline", "--locked", "--filter-platform", TARGET,
        "--format-version", "1",
    ]))
    entries = []
    notices = destination / "share/griffo/licenses"
    notices.mkdir(parents=True, exist_ok=True)

    def add(name, version, label, filename, texts):
        text = "\n\n".join(dict.fromkeys(tools.reflow(t) for t in texts))
        if not text.strip():
            sys.exit(f"Empty notice for {name} {version}")
        (notices / filename).write_text(text + "\n", encoding="utf-8")
        entries.append((name, version, label, filename))

    for package in tools.runtime_packages(TARGET, metadata):
        name, version = package["name"], package["version"]
        license, paths = tools.notice_files(package)
        if license == "BSD-3-Clause AND MIT":
            license = "MIT AND BSD"
        label = re.sub(r"\b(BSD|Apache|Unicode)-", r"\1 ", license).replace(" AND ", " and ")
        add("Griffo" if name == "griffo" else name, version, label, f"{name}-{version}.txt",
            [path.read_text(encoding="utf-8") for path in paths])
        if asset := tools.EMBEDDED.get(name):
            asset_name, asset_label, path = asset
            source = Path(package["manifest_path"]).parent / path
            add(asset_name, "", asset_label, f"{name}-{version}-assets.txt",
                [source.read_text(encoding="utf-8")])
    version, texts = tools.rust_notices(RUST_OMIT)
    add("Rust standard library", version, "MIT or Apache 2.0", "rust-std.txt", texts)
    fonts = ROOT / "assets/fonts"
    add("JetBrains Mono", "", "SIL Open Font License 1.1", "jetbrains-mono.txt",
        [(fonts / "JetBrainsMono-OFL.txt").read_text(encoding="utf-8")])
    add("STIX Two Math", "", "SIL Open Font License 1.1", "stix-two-math.txt",
        [(fonts / "STIXTwoMath-OFL.txt").read_text(encoding="utf-8")])
    entries.sort(key=lambda row: (row[0] != "Griffo", row[0].casefold(), row[1]))
    (notices / "index.tsv").write_text(
        "".join("\t".join(row) + "\n" for row in entries), encoding="utf-8"
    )
    assets = ROOT / "linux"
    applications = destination / "share/applications"
    applications.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(assets / "com.elevatesoft.Griffo.desktop",
                    applications / "com.elevatesoft.Griffo.desktop")
    shutil.copytree(assets / "hicolor", destination / "share/icons/hicolor", dirs_exist_ok=True)


if __name__ == "__main__":
    import os

    if len(sys.argv) != 2:
        sys.exit("Usage: python3 scripts/prepare-linux-bundle.py STAGING_PREFIX")
    prefix = Path(sys.argv[1]).resolve()
    os.chdir(ROOT)
    os.environ["CARGO_NET_OFFLINE"] = "true"
    prepare(prefix)

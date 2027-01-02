#!/bin/bash
# Builds Griffo-<version>-linux-x86_64.tar.gz. Run it on x86_64 Linux with GTK 4.14 or later.
set -euo pipefail

cd "$(dirname "$0")/.."
source ci/budgets.env
target=x86_64-unknown-linux-gnu
build=${CARGO_TARGET_DIR:-target}
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
name=Griffo-$version-linux-x86_64

cargo build --locked --target "$target" --profile linux-release
binary=$build/$target/linux-release/griffo
size=$(stat -c %s "$binary")
if (( size > MAX_BINARY_BYTES )); then
    echo "Linux executable is $size bytes; limit is $MAX_BINARY_BYTES bytes" >&2
    exit 1
fi
echo "Linux executable: $size bytes"

rm -rf "${build:?}/$name" "$build/$name.tar.gz"
install -Dm755 "$binary" "$build/$name/bin/griffo"
python3 scripts/prepare-linux-bundle.py "$build/$name"
cat > "$build/$name/README.txt" <<END
Griffo $version for Linux (x86_64). Needs GTK 4.14 or later.

Run bin/griffo from this folder, or install it for your user:

    mkdir -p ~/.local
    cp -r bin share ~/.local/

Your desktop then lists Griffo if ~/.local/bin is in your PATH.
To find it under Open With too, run:

    update-desktop-database ~/.local/share/applications
END
tar --sort=name --owner=0 --group=0 --numeric-owner -C "$build" -czf "$build/$name.tar.gz" "$name"
echo "$build/$name.tar.gz"

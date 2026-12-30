#!/bin/sh
set -eu

case "$(uname -sm)" in
    'Darwin arm64') ;;
    *) echo "Griffo.app must be built on an Apple silicon Mac." >&2; exit 1 ;;
esac

cd "$(dirname "$0")/.."
target=aarch64-apple-darwin
for asset in macos/Assets.car macos/Griffo.icns; do
    [ -s "$asset" ] || { printf 'Missing approved app icon resource: %s\n' "$asset" >&2; exit 1; }
done
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
export MACOSX_DEPLOYMENT_TARGET="$(plutil -extract LSMinimumSystemVersion raw macos/Info.plist)"
cargo build --locked --release --target "$target"

app="${1:-$CARGO_TARGET_DIR/bundle}/Griffo.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m 755 "$CARGO_TARGET_DIR/$target/release/griffo" "$app/Contents/MacOS/griffo"
install -m 644 macos/Assets.car macos/Griffo.icns "$app/Contents/Resources/"
python3 scripts/prepare-macos-bundle.py "$target" "$app"
plutil -lint "$app/Contents/Info.plist" >/dev/null
printf '%s\n' "$app"

#!/bin/sh
set -eu

case "$(uname -s)" in
    Darwin) ;;
    *) echo "Griffo.app must be built on macOS." >&2; exit 1 ;;
esac

cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-14.0}"
cargo build --locked --release

app="$CARGO_TARGET_DIR/bundle/Griffo.app"
mkdir -p "$app/Contents/MacOS"
install -m 755 "$CARGO_TARGET_DIR/release/griffo" "$app/Contents/MacOS/griffo"
install -m 644 macos/Info.plist "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist" >/dev/null
printf '%s\n' "$app"

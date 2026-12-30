#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/../.."
target=x86_64-unknown-linux-gnu
rust=1.100.0

if [[ "$(uname -s)" != Linux || "$(uname -m)" != x86_64 ]]; then
    echo "Use an x86_64 Ubuntu 24.04 environment for this setup." >&2
    exit 1
fi
if ! grep -Fxq 'channel = "'"$rust"'"' rust-toolchain.toml; then
    echo "Update this setup to match the repository's Rust pin." >&2
    exit 1
fi
if ! grep -Fxq 'name = "gtk4-sys"' Cargo.lock; then
    echo "Use the Linux handoff checkout that contains the GTK shell." >&2
    exit 1
fi

admin=()
if (( EUID != 0 )); then
    admin=(sudo -n)
fi
"${admin[@]}" apt-get -o Acquire::Retries=3 update
"${admin[@]}" env DEBIAN_FRONTEND=noninteractive apt-get -o Acquire::Retries=3 \
    install -y --no-install-recommends \
    build-essential binutils ca-certificates curl file pkg-config libgtk-4-dev librsvg2-common \
    xvfb xauth x11-utils xdotool weston dbus-x11 imagemagick python3-pil \
    fonts-cantarell fonts-inter fonts-noto-core xdg-utils
pkg-config --atleast-version=4.14 gtk4

export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
if ! command -v rustup >/dev/null; then
    installer="$(mktemp)"
    trap 'rm -f "$installer"' EXIT
    curl --proto '=https' --tlsv1.2 -fsSL --retry 3 https://sh.rustup.rs -o "$installer"
    sh "$installer" -y --profile minimal --default-toolchain none --no-modify-path
fi
rustup toolchain install "$rust" --profile minimal --component rustfmt,clippy --target "$target"

CARGO_NET_OFFLINE=false CARGO_NET_RETRY=3 cargo +"$rust" fetch --locked --target "$target"
cargo +"$rust" fetch --offline --locked --target "$target"
cargo +"$rust" tree --offline --locked --target "$target" -e normal,build >/dev/null
rustup run "$rust" rustc --version
printf 'Ready for locked, offline Linux builds. GTK %s\n' "$(pkg-config --modversion gtk4)"

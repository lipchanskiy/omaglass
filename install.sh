#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

echo "Building OmaGlass (release)..."
cargo build --release --manifest-path "$ROOT/Cargo.toml"

mkdir -p "$HOME/.local/bin"
ln -sf "$ROOT/target/release/omaglass" "$HOME/.local/bin/omaglass"
ln -sf "$ROOT/target/release/omaglassd" "$HOME/.local/bin/omaglassd"

PLUGIN_DIR="$HOME/.config/omarchy/plugins/lipchanskiy.omaglass"
rm -rf "$PLUGIN_DIR"
cp -r "$ROOT/omarchy-plugin" "$PLUGIN_DIR"

omarchy plugin validate "$PLUGIN_DIR"
omarchy-shell shell reloadPlugins >/dev/null 2>&1 || true

echo "Installed ~/.local/bin/omaglass, ~/.local/bin/omaglassd, and $PLUGIN_DIR"

#!/bin/sh
# Vendored Cargo sources so a Flatpak can build offline (Flathub-style).
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"

echo "==> cargo vendor -> flatpak/vendor"
cargo vendor --manifest-path "$ROOT/src-tauri/Cargo.toml" "$ROOT/flatpak/vendor"

echo
echo "Fuentes vendorizadas en flatpak/vendor."
echo "Apunta Cargo a ellas en src-tauri/.cargo/config.toml (o .cargo/config.toml):"
echo
echo '  [source.crates-io]'
echo '  replace-with = "vendored-sources"'
echo
echo '  [source.vendored-sources]'
echo '  directory = "flatpak/vendor"        # relativo a .cargo; ajusta si es necesario'
echo
echo "Despues: flatpak-builder --disable-network ..."

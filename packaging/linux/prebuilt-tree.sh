#!/usr/bin/env bash
# prebuilt-tree.sh — plain binary + desktop entry + icons of a release build, for the pacman and .rpm packages:
# <dest>/{neuron, neuron.desktop, icons/<size>.png}.
#
# Usage: packaging/linux/prebuilt-tree.sh <repo-root> <dest-dir>   (after `npm run tauri build`)
set -euo pipefail

root="${1:?usage: prebuilt-tree.sh <repo-root> <dest-dir>}"
dest="${2:?missing destination}"
[ -x "$root/src-tauri/target/release/neuron" ] || { echo "prebuilt-tree: build Neuron first" >&2; exit 2; }
mkdir -p "$dest/icons"
cp "$root/src-tauri/target/release/neuron" "$dest/"
cp "$root/packaging/arch/neuron.desktop" "$dest/"
cp "$root/LICENSE" "$dest/"
icons="$root/src-tauri/icons"
cp "$icons/32x32.png" "$dest/icons/32.png"
cp "$icons/64x64.png" "$dest/icons/64.png"
cp "$icons/128x128.png" "$dest/icons/128.png"
cp "$icons/128x128@2x.png" "$dest/icons/256.png"
cp "$icons/icon.png" "$dest/icons/512.png"

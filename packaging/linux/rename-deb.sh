#!/usr/bin/env bash
# rename-deb.sh — renames the .deb Tauri builds (`neuron`, after the product name) to `neuron-desktop`, in place.
#
# Debian and Ubuntu ship an unrelated `neuron` package (NEURON neuroscience simulator, version 8.x): with our
# `neuron` 0.x installed, `apt upgrade` « upgraded » Neuron to it (issue #15). `Replaces: neuron (<< 1.0)` lets this
# package take over the files of the former `neuron` package (same paths), which then disappears from dpkg, without
# conflicting with the simulator.
#
# Usage: packaging/linux/rename-deb.sh <file.deb>
set -euo pipefail

NEW_NAME=neuron-desktop
deb="${1:?usage: rename-deb.sh <file.deb>}"
[ -f "$deb" ] || { echo "rename-deb: file not found: $deb" >&2; exit 2; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
dpkg-deb -R "$deb" "$work/pkg"
control="$work/pkg/DEBIAN/control"
grep -q '^Package: ' "$control" || { echo "rename-deb: no Package field in $deb" >&2; exit 1; }
sed -i "s/^Package: .*/Package: $NEW_NAME/" "$control"
# Former package name, Neuron 0.x only (the simulator is 8.x).
sed -i '/^Replaces: /d; /^Breaks: /d' "$control"
printf 'Replaces: neuron (<< 1.0)\n' >>"$control"
dpkg-deb --root-owner-group -Zxz -b "$work/pkg" "$work/out.deb" >/dev/null
mv -f "$work/out.deb" "$deb"
dpkg-deb -f "$deb" Package Version Replaces

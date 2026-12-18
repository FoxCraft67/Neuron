#!/usr/bin/env bash
# build-rpm.sh — builds the `neuron-desktop` .rpm from the prebuilt tree (the one the pacman package uses:
# <dir>/{neuron, neuron.desktop, icons/<size>.png}).
#
# Not Tauri's .rpm: it is named after the product (`neuron`), and Fedora ships an unrelated `neuron` package (NEURON
# neuroscience simulator, 8.x) that `dnf upgrade` installed over Neuron 0.x (issue #15). `Obsoletes: neuron < 1.0`
# removes the former Neuron package when this one is installed, without touching the simulator.
#
# Usage: packaging/linux/build-rpm.sh <tree-dir> <version> <arch: x86_64|aarch64> <out.rpm>
set -euo pipefail

tree="${1:?usage: build-rpm.sh <tree-dir> <version> <arch> <out.rpm>}"
version="${2:?missing version}"
arch="${3:?missing arch}"
out="${4:?missing output file}"
[ -x "$tree/neuron" ] || { echo "build-rpm: $tree/neuron not found" >&2; exit 2; }
tree="$(cd "$tree" && pwd)"
# rpm versions: no '-' (pre-release suffixes become '~', sorted before the release).
rpm_version="${version//-/\~}"

top="$(mktemp -d)"
trap 'rm -rf "$top"' EXIT
mkdir -p "$top"/{BUILD,RPMS,SOURCES,SPECS,SRPMS}
cat >"$top/SPECS/neuron-desktop.spec" <<SPEC
Name:           neuron-desktop
Version:        $rpm_version
Release:        1
Summary:        Desktop cockpit for your command-line AI agents
License:        MIT
URL:            https://github.com/Kwinzz/Neuron
BuildArch:      $arch
Requires:       webkit2gtk4.1, libappindicator-gtk3, gtk3
Obsoletes:      neuron < 1.0
AutoReqProv:    no

%global debug_package %{nil}
%global __os_install_post %{nil}
%define _build_id_links none

%description
Neuron drives Claude Code, Antigravity, Codex and other AI agent CLIs from a single interface: chats, shared
memory, quotas, notifications and a quick prompt from any app.

%install
install -Dm755 "$tree/neuron" "%{buildroot}/usr/bin/neuron"
install -Dm644 "$tree/neuron.desktop" "%{buildroot}/usr/share/applications/neuron.desktop"
for size in 32 64 128 256 512; do
  install -Dm644 "$tree/icons/\$size.png" "%{buildroot}/usr/share/icons/hicolor/\${size}x\${size}/apps/neuron.png"
done
install -Dm644 "$tree/LICENSE" "%{buildroot}/usr/share/licenses/neuron-desktop/LICENSE"

%files
/usr/bin/neuron
/usr/share/applications/neuron.desktop
/usr/share/icons/hicolor/*/apps/neuron.png
%license /usr/share/licenses/neuron-desktop/LICENSE
SPEC

rpmbuild --quiet -bb --target "$arch" --define "_topdir $top" "$top/SPECS/neuron-desktop.spec" >/dev/null
built="$(find "$top/RPMS" -name '*.rpm' | head -n1)"
[ -n "$built" ] || { echo "build-rpm: rpmbuild produced no package" >&2; exit 1; }
mkdir -p "$(dirname "$out")"
cp "$built" "$out"
rpm -qp --qf '%{NAME} %{VERSION}-%{RELEASE} %{ARCH}\n' "$out"

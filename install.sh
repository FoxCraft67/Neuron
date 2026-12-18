#!/usr/bin/env bash
# Neuron — automatic install on Linux / installation automatique sous Linux.
#
#   curl -fsSL https://raw.githubusercontent.com/Kwinzz/Neuron/main/install.sh | bash
#
# Already installed? The script offers to update, reinstall or uninstall.
# Non-interactive:  ... | bash -s -- --install | --update | --reinstall | --uninstall  [--yes] [--lang en|fr]
#                   [--from-source]
#
# Installs the package built by GitHub for the last commit of main (pre-release `main-build`: pacman package on
# Arch x86_64, .deb on Debian / Ubuntu, .rpm on Fedora; x86_64 and aarch64), in a few seconds. Builds from source
# (packaging/arch/PKGBUILD, or Tauri for .deb / .rpm) when there is none for this machine, with --from-source or
# with NEURON_BRANCH. The language chosen here is Neuron's interface language at first launch
# (~/.config/neuron/language).

set -euo pipefail

REPO_URL="https://github.com/Kwinzz/Neuron.git"
# NEURON_BRANCH=<branch>: build another branch, for a test. Updates always come back to main.
BRANCH="${NEURON_BRANCH:-main}"
SRC_DIR="${NEURON_SRC_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/neuron-src}"
PREBUILT_URL="https://github.com/Kwinzz/Neuron/releases/download/main-build"
# commit=<installed commit> / method=prebuilt|source: read by `neuron update` (compared with main).
INSTALL_STATE="${XDG_CONFIG_HOME:-$HOME/.config}/neuron/install"
FROM_SOURCE="${NEURON_FROM_SOURCE:-0}"
if [ -n "${NEURON_BRANCH:-}" ] && [ "$NEURON_BRANCH" != main ]; then FROM_SOURCE=1; fi
NODE_MIN_MAJOR=20
NODE_MIN_MINOR=19

ACTION=""
ASSUME_YES=0
UI_LANG=""
expect_lang=0
for arg in "$@"; do
  if [ "$expect_lang" = 1 ]; then
    UI_LANG="$arg"
    expect_lang=0
    continue
  fi
  case "$arg" in
    --install) ACTION=install ;;
    --update) ACTION=update ;;
    --reinstall) ACTION=reinstall ;;
    --uninstall) ACTION=uninstall ;;
    -y | --yes) ASSUME_YES=1 ;;
    --from-source) FROM_SOURCE=1 ;;
    --lang) expect_lang=1 ;;
    --lang=*) UI_LANG="${arg#--lang=}" ;;
    -h | --help)
      cat <<'EOF'
Neuron — automatic install on Linux / installation automatique sous Linux.

  curl -fsSL https://raw.githubusercontent.com/Kwinzz/Neuron/main/install.sh | bash

Already installed? The script offers to update, reinstall or uninstall.
Non-interactive:
  ... | bash -s -- --install | --update | --reinstall | --uninstall [--yes] [--lang en|fr] [--from-source]

Env overrides: NEURON_BRANCH=<branch>, NEURON_SRC_DIR=<dir>, NEURON_FROM_SOURCE=1.
EOF
      exit 0
      ;;
    *)
      echo "Unknown option / option inconnue: $arg" >&2
      exit 2
      ;;
  esac
done
if [ "$expect_lang" = 1 ]; then
  echo "Missing value for --lang / valeur manquante pour --lang (expected: en or fr)" >&2
  exit 2
fi

TMP_DIRS=()
cleanup_tmp_dirs() {
  local d
  for d in "${TMP_DIRS[@]:-}"; do
    [ -n "$d" ] && rm -rf "$d"
  done
}
trap cleanup_tmp_dirs EXIT

# ---------------------------------------------------------------- output

if [ -t 1 ]; then
  BOLD=$'\033[1m' DIM=$'\033[2m' RED=$'\033[31m' GREEN=$'\033[32m' YELLOW=$'\033[33m' CYAN=$'\033[36m' RESET=$'\033[0m'
else
  BOLD="" DIM="" RED="" GREEN="" YELLOW="" CYAN="" RESET=""
fi
step() { printf '\n%s==>%s %s%s%s\n' "$CYAN" "$RESET" "$BOLD" "$*" "$RESET"; }
info() { printf '    %s\n' "$*"; }
ok() { printf '%s✓%s %s\n' "$GREEN" "$RESET" "$*"; }
warn() { printf '%s!%s %s\n' "$YELLOW" "$RESET" "$*" >&2; }
die() {
  printf '%s✗ %s%s\n' "$RED" "$*" "$RESET" >&2
  exit 1
}

# Often run as `curl | bash`: answers are read from the terminal, not from stdin.
TTY=""
if [ -r /dev/tty ] && { : </dev/tty; } 2>/dev/null; then
  TTY=/dev/tty
fi

# ---------------------------------------------------------------- language

# Default: the language chosen at a previous install, else asked (interactive) with the system's as default.
LANG_FILE="${XDG_CONFIG_HOME:-$HOME/.config}/neuron/language"
if [ -z "$UI_LANG" ] && [ -r "$LANG_FILE" ]; then
  UI_LANG="$(head -n1 "$LANG_FILE")"
fi
sys_lang="${LC_ALL:-${LC_MESSAGES:-${LANG:-}}}"
case "${sys_lang,,}" in fr*) default_lang=fr ;; *) default_lang=en ;; esac
case "${UI_LANG,,}" in
  fr*) UI_LANG=fr ;;
  en*) UI_LANG=en ;;
  *)
    UI_LANG="$default_lang"
    if [ -n "$TTY" ] && [ "$ASSUME_YES" != 1 ]; then
      if [ "$default_lang" = fr ]; then def_choice=2; else def_choice=1; fi
      printf '%sNeuron%s — Language / Langue\n  1) English\n  2) Français\n%s?%s [%s] ' \
        "$BOLD" "$RESET" "$CYAN" "$RESET" "$def_choice" >"$TTY"
      read -r lang_choice <"$TTY" || lang_choice=""
      case "${lang_choice:-$def_choice}" in 2 | fr* | FR*) UI_LANG=fr ;; *) UI_LANG=en ;; esac
    fi
    ;;
esac

# m "Français" "English" → the message in the chosen language.
m() { if [ "$UI_LANG" = fr ]; then printf '%s' "$1"; else printf '%s' "$2"; fi; }

# ask "Question" [default y|n] → 0 = yes
ask() {
  local question="$1" default="${2:-y}" answer hint
  if [ "$ASSUME_YES" = 1 ]; then return 0; fi
  if [ -z "$TTY" ]; then [ "$default" = y ]; return; fi
  if [ "$default" = y ]; then hint="$(m "[O/n]" "[Y/n]")"; else hint="$(m "[o/N]" "[y/N]")"; fi
  printf '%s?%s %s %s ' "$CYAN" "$RESET" "$question" "$hint" >"$TTY"
  read -r answer <"$TTY" || answer=""
  case "${answer,,}" in
    "") [ "$default" = y ] ;;
    o | oui | y | yes) return 0 ;;
    *) return 1 ;;
  esac
}

# Neuron's interface language at first launch (read by the app when it has no language setting yet).
save_language() {
  mkdir -p "$(dirname "$LANG_FILE")" && printf '%s\n' "$UI_LANG" >"$LANG_FILE"
}

# ---------------------------------------------------------------- system

[ "$(uname -s)" = Linux ] || die "$(m "Ce script est pour Linux. Sous Windows, utilise l'installateur : https://github.com/Kwinzz/Neuron/releases/latest" "This script is for Linux. On Windows, use the installer: https://github.com/Kwinzz/Neuron/releases/latest")"
[ "${EUID:-$(id -u)}" -ne 0 ] || die "$(m "Lance ce script avec ton utilisateur normal, pas en root (sudo sera demandé quand il faut)." "Run this script as your normal user, not as root (sudo is asked for when needed).")"
command -v sudo >/dev/null 2>&1 || die "$(m "sudo est nécessaire pour installer les dépendances et le paquet." "sudo is needed to install the dependencies and the package.")"

FAMILY=""
if command -v pacman >/dev/null 2>&1; then
  FAMILY=arch
elif command -v apt-get >/dev/null 2>&1; then
  FAMILY=debian
elif command -v dnf >/dev/null 2>&1; then
  FAMILY=fedora
else
  die "$(m "Distribution non prise en charge (ni pacman, ni apt, ni dnf). Voir le README pour compiler à la main." "Unsupported distribution (no pacman, apt or dnf). See the README to build it by hand.")"
fi

# Package name. Until 0.2.16 it was `neuron`, also the name of an unrelated package of Debian / Ubuntu / Fedora / the
# AUR (NEURON neuroscience simulator, 8.x), which system updates installed over Neuron (issue #15).
PKG_NAME=neuron-desktop
LEGACY_PKG=neuron

# Installed version of package $1 (empty when it is not installed).
pkg_version() {
  case "$FAMILY" in
    arch) pacman -Q "$1" 2>/dev/null | awk '{print $2}' ;;
    debian) dpkg-query -W -f='${Status} ${Version}\n' "$1" 2>/dev/null | awk '/install ok installed/ {print $4}' ;;
    fedora) rpm -q --qf '%{VERSION}-%{RELEASE}\n' "$1" 2>/dev/null | grep -v 'not installed' || true ;;
  esac
}

# Version of the former Neuron package (`neuron` 0.x), never the simulator of the same name.
legacy_version() {
  local v
  v="$(pkg_version "$LEGACY_PKG")"
  case "$v" in 0.*) echo "$v" ;; esac
}

installed_version() {
  local v
  v="$(pkg_version "$PKG_NAME")"
  if [ -n "$v" ]; then echo "$v"; else legacy_version; fi
}

# The installed Neuron packages (current name and/or former one).
installed_packages() {
  [ -z "$(pkg_version "$PKG_NAME")" ] || echo "$PKG_NAME"
  [ -z "$(legacy_version)" ] || echo "$LEGACY_PKG"
}

# Debian / Ubuntu: the distribution's `neuron` (simulator) replaced Neuron during a system update (issue #15).
# Offered for removal only when dpkg's log shows that upgrade from a Neuron 0.x version.
offer_simulator_removal() {
  [ "$FAMILY" = debian ] || return 0
  local v
  v="$(pkg_version "$LEGACY_PKG")"
  case "$v" in "" | 0.*) return 0 ;; esac
  zgrep -hqE " upgrade $LEGACY_PKG:[a-z0-9]+ 0\.[^ ]+ " /var/log/dpkg.log* 2>/dev/null || return 0
  warn "$(m "Le paquet « neuron » de ta distribution (simulateur NEURON $v, sans rapport avec Neuron) a remplacé Neuron lors d'une mise à jour du système." "Your distribution's \"neuron\" package (NEURON simulator $v, unrelated to Neuron) replaced Neuron during a system update.")"
  # Never with --yes: it is not ours.
  if [ "$ASSUME_YES" != 1 ] && [ -n "$TTY" ] && ask "$(m "Le désinstaller (sudo apt-get remove neuron) ?" "Uninstall it (sudo apt-get remove neuron)?")" y; then
    sudo apt-get remove -y "$LEGACY_PKG" && sudo apt-get autoremove -y || true
  fi
}

# User systemd unit installed by `neuron service install`.
SERVICE_UNIT="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/neuron.service"

# Runs `systemctl --user`, filling XDG_RUNTIME_DIR when missing (e.g. `su`, non-login shells).
systemctl_user() {
  local uid runtime
  uid="$(id -u)"
  runtime="${XDG_RUNTIME_DIR:-/run/user/$uid}"
  if [ -z "${XDG_RUNTIME_DIR:-}" ] && [ -S "$runtime/bus" ]; then
    XDG_RUNTIME_DIR="$runtime" DBUS_SESSION_BUS_ADDRESS="unix:path=$runtime/bus" systemctl --user "$@"
  else
    systemctl --user "$@"
  fi
}

stop_running() {
  local service_active=0
  if [ -f "$SERVICE_UNIT" ] && systemctl_user is-active --quiet neuron.service 2>/dev/null; then
    service_active=1
  fi
  if [ "$service_active" = 1 ] || pgrep -x neuron >/dev/null 2>&1; then
    warn "$(m "Neuron est en cours d'exécution." "Neuron is running.")"
    if ask "$(m "Le fermer maintenant ?" "Close it now?")" y; then
      if [ "$service_active" = 1 ]; then
        # Stop via systemd first so Restart=always doesn't respawn the old binary during package installation.
        systemctl_user stop neuron.service >/dev/null 2>&1 || true
      fi
      if pgrep -x neuron >/dev/null 2>&1; then
        pkill -x neuron || true
        for _ in 1 2 3 4 5 6 7 8; do
          pgrep -x neuron >/dev/null 2>&1 || break
          sleep 0.5
        done
      fi
    else
      die "$(m "Ferme Neuron puis relance le script." "Close Neuron, then run the script again.")"
    fi
  fi
}

# WebKitGTK installed on the system (the display engine Neuron runs in), e.g. 2.54.1.
webkit_version() {
  case "$FAMILY" in
    arch) pacman -Q webkit2gtk-4.1 2>/dev/null | awk '{print $2}' ;;
    debian) dpkg-query -W -f='${Version}\n' libwebkit2gtk-4.1-0 2>/dev/null ;;
    fedora) rpm -q --qf '%{VERSION}\n' webkit2gtk4.1 2>/dev/null | grep -v 'not installed' || true ;;
  esac | sed 's/^[0-9]*://'
}

# WebKitGTK 2.54.0 and 2.54.1 crash Neuron when pasting with an empty clipboard (fixed in 2.54.2). Neuron works
# around it, but the system should be updated.
check_webkit() {
  local version
  version=$(webkit_version)
  case "$version" in
    2.54.0* | 2.54.1*) ;;
    *) return 0 ;;
  esac
  warn "$(m "WebKitGTK $version a un bug qui peut faire planter Neuron quand on colle avec un presse-papiers vide (corrigé en 2.54.2)." "WebKitGTK $version has a bug that can crash Neuron when pasting with an empty clipboard (fixed in 2.54.2).")"
  case "$FAMILY" in
    arch)
      if ask "$(m "Mettre à jour le système maintenant (sudo pacman -Syu) ?" "Upgrade the system now (sudo pacman -Syu)?")" y; then
        sudo pacman -Syu --noconfirm || warn "$(m "La mise à jour du système a échoué : lance « sudo pacman -Syu » plus tard." "The system upgrade failed: run \"sudo pacman -Syu\" later.")"
      fi
      ;;
    debian) info "$(m "Mets le système à jour dès que ta distribution publie WebKitGTK 2.54.2 : sudo apt update && sudo apt upgrade" "Update the system as soon as your distribution ships WebKitGTK 2.54.2: sudo apt update && sudo apt upgrade")" ;;
    fedora) info "$(m "Mets le système à jour : sudo dnf upgrade --refresh" "Update the system: sudo dnf upgrade --refresh")" ;;
  esac
}

# ---------------------------------------------------------------- dependencies

install_deps() {
  step "$(m "Dépendances de compilation" "Build dependencies")"
  case "$FAMILY" in
    arch)
      local deps=(base-devel git rust nodejs npm mold webkit2gtk-4.1 gtk3 libayatana-appindicator openssl)
      if ! sudo pacman -S --needed --noconfirm "${deps[@]}"; then
        # Stale local package database (the mirror no longer has those versions → 404). On Arch the only right
        # answer is a full upgrade (-Syu), never -Sy alone (partial upgrade).
        warn "$(m "pacman n'a pas pu télécharger certains paquets : la liste des paquets du système n'est plus à jour." "pacman could not download some packages: the system's package list is out of date.")"
        ask "$(m "Mettre à jour le système (sudo pacman -Syu) puis réessayer ?" "Upgrade the system (sudo pacman -Syu) and try again?")" y ||
          die "$(m "Lance « sudo pacman -Syu », puis relance ce script." "Run \"sudo pacman -Syu\", then run this script again.")"
        sudo pacman -Syu --needed --noconfirm "${deps[@]}"
      fi
      ;;
    debian)
      sudo apt-get update
      sudo apt-get install -y build-essential curl wget file git pkg-config libssl-dev libxdo-dev mold \
        libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev
      ;;
    fedora)
      sudo dnf install -y webkit2gtk4.1-devel openssl-devel curl wget file git mold libappindicator-gtk3-devel \
        librsvg2-devel libxdo-devel gcc gcc-c++ make rpm-build
      ;;
  esac
  [ "$FAMILY" = arch ] || ensure_rust
  ensure_node
}

ensure_rust() {
  if [ -f "$HOME/.cargo/env" ]; then
    # shellcheck disable=SC1091
    . "$HOME/.cargo/env"
  fi
  if command -v cargo >/dev/null 2>&1; then return; fi
  warn "$(m "Rust n'est pas installé." "Rust is not installed.")"
  ask "$(m "Installer Rust avec rustup (https://rustup.rs) ?" "Install Rust with rustup (https://rustup.rs)?")" y ||
    die "$(m "Rust est nécessaire pour compiler Neuron." "Rust is needed to build Neuron.")"
  curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal
  # shellcheck disable=SC1091
  . "$HOME/.cargo/env"
}

ensure_node() {
  if [ "$FAMILY" != arch ] && ! command -v node >/dev/null 2>&1; then
    case "$FAMILY" in
      debian) sudo apt-get install -y nodejs npm ;;
      fedora) sudo dnf install -y nodejs npm ;;
    esac
  fi
  command -v node >/dev/null 2>&1 || die "$(m "Node.js est introuvable." "Node.js not found.")"
  local version major minor
  version="$(node -p 'process.versions.node')"
  major="${version%%.*}"
  minor="$(echo "$version" | cut -d. -f2)"
  if [ "$major" -lt "$NODE_MIN_MAJOR" ] || { [ "$major" -eq "$NODE_MIN_MAJOR" ] && [ "$minor" -lt "$NODE_MIN_MINOR" ]; }; then
    die "$(m "Node.js $version est trop ancien (il faut $NODE_MIN_MAJOR.$NODE_MIN_MINOR ou plus récent). Installe une version récente (https://nodejs.org ou nvm) puis relance." "Node.js $version is too old ($NODE_MIN_MAJOR.$NODE_MIN_MINOR or newer is needed). Install a recent version (https://nodejs.org or nvm), then run this script again.")"
  fi
}

# ---------------------------------------------------------------- sources

fetch_sources() {
  step "$(m "Sources de Neuron" "Neuron sources")"
  if [ -d "$SRC_DIR/.git" ]; then
    info "$(m "Mise à jour de $SRC_DIR (branche $BRANCH)" "Updating $SRC_DIR (branch $BRANCH)")"
    # Explicit refspec: a --depth 1 clone only tracks the branch it was cloned from.
    git -C "$SRC_DIR" fetch --depth 1 origin "+refs/heads/$BRANCH:refs/remotes/origin/$BRANCH"
    git -C "$SRC_DIR" reset --hard "origin/$BRANCH"
    git -C "$SRC_DIR" clean -fdq -e node_modules -e src-tauri/target -e packaging/arch/src -e packaging/arch/pkg
  else
    mkdir -p "$(dirname "$SRC_DIR")"
    git clone --depth 1 --branch "$BRANCH" "$REPO_URL" "$SRC_DIR"
  fi
  git -C "$SRC_DIR" config --unset neuron.branch || true
  LATEST="$(sed -n 's/^[[:space:]]*"version": "\(.*\)",/\1/p' "$SRC_DIR/src-tauri/tauri.conf.json" | head -n1)"
  ok "$(m "Version disponible : $LATEST" "Available version: $LATEST")"
}

# ---------------------------------------------------------------- prebuilt package

record_install() {
  mkdir -p "$(dirname "$INSTALL_STATE")"
  printf 'commit=%s\nmethod=%s\n' "$1" "$2" >"$INSTALL_STATE"
}

# Name of the prebuilt package for this machine (nothing for a combination GitHub doesn't build).
prebuilt_asset() {
  local arch
  case "$(uname -m)" in
    x86_64 | amd64) arch=x86_64 ;;
    aarch64 | arm64) arch=aarch64 ;;
    *) return 1 ;;
  esac
  case "$FAMILY" in
    arch) [ "$arch" = x86_64 ] && echo "neuron-x86_64.pkg.tar.zst" ;;
    debian) echo "neuron-$arch.deb" ;;
    fedora) echo "neuron-$arch.rpm" ;;
  esac
}

# Downloads the prebuilt package of main into PREBUILT_FILE (PREBUILT_COMMIT, PREBUILT_VERSION). Fails quietly: the
# caller then builds from source.
PREBUILT_FILE="" PREBUILT_COMMIT="" PREBUILT_VERSION=""
fetch_prebuilt() {
  [ "$FROM_SOURCE" != 1 ] || return 1
  local asset tmp
  asset="$(prebuilt_asset)" || return 1
  [ -n "$asset" ] && command -v curl >/dev/null 2>&1 || return 1
  step "$(m "Version précompilée de main" "Prebuilt version of main")"
  tmp="$(mktemp -d)"
  TMP_DIRS+=("$tmp")
  chmod 755 "$tmp" # apt reads the .deb as its own user
  if ! curl --proto '=https' --tlsv1.2 -fsSL --retry 2 "$PREBUILT_URL/build-info.txt" -o "$tmp/build-info.txt"; then
    warn "$(m "Pas de version précompilée disponible : compilation depuis les sources." "No prebuilt version available: building from source.")"
    rm -rf "$tmp"
    return 1
  fi
  PREBUILT_COMMIT="$(sed -n 's/^commit=//p' "$tmp/build-info.txt")"
  PREBUILT_VERSION="$(sed -n 's/^version=//p' "$tmp/build-info.txt")"
  info "$(m "Téléchargement de Neuron $PREBUILT_VERSION (${PREBUILT_COMMIT:0:7})" "Downloading Neuron $PREBUILT_VERSION (${PREBUILT_COMMIT:0:7})")"
  if [ -z "$PREBUILT_COMMIT" ] || ! curl --proto '=https' --tlsv1.2 -fL --retry 2 --progress-bar "$PREBUILT_URL/$asset" -o "$tmp/$asset"; then
    warn "$(m "Téléchargement impossible : compilation depuis les sources." "Download failed: building from source.")"
    rm -rf "$tmp"
    return 1
  fi
  if ! curl --proto '=https' --tlsv1.2 -fsSL --retry 2 "$PREBUILT_URL/SHA256SUMS" -o "$tmp/SHA256SUMS"; then
    warn "$(m "SHA256SUMS indisponible : compilation depuis les sources par sécurité." "SHA256SUMS unavailable: building from source for safety.")"
    rm -rf "$tmp"
    return 1
  fi
  local expected actual
  expected="$(awk -v f="$asset" '{ name=$2; sub(/^\*/, "", name); if (name == f) { print tolower($1); exit } }' "$tmp/SHA256SUMS")"
  if [ -z "$expected" ]; then
    warn "$(m "Empreinte absente de SHA256SUMS pour $asset : compilation depuis les sources." "Missing checksum in SHA256SUMS for $asset: building from source.")"
    rm -rf "$tmp"
    return 1
  fi
  if command -v sha256sum >/dev/null 2>&1; then
    actual="$(sha256sum "$tmp/$asset" | awk '{print tolower($1)}')"
  elif command -v shasum >/dev/null 2>&1; then
    actual="$(shasum -a 256 "$tmp/$asset" | awk '{print tolower($1)}')"
  else
    warn "$(m "Ni sha256sum ni shasum trouvé : compilation depuis les sources." "Neither sha256sum nor shasum found: building from source.")"
    rm -rf "$tmp"
    return 1
  fi
  if [ "$actual" != "$expected" ]; then
    warn "$(m "Empreinte SHA-256 invalide pour $asset : paquet rejeté." "SHA-256 checksum mismatch for $asset: package rejected.")"
    rm -rf "$tmp"
    return 1
  fi
  PREBUILT_FILE="$tmp/$asset"
}

# Installs a package file, its dependencies included; the same version is reinstalled (an update of main often
# keeps the version number).
install_package_file() {
  local file="$1"
  step "$(m "Installation du paquet" "Installing the package")"
  case "$FAMILY" in
    arch)
      # --ask=4: yes to removing the conflicting former package (`neuron` 0.x), in the same transaction.
      if ! sudo pacman -U --noconfirm --ask=4 "$file"; then
        warn "$(m "pacman n'a pas pu installer les dépendances : la liste des paquets du système n'est plus à jour." "pacman could not install the dependencies: the system's package list is out of date.")"
        ask "$(m "Mettre à jour le système (sudo pacman -Syu) puis réessayer ?" "Upgrade the system (sudo pacman -Syu) and try again?")" y ||
          die "$(m "Lance « sudo pacman -Syu », puis relance ce script." "Run \"sudo pacman -Syu\", then run this script again.")"
        sudo pacman -Syu --noconfirm
        sudo pacman -U --noconfirm --ask=4 "$file"
      fi
      ;;
    debian)
      # `Replaces: neuron (<< 1.0)`: the former package disappears once its files are taken over.
      sudo apt-get update
      sudo apt-get install -y --reinstall --allow-downgrades "$file"
      ;;
    fedora)
      # `Obsoletes: neuron < 1.0`: dnf removes the former package.
      local current file_version
      current="$(pkg_version "$PKG_NAME")"
      file_version="$(rpm -qp --qf '%{VERSION}-%{RELEASE}' "$file" 2>/dev/null || true)"
      if [ -n "$current" ] && [ "$current" = "$file_version" ]; then
        sudo dnf reinstall -y "$file"
      else
        sudo dnf install -y "$file"
      fi
      ;;
  esac
}

install_prebuilt() {
  stop_running
  install_package_file "$PREBUILT_FILE"
  rm -rf "$(dirname "$PREBUILT_FILE")"
  record_install "$PREBUILT_COMMIT" prebuilt
}

# ---------------------------------------------------------------- build + install

build_and_install() {
  step "$(m "Compilation (quelques minutes la première fois)" "Building (a few minutes the first time)")"
  case "$FAMILY" in
    arch)
      # Built, then installed by install_package_file (makepkg -i can't answer the conflict with `neuron` 0.x).
      (cd "$SRC_DIR/packaging/arch" && rm -f ./*.pkg.tar.* && makepkg -sf --noconfirm)
      local pkg
      pkg="$(ls -t "$SRC_DIR"/packaging/arch/"$PKG_NAME"-*.pkg.tar.* 2>/dev/null | head -n1)"
      [ -n "$pkg" ] || die "$(m "Paquet introuvable après la compilation." "Package not found after the build.")"
      install_package_file "$pkg"
      ;;
    debian)
      (
        cd "$SRC_DIR"
        # shellcheck disable=SC1091
        . packaging/linux-build-env.sh
        neuron_npm_ci && npm run tauri build -- --bundles deb
      )
      local pkg
      pkg="$(ls -t "$SRC_DIR"/src-tauri/target/release/bundle/deb/*.deb 2>/dev/null | head -n1)"
      [ -n "$pkg" ] || die "$(m "Paquet .deb introuvable après la compilation." ".deb package not found after the build.")"
      bash "$SRC_DIR/packaging/linux/rename-deb.sh" "$pkg" >/dev/null
      install_package_file "$pkg"
      ;;
    fedora)
      (
        cd "$SRC_DIR"
        # shellcheck disable=SC1091
        . packaging/linux-build-env.sh
        neuron_npm_ci && npm run tauri build -- --no-bundle
      )
      local tree pkg
      tree="$(mktemp -d)"
      TMP_DIRS+=("$tree")
      pkg="$tree/neuron-desktop.rpm"
      bash "$SRC_DIR/packaging/linux/prebuilt-tree.sh" "$SRC_DIR" "$tree/neuron"
      bash "$SRC_DIR/packaging/linux/build-rpm.sh" "$tree/neuron" "$LATEST" "$(uname -m)" "$pkg" >/dev/null ||
        die "$(m "Paquet .rpm impossible à construire." "Could not build the .rpm package.")"
      install_package_file "$pkg"
      rm -rf "$tree"
      ;;
  esac
  # Commit actually installed: `neuron update` compares it with the head of main.
  record_install "$(git -C "$SRC_DIR" rev-parse HEAD)" source
}

after_install() {
  if [ -z "${DISPLAY:-}" ] && [ -z "${WAYLAND_DISPLAY:-}" ]; then
    ok "$(m "Neuron $(installed_version) est installé." "Neuron $(installed_version) is installed.")"
  else
    ok "$(m "Neuron $(installed_version) est installé. Lance-le depuis le menu des applications (ou : neuron)." "Neuron $(installed_version) is installed. Start it from the applications menu (or: neuron).")"
  fi
  if [ -n "${WAYLAND_DISPLAY:-}" ]; then
    info "${DIM}$(m "Wayland : pour la demande rapide, lie « neuron --quick » à un raccourci de ton bureau." "Wayland: for the quick prompt, bind \"neuron --quick\" to a shortcut of your desktop.")${RESET}"
  fi
  # `neuron service install` was used: the server restarts on the new version.
  if [ -f "$SERVICE_UNIT" ]; then
    if systemctl_user restart neuron.service >/dev/null 2>&1; then
      ok "$(m "Service neuron redémarré sur la nouvelle version." "neuron service restarted on the new version.")"
    else
      warn "$(m "Impossible de redémarrer neuron.service automatiquement : lance « neuron service restart »." "Could not restart neuron.service automatically: run \"neuron service restart\".")"
    fi
    return 0
  fi
  if [ -z "${DISPLAY:-}" ] && [ -z "${WAYLAND_DISPLAY:-}" ]; then
    info "$(m "Pas de session graphique : pour piloter cette machine depuis Neuron sur ton PC :" "No graphical session: to control this machine from Neuron on your PC:")"
    info "  neuron service install            $(m "# tourne en arrière-plan, démarre avec la machine" "# runs in the background, starts with the machine")"
    info "  neuron remote enable --internet   $(m "# accessible depuis tes autres appareils" "# reachable from your other devices")"
    info "  neuron remote code                $(m "# code / invitation à saisir sur ton PC" "# code / invitation to enter on your PC")"
  fi
}

do_install() {
  save_language
  if fetch_prebuilt; then
    install_prebuilt
  else
    install_deps
    fetch_sources
    stop_running
    build_and_install
  fi
  check_webkit
  offer_simulator_removal
  after_install
}

do_uninstall() {
  if [ -f "$SERVICE_UNIT" ]; then
    systemctl_user disable --now neuron.service >/dev/null 2>&1 || true
    rm -f "$SERVICE_UNIT"
    systemctl_user daemon-reload >/dev/null 2>&1 || true
  fi
  stop_running
  step "$(m "Désinstallation" "Uninstalling")"
  remove_packages
  rm -f "$HOME/.config/autostart/Neuron.desktop" "$HOME/.config/autostart/neuron.desktop"
  rm -rf "${XDG_CONFIG_HOME:-$HOME/.config}/neuron"
  ok "$(m "Neuron est désinstallé." "Neuron is uninstalled.")"

  local data="${XDG_DATA_HOME:-$HOME/.local/share}/dev.neuron.app"
  if [ -d "$data" ] || [ -d "$HOME/.neuron" ]; then
    # Never by default, even with --yes: memory and chat history can't be recovered.
    local keep_yes=$ASSUME_YES
    ASSUME_YES=0
    if ask "$(m "Supprimer aussi tes données (chats, réglages : $data ; mémoire : ~/.neuron) ?" "Also delete your data (chats, settings: $data; memory: ~/.neuron)?")" n; then
      rm -rf "$data" "$HOME/.neuron"
      ok "$(m "Données supprimées." "Data deleted.")"
    else
      info "$(m "Données gardées (elles resserviront si tu réinstalles)." "Data kept (it will be used again if you reinstall).")"
    fi
    ASSUME_YES=$keep_yes
  fi
  if [ -d "$SRC_DIR" ] && ask "$(m "Supprimer aussi les sources et la compilation ($SRC_DIR) ?" "Also delete the sources and build files ($SRC_DIR)?")" y; then
    rm -rf "$SRC_DIR"
  fi
}

remove_package() {
  stop_running
  step "$(m "Retrait de la version installée" "Removing the installed version")"
  remove_packages
}

# Removes the installed Neuron packages (current and former name).
remove_packages() {
  local pkgs
  mapfile -t pkgs < <(installed_packages)
  [ "${#pkgs[@]}" -gt 0 ] || return 0
  case "$FAMILY" in
    arch) sudo pacman -R --noconfirm "${pkgs[@]}" ;;
    debian) sudo apt-get remove -y "${pkgs[@]}" ;;
    fedora) sudo dnf remove -y "${pkgs[@]}" ;;
  esac
}

# ---------------------------------------------------------------- menu

printf '%sNeuron%s — %s (%s)\n' "$BOLD" "$RESET" "$(m "installation Linux" "Linux install")" "$FAMILY"
CURRENT="$(installed_version || true)"

if [ -z "$ACTION" ]; then
  if [ -z "$CURRENT" ]; then
    ACTION=install
  elif [ -z "$TTY" ] || [ "$ASSUME_YES" = 1 ]; then
    ACTION=update
  else
    printf '\n%s\n' "$(m "Neuron $CURRENT est déjà installé. Que veux-tu faire ?" "Neuron $CURRENT is already installed. What do you want to do?")"
    printf '%s\n' "$(m "  1) Mettre à jour (dernière version)" "  1) Update (latest version)")" \
      "$(m "  2) Réinstaller" "  2) Reinstall")" "$(m "  3) Désinstaller" "  3) Uninstall")" "$(m "  4) Annuler" "  4) Cancel")"
    printf '%s?%s %s ' "$CYAN" "$RESET" "$(m "Choix [1] :" "Choice [1]:")" >"$TTY"
    read -r choice <"$TTY" || choice=""
    case "${choice:-1}" in
      1) ACTION=update ;;
      2) ACTION=reinstall ;;
      3) ACTION=uninstall ;;
      *)
        info "$(m "Rien n'a été modifié." "Nothing was changed.")"
        exit 0
        ;;
    esac
  fi
fi

case "$ACTION" in
  install)
    if [ -n "$CURRENT" ]; then
      warn "$(m "Neuron $CURRENT est déjà installé : mise à jour." "Neuron $CURRENT is already installed: updating.")"
    fi
    do_install
    ;;
  update)
    if [ -n "$CURRENT" ]; then info "$(m "Version installée : $CURRENT" "Installed version: $CURRENT")"; fi
    do_install
    ;;
  reinstall)
    if [ -n "$CURRENT" ]; then remove_package; fi
    do_install
    ;;
  uninstall)
    [ -n "$CURRENT" ] || die "$(m "Neuron n'est pas installé." "Neuron is not installed.")"
    if ask "$(m "Désinstaller Neuron $CURRENT ?" "Uninstall Neuron $CURRENT?")" y; then
      do_uninstall
    else
      info "$(m "Rien n'a été modifié." "Nothing was changed.")"
    fi
    ;;
esac

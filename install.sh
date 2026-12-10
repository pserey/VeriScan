#!/bin/sh
# Install or uninstall the VeriScan AppImage for the current user.
#
#   curl -fsSL https://pserey.dev/veriscan | sh                  install the latest release
#   curl -fsSL https://pserey.dev/veriscan | sh -s -- --uninstall
#
# VERISCAN_VERSION=0.1.3 pins a release instead of the latest one.

set -eu

REPO="pserey/VeriScan"
SLUG="veriscan"

DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
OPT_DIR="$HOME/.local/opt/$SLUG"
BIN_DIR="$HOME/.local/bin"
APPIMAGE="$OPT_DIR/$SLUG.AppImage"
LINK="$BIN_DIR/$SLUG"
DESKTOP="$DATA_HOME/applications/$SLUG.desktop"
ICON="$DATA_HOME/icons/hicolor/128x128/apps/$SLUG.png"

info() { printf '%s\n' "$*"; }
warn() { printf 'warning: %s\n' "$*" >&2; }
die() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

usage() {
    cat <<EOF
Usage: install.sh [--uninstall]

Installs the VeriScan AppImage to $OPT_DIR,
links it as $LINK, and adds a desktop entry and icon.

  --uninstall  remove everything this script installed
  -h, --help   show this help

Set VERISCAN_VERSION (for example 0.1.3) to install a specific release.
EOF
}

need() {
    command -v "$1" > /dev/null 2>&1 || die "$1 is required but was not found"
}

refresh_caches() {
    if command -v update-desktop-database > /dev/null 2>&1; then
        update-desktop-database -q "$DATA_HOME/applications" 2> /dev/null || true
    fi
    # Touch rather than build a user icon cache, which would go stale.
    touch "$DATA_HOME/icons/hicolor" 2> /dev/null || true
}

latest_version() {
    url=$(curl -fsSLI -o /dev/null -w '%{url_effective}' \
        "https://github.com/$REPO/releases/latest") ||
        die "could not reach GitHub to find the latest release"
    tag=${url##*/}
    case $tag in
        v[0-9]*) printf '%s\n' "${tag#v}" ;;
        *) die "could not find the latest release (got $url)" ;;
    esac
}

install_veriscan() {
    [ "$(uname -s)" = Linux ] || die "VeriScan runs on Linux only"
    case $(uname -m) in
        x86_64 | amd64) ;;
        *) die "the VeriScan AppImage is built for x86_64 only, not $(uname -m)" ;;
    esac
    need curl
    need sha256sum

    version=${VERISCAN_VERSION:-}
    version=${version#v}
    [ -n "$version" ] || version=$(latest_version)

    name="VeriScan-$version-x86_64.AppImage"
    base="https://github.com/$REPO/releases/download/v$version"
    raw="https://raw.githubusercontent.com/$REPO/v$version/packaging"

    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT INT TERM

    info "Downloading VeriScan $version..."
    curl -fL --progress-bar -o "$tmp/$name" "$base/$name" ||
        die "could not download $base/$name"
    curl -fsSL -o "$tmp/$name.sha256" "$base/$name.sha256" ||
        die "could not download $base/$name.sha256"
    curl -fsSL -o "$tmp/$SLUG.png" "$raw/$SLUG.png" ||
        die "could not download the icon from $raw/$SLUG.png"

    info "Verifying the SHA-256 checksum..."
    (cd "$tmp" && sha256sum --check --quiet "$name.sha256") ||
        die "checksum mismatch for $name; nothing was installed"

    mkdir -p "$OPT_DIR" "$BIN_DIR" "$(dirname "$DESKTOP")" "$(dirname "$ICON")"

    # Replace through a rename so a running copy is never half-written.
    chmod 755 "$tmp/$name"
    mv -f "$tmp/$name" "$APPIMAGE.new"
    mv -f "$APPIMAGE.new" "$APPIMAGE"
    ln -sfn "$APPIMAGE" "$LINK"
    install -m 644 "$tmp/$SLUG.png" "$ICON"

    cat > "$DESKTOP" <<EOF
[Desktop Entry]
Type=Application
Name=VeriScan
Comment=Scan photos, documents, and film
Exec="$APPIMAGE"
TryExec=$APPIMAGE
Icon=$SLUG
Terminal=false
Categories=Graphics;Scanning;
Keywords=scanner;scan;flatbed;film;SANE;
EOF
    refresh_caches

    info "Installed VeriScan $version to $APPIMAGE"

    case ":${PATH:-}:" in
        *":$BIN_DIR:"*) info "Run it from your app launcher or with: $SLUG" ;;
        *) warn "$BIN_DIR is not on your PATH; start VeriScan from your app launcher or add it to PATH" ;;
    esac
    if ! command -v scanimage > /dev/null 2>&1; then
        warn "SANE does not seem to be installed; install your distribution's SANE package to use a scanner"
    fi
}

uninstall_veriscan() {
    removed=0
    for file in "$LINK" "$DESKTOP" "$ICON" "$APPIMAGE"; do
        if [ -e "$file" ] || [ -L "$file" ]; then
            rm -f "$file"
            removed=1
        fi
    done
    rmdir "$OPT_DIR" 2> /dev/null || true
    refresh_caches

    if [ "$removed" -eq 1 ]; then
        info "Uninstalled VeriScan"
    else
        info "VeriScan is not installed"
    fi
}

main() {
    action=install
    for arg in "$@"; do
        case $arg in
            --uninstall) action=uninstall ;;
            -h | --help)
                usage
                exit 0
                ;;
            *)
                usage >&2
                die "unknown option: $arg"
                ;;
        esac
    done

    [ -n "${HOME:-}" ] || die "HOME is not set"
    if [ "$(id -u)" -eq 0 ]; then
        warn "running as root installs VeriScan for root only; run as your normal user instead"
    fi

    "${action}_veriscan"
}

main "$@"

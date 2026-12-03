#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/../.."
output=${1:?usage: build.sh OUTPUT_DIRECTORY [RELEASE_TAG]}
release_tag=${2:-}
version=$(cargo metadata --locked --no-deps --format-version 1 |
    jq -er '.packages[] | select(.name == "veriscan") | .version')
if [[ -n "$release_tag" && "$release_tag" != "v$version" ]]; then
    printf 'Release tag %s does not match Cargo version %s\n' "$release_tag" "$version" >&2
    exit 1
fi

mkdir -p "$output"
output=$(realpath "$output")
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
appdir="$work/VeriScan.AppDir"
licenses="$appdir/usr/share/licenses/veriscan"

download() {
    local url=$1 destination=$2 sha256=$3
    curl --fail --silent --show-error --location --retry 3 --output "$destination" "$url"
    printf '%s  %s\n' "$sha256" "$destination" | sha256sum --check
}

download https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage \
    "$work/appimagetool" ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
download https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64 \
    "$work/runtime" 2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
download https://github.com/EmbarkStudios/cargo-about/releases/download/0.9.3/cargo-about-0.9.3-x86_64-unknown-linux-musl.tar.gz \
    "$work/cargo-about.tar.gz" 3ad1e94ea1e63d69d1961f4fb15ccbbe9575d906111f96d2cb4dce6df48f71b4
tar -xzf "$work/cargo-about.tar.gz" -C "$work" --strip-components=1 --wildcards '*/cargo-about'
chmod +x "$work/appimagetool"

cargo fetch --locked
cargo build --frozen --release --bin veriscan
desktop-file-validate packaging/veriscan.desktop
install -Dm755 "${CARGO_TARGET_DIR:-target}/release/veriscan" "$appdir/usr/bin/veriscan"
install -Dm644 packaging/veriscan.desktop "$appdir/veriscan.desktop"
install -Dm644 packaging/veriscan.png "$appdir/veriscan.png"
install -Dm644 LICENSE "$licenses/LICENSE"
ln -s usr/bin/veriscan "$appdir/AppRun"

# Apply the same dependency license policy and original notices as the Arch package.
"$work/cargo-about" about generate --frozen --fail --config packaging/arch/about.toml \
    --output-file "$licenses/THIRD-PARTY.txt" packaging/arch/notices.hbs
cargo metadata --frozen --format-version 1 --filter-platform x86_64-unknown-linux-gnu \
    > "$work/cargo-metadata.json"
mkdir -p "$licenses/third-party"
python3 packaging/arch/install-notices.py "$work/cargo-metadata.json" "$licenses/third-party"
(
    # shellcheck source=packaging/arch/PKGBUILD
    source packaging/arch/PKGBUILD
    for index in "${!source[@]}"; do
        entry=${source[$index]}
        if [[ "$entry" == *::https://* ]]; then
            download "${entry#*::}" "$licenses/third-party/${entry%%::*}" "${sha256sums[$index]}"
        fi
    done
)
download https://raw.githubusercontent.com/AppImage/type2-runtime/dd6cebedcbddde9c82f89b011e8e1d40b6e43868/LICENSE \
    "$licenses/APPIMAGE-RUNTIME.txt" aa154fc9070614bbe7921f89db11efd1dba7a1f3a41685958110e2230f9c0ca1
printf '\nAppImage runtime source: %s\n' \
    https://github.com/AppImage/type2-runtime/tree/dd6cebedcbddde9c82f89b011e8e1d40b6e43868 \
    >> "$licenses/APPIMAGE-RUNTIME.txt"

name="VeriScan-$version-x86_64.AppImage"
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$work/appimagetool" --runtime-file "$work/runtime" \
    "$appdir" "$output/$name"
(
    cd "$output"
    sha256sum "$name" > "$name.sha256"
)

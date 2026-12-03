#!/usr/bin/env bash
set -euo pipefail

image=$(realpath "${1:?usage: smoke-test.sh APPIMAGE}")
(
    cd "$(dirname "$image")"
    sha256sum --check "$(basename "$image").sha256"
)

work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
cd "$work"
"$image" --appimage-extract > extract.log
test -x squashfs-root/AppRun
test -s squashfs-root/usr/share/licenses/veriscan/THIRD-PARTY.txt
test -z "$(find squashfs-root -name 'libsane*.so*' -print)"

mkdir sane.d config
printf 'test\n' > sane.d/dll.conf
printf 'number_of_devices 1\n' > sane.d/test.conf

# The real app should stay open and load the test backend from the host.
status=0
timeout 15s xvfb-run -a env SANE_CONFIG_DIR="$work/sane.d" XDG_CONFIG_HOME="$work/config" \
    APPIMAGE_EXTRACT_AND_RUN=1 LD_DEBUG=libs "$image" > app.log 2>&1 || status=$?
if [[ "$status" != 124 ]] || ! grep -E 'calling init: /[^ ]*/libsane-test\.so' app.log; then
    tail -100 app.log >&2
    exit 1
fi

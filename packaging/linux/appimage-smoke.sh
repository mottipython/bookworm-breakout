#!/bin/sh
# Checks an AppImage the way the AppImage catalog does: a bare system, no network, a virtual display.
# Runs inside a container that has only xvfb, xauth, libgl1, libegl1 and libasound2 added (see release.yml);
# libasound is on the AppImage excludelist, so the host must bring it.
# Usage: appimage-smoke.sh <AppImage>
set -eu
export HOME=/tmp
work=$(mktemp -d)
cp "$1" "$work/app.AppImage"
chmod +x "$work/app.AppImage"
cd "$work"

./app.AppImage --appimage-extract >/dev/null
missing=0
for file in squashfs-root/usr/bin/*; do
    if LD_LIBRARY_PATH="$work/squashfs-root/usr/lib" ldd "$file" | grep "not found"; then
        echo "$file needs a library that is neither bundled nor on the system" >&2
        missing=1
    fi
done
[ "$missing" = 0 ]
squashfs-root/usr/bin/ffmpeg -version >/dev/null
squashfs-root/usr/bin/ffprobe -version >/dev/null

# Still running after 10 seconds (timeout's 124) means the window came up and stayed.
code=0
timeout 10 xvfb-run -a env LD_DEBUG=libs ./app.AppImage --appimage-extract-and-run >log 2>&1 || code=$?
if [ "$code" != 124 ] || grep -E "could not be loaded|cannot open shared object|panicked" log; then
    grep -vE '^ *[0-9]+:' log | tail -40
    echo "the AppImage did not keep running (exit $code)" >&2
    exit 1
fi
echo "AppImage ran for 10 seconds; bundled libraries loaded:"
grep -oE 'calling init: [^ ]*appimage_extracted_[^ ]*/lib/lib[^ ]*' log | sed 's/.*\///' | sort -u | tr '\n' ' '
echo

#!/usr/bin/env bash
# Builds dist/Bookworm_Breakout-<arch>.AppImage (x86_64 or aarch64, by this machine) from target/release
# (or $CARGO_TARGET_DIR/release). Needs patchelf and the runtime libraries below installed.
# Usage: appimage.sh [dir with ffmpeg and ffprobe]
set -euo pipefail
arch=$(uname -m)
tool_version=1.9.1
case "$arch" in
x86_64) tool_sha256=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0 ;;
aarch64) tool_sha256=f0837e7448a0c1e4e650a93bb3e85802546e60654ef287576f46c71c126a9158 ;;
*) echo "no appimagetool pinned for $arch" >&2; exit 2 ;;
esac
tool="target/appimagetool-$tool_version-$arch.AppImage"
app=dist/Bookworm_Breakout.AppDir
mkdir -p dist target
if ! echo "$tool_sha256  $tool" | sha256sum -c --quiet >/dev/null 2>&1; then
    curl -fsSL -o "$tool" "https://github.com/AppImage/appimagetool/releases/download/$tool_version/appimagetool-$arch.AppImage"
    echo "$tool_sha256  $tool" | sha256sum -c --quiet
    chmod +x "$tool"
fi
rm -rf "$app"
mkdir -p "$app/usr/bin" "$app/usr/share/icons/hicolor/scalable/apps"
# The sign-in window stays out: it needs the system WebKitGTK, so here sign-in uses the browser.
release=${CARGO_TARGET_DIR:-target}/release
cp "$release/bookworm-breakout" "$release/bookworm-breakout-gui" "$app/usr/bin/"
if [ -n "${1:-}" ]; then
    cp "$1/ffmpeg" "$1/ffprobe" "$app/usr/bin/"
    mkdir -p "$app/usr/share/doc/bookworm-breakout"
    cp "$1"/*.txt "$app/usr/share/doc/bookworm-breakout/"
fi
# winit and xkbcommon-dl dlopen these at run time, so no ldd scan sees them. They go in usr/lib with what
# they need in turn, except what the AppImage excludelist says every host has (glibc, libGL, libX11, libxcb...).
# Every binary and bundled library looks in usr/lib first through its RUNPATH; LD_LIBRARY_PATH stays unset,
# so a browser the app opens never picks up these older copies.
dlopened="libxkbcommon.so.0 libxkbcommon-x11.so.0 libxcb-xkb.so.1 libXcursor.so.1 libXrandr.so.2 libXi.so.6
    libXrender.so.1 libXfixes.so.3 libwayland-cursor.so.0 libwayland-egl.so.1"
excluded=$(grep -v '^#' packaging/linux/appimage-excludelist | awk 'NF { print $1 }')
needed() { readelf -d "$1" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p'; }
bundle() {
    local lib=$1 path dep
    [ -e "$app/usr/lib/$lib" ] && return
    grep -qxF "$lib" <<<"$excluded" && return
    path=$(ldconfig -p | awk -v lib="$lib" '$1 == lib && !found { print $NF; found = 1 }')
    [ -n "$path" ] || { echo "$lib is not installed" >&2; exit 1; }
    cp -L "$path" "$app/usr/lib/$lib"
    patchelf --set-rpath '$ORIGIN' "$app/usr/lib/$lib"
    for dep in $(needed "$path"); do bundle "$dep"; done
}
mkdir -p "$app/usr/lib"
for bin in "$app"/usr/bin/*; do
    for lib in $(needed "$bin"); do bundle "$lib"; done
done
for lib in $dlopened; do bundle "$lib"; done
patchelf --set-rpath '$ORIGIN/../lib' "$app/usr/bin/bookworm-breakout" "$app/usr/bin/bookworm-breakout-gui"
cp assets/bookworm-breakout.desktop "$app/io.github.mottipython.BookwormBreakout.desktop"
cp assets/icon-512.png "$app/io.github.mottipython.BookwormBreakout.png"
cp assets/bookworm-breakout.svg "$app/usr/share/icons/hicolor/scalable/apps/io.github.mottipython.BookwormBreakout.svg"
cat > "$app/AppRun" <<'RUN'
#!/bin/sh
here="$(dirname "$(readlink -f "$0")")"
export PATH="$here/usr/bin:$PATH"
exec "$here/usr/bin/bookworm-breakout-gui" "$@"
RUN
chmod +x "$app/AppRun"
ARCH=$arch "./$tool" --appimage-extract-and-run --no-appstream "$app" "dist/Bookworm_Breakout-$arch.AppImage"
rm -rf "$app"

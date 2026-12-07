#!/usr/bin/env bash
# Builds dist/Bookworm_Breakout-<arch>.AppImage (x86_64 or aarch64, by this machine) from target/release.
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
if ! echo "$tool_sha256  $tool" | sha256sum -c --quiet 2>/dev/null; then
    curl -fsSL -o "$tool" "https://github.com/AppImage/appimagetool/releases/download/$tool_version/appimagetool-$arch.AppImage"
    echo "$tool_sha256  $tool" | sha256sum -c --quiet
    chmod +x "$tool"
fi
rm -rf "$app"
mkdir -p "$app/usr/bin" "$app/usr/share/icons/hicolor/scalable/apps"
# The sign-in window stays out: it needs the system WebKitGTK, so here sign-in uses the browser.
cp target/release/bookworm-breakout target/release/bookworm-breakout-gui "$app/usr/bin/"
if [ -n "${1:-}" ]; then
    cp "$1/ffmpeg" "$1/ffprobe" "$app/usr/bin/"
    mkdir -p "$app/usr/share/doc/bookworm-breakout"
    cp "$1"/*.txt "$app/usr/share/doc/bookworm-breakout/"
fi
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

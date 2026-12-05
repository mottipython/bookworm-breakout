#!/usr/bin/env bash
# Builds dist/Bookworm_Breakout-x86_64.AppImage from target/release. Usage: appimage.sh [dir with ffmpeg and ffprobe]
set -euo pipefail
tool_version=1.9.1
tool_sha256=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
tool="target/appimagetool-$tool_version.AppImage"
app=dist/Bookworm_Breakout.AppDir
mkdir -p dist target
if ! echo "$tool_sha256  $tool" | sha256sum -c --quiet 2>/dev/null; then
    curl -fsSL -o "$tool" "https://github.com/AppImage/appimagetool/releases/download/$tool_version/appimagetool-x86_64.AppImage"
    echo "$tool_sha256  $tool" | sha256sum -c --quiet
    chmod +x "$tool"
fi
rm -rf "$app"
mkdir -p "$app/usr/bin" "$app/usr/share/icons/hicolor/scalable/apps"
cp target/release/bookworm-breakout target/release/bookworm-breakout-gui "$app/usr/bin/"
if [ -n "${1:-}" ]; then
    cp "$1/ffmpeg" "$1/ffprobe" "$app/usr/bin/"
    mkdir -p "$app/usr/share/doc/bookworm-breakout"
    cp "$1"/*.txt "$app/usr/share/doc/bookworm-breakout/"
fi
cp assets/bookworm-breakout.desktop "$app/"
cp assets/icon-512.png "$app/bookworm-breakout.png"
cp assets/bookworm-breakout.svg "$app/usr/share/icons/hicolor/scalable/apps/"
cat > "$app/AppRun" <<'RUN'
#!/bin/sh
here="$(dirname "$(readlink -f "$0")")"
export PATH="$here/usr/bin:$PATH"
exec "$here/usr/bin/bookworm-breakout-gui" "$@"
RUN
chmod +x "$app/AppRun"
ARCH=x86_64 "./$tool" --appimage-extract-and-run --no-appstream "$app" dist/Bookworm_Breakout-x86_64.AppImage
rm -rf "$app"

#!/usr/bin/env bash
# Builds "Bookworm Breakout.app" into dist/ from a built target. Usage: bundle.sh <rust-target>
set -euo pipefail
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
app="dist/Bookworm Breakout.app/Contents"
mkdir -p "$app/MacOS" "$app/Resources" dist/icon.iconset
for size in 16 32 128 256 512; do
    sips -z $size $size assets/icon-512.png --out "dist/icon.iconset/icon_${size}x${size}.png" >/dev/null
done
iconutil -c icns dist/icon.iconset -o "$app/Resources/icon.icns"
cp "target/$1/release/bookworm-breakout-gui" "target/$1/release/bookworm-breakout" "target/$1/release/bookworm-breakout-signin" "$app/MacOS/"
cp ffmpeg-build/out/"${1%%-*}"/{ffmpeg,ffprobe,LICENSE-ffmpeg.txt,FFMPEG-SOURCE.txt} "$app/MacOS/"
cat > "$app/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Bookworm Breakout</string>
<key>CFBundleIdentifier</key><string>io.github.mottipython.bookworm-breakout</string>
<key>CFBundleExecutable</key><string>bookworm-breakout-gui</string>
<key>CFBundleIconFile</key><string>icon</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
codesign --force --deep --sign - "dist/Bookworm Breakout.app"
ditto -c -k --keepParent "dist/Bookworm Breakout.app" "dist/bookworm-breakout-macos-${1%%-*}.zip"
rm -rf dist/icon.iconset "dist/Bookworm Breakout.app"

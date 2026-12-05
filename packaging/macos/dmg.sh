#!/usr/bin/env bash
# Wraps the app from bundle.sh's zip into dist/Bookworm-Breakout-<arch>.dmg. Usage: dmg.sh <rust-target>
set -euo pipefail
arch="${1%%-*}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
ditto -x -k "dist/bookworm-breakout-macos-$arch.zip" "$work"
tiffutil -cathidpicheck packaging/macos/dmg/background.png packaging/macos/dmg/background@2x.png -out "$work/background.tiff"
python3 -m venv "$work/venv"
"$work/venv/bin/pip" install --quiet dmgbuild
"$work/venv/bin/dmgbuild" -s packaging/macos/dmg/settings.py \
    -D app="$work/Bookworm Breakout.app" \
    -D icon="$work/Bookworm Breakout.app/Contents/Resources/icon.icns" \
    -D background="$work/background.tiff" \
    "Bookworm Breakout" "dist/Bookworm-Breakout-$arch.dmg"

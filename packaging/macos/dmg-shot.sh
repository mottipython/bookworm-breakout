#!/usr/bin/env bash
# Mounts the DMG, opens its Finder window and screenshots it to shots/. Usage: dmg-shot.sh <rust-target>
set -euo pipefail
dmg="dist/Bookworm-Breakout-${1%%-*}.dmg"
mkdir -p shots
hdiutil attach "$dmg" -noautoopen -quiet
osascript -e 'tell application "Finder" to open POSIX file "/Volumes/Bookworm Breakout"' \
          -e 'tell application "Finder" to activate'
sleep 4
screencapture -x "shots/dmg-${1%%-*}.png"
hdiutil detach "/Volumes/Bookworm Breakout" -quiet

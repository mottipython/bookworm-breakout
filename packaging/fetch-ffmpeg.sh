#!/usr/bin/env bash
# Downloads the pinned BtbN LGPL ffmpeg build for linux or windows, checks its SHA-256 and
# leaves ffmpeg, ffprobe, LICENSE-ffmpeg.txt and FFMPEG-SOURCE.txt in <outdir>.
# Usage: fetch-ffmpeg.sh <linux|windows> <outdir>
set -euo pipefail
tag=autobuild-2026-12-04-12-45
build=ffmpeg-n8.1.4-3-gdda796fddf
case "$1" in
linux)
    asset=$build-linux64-lgpl-8.1.tar.xz
    sha=c72780e3641fdacac0067c71307d2cc9b51879713fd7d5a6a2f97845719ae0aa
    exe= ;;
windows)
    asset=$build-win64-lgpl-8.1.zip
    sha=c4b0c8d8e1b90861be009c3596c9b6f14299ba4cf99c643e3198e5def5d4c1bb
    exe=.exe ;;
*) echo "usage: $0 <linux|windows> <outdir>" >&2; exit 2 ;;
esac
out="$(mkdir -p "$2" && cd "$2" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
curl -fsSL --retry 3 -o "$work/$asset" "https://github.com/BtbN/FFmpeg-Builds/releases/download/$tag/$asset"
echo "$sha  $work/$asset" | sha256sum -c -
if [ "$1" = linux ]; then tar -xf "$work/$asset" -C "$work"; else 7z x -y -o"$work" "$work/$asset" >/dev/null; fi
[ "$1" = linux ] && src="$work/$build-linux64-lgpl-8.1" || src="$work/$build-win64-lgpl-8.1"
install -m 755 "$src/bin/ffmpeg$exe" "$src/bin/ffprobe$exe" "$out/"
install -m 644 "$src/LICENSE.txt" "$out/LICENSE-ffmpeg.txt"
cat > "$out/FFMPEG-SOURCE.txt" <<TXT
The bundled ffmpeg and ffprobe are FFmpeg n8.1.4 (build $build), licensed under the
GNU LGPL version 3 (built with --enable-version3, without --enable-gpl or --enable-nonfree).
The licence text is in LICENSE-ffmpeg.txt.

Source code:  https://github.com/FFmpeg/FFmpeg/tree/dda796fddf41aaf3131fd154c56f367fed1d9cff
Release base: https://github.com/FFmpeg/FFmpeg/tree/n8.1.4
Binary:       https://github.com/BtbN/FFmpeg-Builds/releases/tag/$tag ($asset)
Build scripts and configure line: https://github.com/BtbN/FFmpeg-Builds (scripts.d/50-ffmpeg.sh and variants/)
SHA-256 of the downloaded archive: $sha

Run "ffmpeg -version" to print the exact configure line of the binary.
You may replace these two files with any other ffmpeg and ffprobe build.
TXT

#!/usr/bin/env bash
# Downloads the pinned BtbN LGPL ffmpeg build for linux (x86_64 or aarch64, by this machine) or windows, checks its SHA-256 and
# leaves ffmpeg, ffprobe, LICENSE-ffmpeg.txt and FFMPEG-SOURCE.txt in <outdir>.
# Usage: fetch-ffmpeg.sh <linux|windows> <outdir>
set -euo pipefail
# A month-end tag: BtbN deletes daily ones after about two weeks.
tag=autobuild-2026-11-30-12-45
build=ffmpeg-n8.1.3-1018-g945159fc5b
case "$1" in
linux)
    if [ "$(uname -m)" = aarch64 ]; then
        flavour=linuxarm64-lgpl-8.1
        sha=7bb6b61d7b6883f65ad77a674872e2884cbac6de4537bea9d7c99c99642c207c
    else
        flavour=linux64-lgpl-8.1
        sha=254dbd9798cfd2248168239121a3385f06c6d41919051ebe11a5317c2ac2af5e
    fi
    asset=$build-$flavour.tar.xz
    exe= ;;
windows)
    flavour=win64-lgpl-8.1
    asset=$build-$flavour.zip
    sha=a38f0e8a61686838186ac51e7b81afe3e23a5950b5e9346b38114689da8e02bc
    exe=.exe ;;
*) echo "usage: $0 <linux|windows> <outdir>" >&2; exit 2 ;;
esac
out="$(mkdir -p "$2" && cd "$2" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
curl -fsSL --retry 3 -o "$work/$asset" "https://github.com/BtbN/FFmpeg-Builds/releases/download/$tag/$asset"
echo "$sha  $work/$asset" | sha256sum -c -
if [ "$1" = linux ]; then tar -xf "$work/$asset" -C "$work"; else 7z x -y -o"$work" "$work/$asset" >/dev/null; fi
src="$work/$build-$flavour"
install -m 755 "$src/bin/ffmpeg$exe" "$src/bin/ffprobe$exe" "$out/"
install -m 644 "$src/LICENSE.txt" "$out/LICENSE-ffmpeg.txt"
cat > "$out/FFMPEG-SOURCE.txt" <<TXT
The bundled ffmpeg and ffprobe are FFmpeg n8.1.3 (build $build), licensed under the
GNU LGPL version 3 (built with --enable-version3, without --enable-gpl or --enable-nonfree).
The licence text is in LICENSE-ffmpeg.txt.

Source code:  https://github.com/FFmpeg/FFmpeg/tree/945159fc5ba05803b630b64bfe62ace6d50b85ad
Release base: https://github.com/FFmpeg/FFmpeg/tree/n8.1.3
Binary:       https://github.com/BtbN/FFmpeg-Builds/releases/tag/$tag ($asset)
Build scripts and configure line: https://github.com/BtbN/FFmpeg-Builds (scripts.d/50-ffmpeg.sh and variants/)
SHA-256 of the downloaded archive: $sha

Run "ffmpeg -version" to print the exact configure line of the binary.
You may replace these two files with any other ffmpeg and ffprobe build.
TXT

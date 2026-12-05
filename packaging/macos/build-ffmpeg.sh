#!/usr/bin/env bash
# Builds a static LGPL ffmpeg and ffprobe (with LAME for MP3) for one Rust target into
# ffmpeg-build/<arch>/. Usage: build-ffmpeg.sh <rust-target>
set -euo pipefail
ffmpeg_version=8.1.4
ffmpeg_sha=8155bdaf6640bfcec206d543a152832d1737a225eb64edf7d9e4f912f0f04bac
lame_version=3.100
lame_sha=ddfe36cab873794038ae2c1210557ad34857a4b6bdc515785d1da9e175b1da1e
arch="${1%%-*}"
root="$PWD/ffmpeg-build"
out="$root/out/$arch"
prefix="$root/prefix-$arch"
mkdir -p "$root/src" "$prefix" "$out"
cd "$root/src"
fetch() { curl -fsSL --retry 3 -o "$1" "$2" && echo "$3  $1" | shasum -a 256 -c -; tar -xf "$1"; }
fetch lame.tar.gz "https://downloads.sourceforge.net/project/lame/lame/$lame_version/lame-$lame_version.tar.gz" "$lame_sha"
fetch ffmpeg.tar.xz "https://ffmpeg.org/releases/ffmpeg-$ffmpeg_version.tar.xz" "$ffmpeg_sha"
cc="clang -arch $([ "$arch" = aarch64 ] && echo arm64 || echo "$arch")"
(
    cd "lame-$lame_version"
    ./configure --prefix="$prefix" --host="$arch-apple-darwin" --disable-shared --enable-static \
        --disable-frontend --disable-decoder CC="$cc"
    make -j"$(sysctl -n hw.ncpu)" && make install
)
configure=(
    --prefix="$prefix" --arch="$arch" --cc="$cc" --enable-cross-compile --target-os=darwin
    --disable-autodetect --disable-doc --disable-ffplay --enable-zlib --enable-libmp3lame
    --extra-cflags="-I$prefix/include" --extra-ldflags="-L$prefix/lib"
)
[ "$arch" = x86_64 ] && configure+=(--disable-x86asm)
(
    cd "ffmpeg-$ffmpeg_version"
    ./configure "${configure[@]}"
    make -j"$(sysctl -n hw.ncpu)" ffmpeg ffprobe
    install -m 755 ffmpeg ffprobe "$out/"
    cp COPYING.LGPLv2.1 "$out/LICENSE-ffmpeg.txt"
    cat > "$out/FFMPEG-SOURCE.txt" <<TXT
The bundled ffmpeg and ffprobe are FFmpeg $ffmpeg_version, built from the official source with
LAME $lame_version linked in statically. Both are licensed under the GNU LGPL version 2.1 or
later (no --enable-gpl, no --enable-nonfree). The licence text is in LICENSE-ffmpeg.txt.

FFmpeg source: https://ffmpeg.org/releases/ffmpeg-$ffmpeg_version.tar.xz (SHA-256 $ffmpeg_sha)
LAME source:   https://downloads.sourceforge.net/project/lame/lame/$lame_version/lame-$lame_version.tar.gz (SHA-256 $lame_sha)
Build script:  https://github.com/mottipython/bookworm-breakout/blob/master/packaging/macos/build-ffmpeg.sh
Configure:     ./configure ${configure[*]}
You may replace these two files with any other ffmpeg and ffprobe build.
TXT
)
if otool -L "$out/ffmpeg" "$out/ffprobe" | grep -E '/(opt|usr/local)/'; then
    echo "ffmpeg links a non-system library" >&2
    exit 1
fi

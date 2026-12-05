#!/bin/sh
# Renders the installer wizard art (needs ImageMagick and Inkscape).
set -e
cd "$(dirname "$0")/../.."
out=packaging/windows/art
font=assets/Comfortaa-Bold.otf
tmp=$(mktemp -d)
inkscape assets/bookworm-breakout.svg -w 1024 -o "$tmp/logo.png" >/dev/null 2>&1

big() { # width height name
  s=$(( $1 * 100 / 164 ))
  magick -size "$1x$2" gradient:'#2b2147'-'#1c1530' \
    \( "$tmp/logo.png" -resize $((s * 150 / 100))x \) -gravity north -geometry +0+$((s * 22 / 100)) -composite \
    -fill '#ff9f43' -font "$font" -pointsize $((s * 17 / 100)) -gravity south -annotate +0+$((s * 62 / 100)) 'Bookworm' \
    -fill '#ff5c7a' -pointsize $((s * 17 / 100)) -annotate +0+$((s * 40 / 100)) 'Breakout!' \
    -fill '#2bd4c4' -pointsize $((s * 9 / 100)) -annotate +0+$((s * 18 / 100)) "you bought 'em. let 'em out." \
    -fill '#ff9f43' -draw "rectangle 0,$(($2 - s * 5 / 100)) $1,$2" \
    "$out/$3.png"
}
big 164 314 wizard-100
big 246 471 wizard-150
big 328 628 wizard-200

small() { # size name
  magick -size "$1x$(($1 * 58 / 55))" xc:'#1c1530' \( "$tmp/logo.png" -resize $(($1 - 6))x \) -gravity center -composite "$out/$2.png"
}
small 55 small-100
small 83 small-150
small 110 small-200

for f in "$out"/*.png; do magick "$f" -alpha off BMP3:"${f%.png}.bmp"; rm "$f"; done
rm -rf "$tmp"

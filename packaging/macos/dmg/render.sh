#!/usr/bin/env bash
# Renders background.png (660x400) and background@2x.png. Needs ImageMagick; run from the repo root.
set -euo pipefail
font=assets/Comfortaa-Bold.otf
out=packaging/macos/dmg
for s in 1 2; do
    f() { echo $(($1 * s)); }
    magick -size $(f 660)x$(f 400) gradient:'#2b2147-#1c1530' \
        -font "$font" -gravity north -fill '#f3eeff' -pointsize $(f 25) \
        -annotate +0+$(f 26) "Drag me to Applications." \
        -fill '#ff9f43' -pointsize $(f 20) -annotate +0+$(f 60) "I'll take it from here." \
        -fill '#d9d0f0' -stroke none \
        -draw "roundrectangle $(f 80),$(f 282) $(f 220),$(f 304) $(f 11),$(f 11)" \
        -draw "roundrectangle $(f 440),$(f 282) $(f 580),$(f 304) $(f 11),$(f 11)" \
        -fill none -stroke '#ff9f43' -strokewidth $(f 5) \
        -draw "path 'M $(f 262),$(f 225) C $(f 300),$(f 180) $(f 360),$(f 180) $(f 396),$(f 224)'" \
        -draw "polyline $(f 372),$(f 217) $(f 398),$(f 226) $(f 393),$(f 199)" \
        -stroke none -gravity south -fill '#2bd4c4' -pointsize $(f 15) \
        -annotate +0+$(f 52) "Your freed books stay free." \
        -fill '#ada2c9' -pointsize $(f 12) \
        -annotate +0+$(f 24) "First time? System Settings > Privacy & Security > Open Anyway. Unsigned, not shady." \
        "$out/background$([ $s = 2 ] && echo @2x).png"
done

#!/bin/sh
# Render assets/icon.svg into assets/tejp.icns (the song folders' icon).
# Needs ImageMagick; run again after changing the SVG.
set -e
cd "$(dirname "$0")/.."
set_dir=$(mktemp -d)/tejp.iconset
mkdir -p "$set_dir"
for size in 16 32 128 256 512; do
    magick -background none -density 288 assets/icon.svg -resize ${size}x${size} "PNG32:$set_dir/icon_${size}x${size}.png"
    double=$((size * 2))
    magick -background none -density 288 assets/icon.svg -resize ${double}x${double} "PNG32:$set_dir/icon_${size}x${size}@2x.png"
done
iconutil -c icns -o assets/tejp.icns "$set_dir"
rm -r "$(dirname "$set_dir")"
echo "assets/tejp.icns: $(wc -c < assets/tejp.icns | tr -d ' ') bytes"

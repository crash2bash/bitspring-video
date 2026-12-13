#!/bin/bash
# Web versions of the storefront films: H.264, no sound, 2:1 crops (Aurora keeps its 2.37:1),
# two widths each, and a first-frame WebP poster at both widths.
# Usage, from website/: scripts/films.sh /path/to/storefront
# Needs ffmpeg with libx264 and lut3d. Orbit is HDR10 and goes through scripts/pq2sdr.py.
set -eu
SRC=${1:?storefront folder}
OUT=public
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
python3 -I scripts/pq2sdr.py "$TMP/pq2sdr.cube"
TAGS="setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=tv,sidedata=mode=delete:type=MASTERING_DISPLAY_METADATA,sidedata=mode=delete:type=CONTENT_LIGHT_LEVEL"
HDR="scale=in_color_matrix=bt2020:in_range=tv:out_range=pc,format=gbrpf32le,lut3d=file=$TMP/pq2sdr.cube,scale=out_color_matrix=bt709:out_range=tv,"
HALF="crop=iw:iw/2,"

film() { # name source filters small large crf-large crf-small
  local name=$1 src=$2 pre=$3
  for w in $4 $5; do
    local crf=$([ "$w" = "$5" ] && echo "$6" || echo "$7")
    ffmpeg -v error -y -i "$src" -an -vf "${pre}scale=$w:-2:flags=lanczos,format=yuv420p,$TAGS" \
      -c:v libx264 -preset slow -crf "$crf" -tune film -profile:v high -movflags +faststart "$OUT/video/$name-$w.mp4"
    ffmpeg -v error -y -i "$OUT/video/$name-$w.mp4" -frames:v 1 "$TMP/$name-$w.png"
    node -e 'require("sharp")(process.argv[1]).webp({ quality: 78 }).toFile(process.argv[2])' \
      "$TMP/$name-$w.png" "$OUT/images/$name-$w.webp"
  done
}

mkdir -p "$OUT/video"
film daybreak "$SRC/films/work/2/movie/Daybreak.mp4" "$HALF" 960 1920 25 27
film aurora "$SRC/films/work/3/movie/Aurora.mkv" "" 960 1920 28 27
film moonrise "$SRC/films/work/5/movie/Moonrise.mp4" "$HALF" 960 1920 25 27
# The skip-intro pair plays in a column, so they stop at 1280.
film spiral "$SRC/films/work/4/movie/Spiral.mp4" "$HALF" 640 1280 29 29
film orbit "$SRC/orbit/Film/Orbit.mp4" "$HDR$HALF" 640 1280 26 26
ls -la "$OUT/video"

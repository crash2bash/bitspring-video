#!/bin/bash
# Render both halves with exactly the same source, renderer and encoding.
set -eu
cd "$(dirname "$0")/.."
src=${1:-/Volumes/Dev/bsv-store-shots/frames/shot5.png}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cc -O2 ../scripts/upscale-check/upbench.c $(pkg-config --cflags --libs libplacebo vulkan) -o "$tmp/upbench"
ffmpeg -loglevel error -i "$src" -vf "scale=480:200:flags=bicubic+accurate_rnd+full_chroma_int:out_color_matrix=bt709:out_range=tv,format=yuv420p" -frames:v 1 -f rawvideo "$tmp/low.yuv"
render() {
  out=$1
  shift
  "$tmp/upbench" --in "$tmp/low.yuv" 480 200 8 420 --chroma center --out "$tmp/$out.rgb" 960 400 --iters 1 "$@"
  ffmpeg -loglevel error -y -f rawvideo -pix_fmt rgb48le -s 960x400 -i "$tmp/$out.rgb" -frames:v 1 "$tmp/$out.png"
  node -e 'require("sharp")(process.argv[1]).webp({quality:97}).toFile(process.argv[2])' "$tmp/$out.png" "public/images/$out.webp"
}
render lanczos --preset default
render faithful --shader ../crates/engine/shaders/film/Film_C4F16.glsl --opts downscaler=lanczos

#!/bin/bash
# Measure what the upscaling network gives, and what it costs, on this Mac.
#
#   scripts/upscale-check.sh <picture>...
#
# Each picture (a film frame saved without loss, 1920x1080 or larger; `FRAMES` below says
# where open ones are) is brought to 1920x1080 and taken as the truth, made smaller the way a
# file of a lower resolution would hold it (bicubic, 4:2:0, 8 bits), brought back to its size
# through the renderer the player uses (scripts/upscale-check/upbench.c, built here; without
# its dither and debanding, so that only the scaling differs), and compared with the truth:
# PSNR and SSIM of luma, and VMAF, which follows what a viewer sees more closely. Three cases:
#
#   x2      540p back to 1080p: the picture of 1080p on a 4K screen, at half its size
#   x1.33   810p back to 1080p: that of 1080p on a 2560x1440 or a laptop's screen. The network
#           doubles the picture and the renderer brings it down, with Lanczos and on the values
#           the file holds; `net, soft down` is how that was done before 2026-12-11, with the
#           presets' filter for making a picture smaller, and `net, down as light` how it was
#           done until 2026-12-12, with Lanczos in linear light
#   x2 q30  as x2, through x264 at crf 30: a low-bitrate file
#
# and for each: Lanczos, the renderer's best filter (ewa_lanczossharp), the two networks of
# the settings (crates/engine/shaders/film, trained by scripts/upscale-train), and ArtCNN's
# two, which the player used until 2026-12-11 and ours are held against. The last column is
# not of those pictures but of the real thing: what one picture takes on the GPU from
# 1920x1080 to 3840x2160 (x2) or to 2560x1440 (x1.33).
#
# FRAMES: first frames of https://media.xiph.org/video/derf/y4m/ (crowd_run_1080p50.y4m and
# the like, or Netflix_*_4096x2160_*.y4m). Not frames of Tears of Steel or Sintel: our networks
# were trained on those films, and a picture a network has seen says nothing of the next one.
#   ffmpeg -i https://media.xiph.org/video/derf/y4m/crowd_run_1080p50.y4m -frames:v 1 crowd_run.png
#
# Needs ffmpeg with libx264 and libvmaf, and libplacebo and Vulkan through pkg-config.
set -euo pipefail
[ $# -gt 0 ] || { sed -n '2,30p' "$0"; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
film=$here/../crates/engine/shaders/film
artcnn=$here/../crates/engine/shaders/artcnn
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cc -O2 "$here/upscale-check/upbench.c" $(pkg-config --cflags --libs libplacebo vulkan) -o "$work/upbench"
ff() { ffmpeg -hide_banner -loglevel error -nostdin -y "$@"; }
raw16() { echo "-f rawvideo -pix_fmt yuv444p16le -s $1"; }
fail() { echo "upscale-check: $*" >&2; exit 1; }

# compare <result.rgb> <truth.rgb> <WxH>: "PSNR SSIM VMAF" of the result against the truth
compare() {
  local io="-f rawvideo -pix_fmt rgb48le -s $3" to="scale=out_color_matrix=bt709:out_range=tv,format=yuv420p10le"
  ffmpeg -hide_banner -nostats -nostdin $io -i "$1" $io -i "$2" \
    -lavfi "[0]$to,split=3[a][b][c];[1]$to,split=3[d][e][f];[a][d]psnr[p];[b][e]ssim[s];[c][f]libvmaf[v]" \
    -map "[p]" -f null - -map "[s]" -f null - -map "[v]" -f null - 2>&1 |
    awk '/Parsed_psnr/ { for (i = 1; i <= NF; i++) if ($i ~ /^y:/) p = substr($i, 3) }
         /Parsed_ssim/ { for (i = 1; i <= NF; i++) if ($i ~ /^Y:/) s = substr($i, 3) }
         /VMAF score/  { v = $NF }
         END { print p, s, v }'
}

# way <name> <case>: the renderer's arguments for it, in `args`. As the player does it
# (bsv_gpu_render), what the network doubled is brought down with Lanczos, and where it is
# brought down (x1.33) on the file's values and not in linear light.
ways=("Lanczos" "ewa_lanczossharp" "net" "net, soft down" "net, down as light" "net, restoring" "ArtCNN" "ArtCNN, restoring")
way() {
  local down=downscaler=lanczos
  [ "$2" = "x1.33" ] && down+=,disable_linear_scaling=yes
  case $1 in
    "Lanczos")            args=(--preset default) ;;
    "ewa_lanczossharp")   args=(--preset high) ;;
    "net")                args=(--shader "$film/Film_C4F16.glsl" --opts "$down") ;;
    "net, soft down")     args=(--shader "$film/Film_C4F16.glsl" --opts downscaler=hermite) ;;
    "net, down as light") args=(--shader "$film/Film_C4F16.glsl" --opts downscaler=lanczos) ;;
    "net, restoring")     args=(--shader "$film/Film_C4F16_Restoring.glsl" --opts "$down") ;;
    "ArtCNN")             args=(--shader "$artcnn/ArtCNN_C4F16.glsl" --opts "$down") ;;
    "ArtCNN, restoring")  args=(--shader "$artcnn/ArtCNN_C4F16_DS.glsl" --opts "$down") ;;
  esac
}
burst() { awk '{ for (i = 1; i < NF; i++) if ($i == "burst") print $(i + 1) }'; }

# label | the truth | what the file holds | crf | what the GPU's time is taken for
cases=("x2|1920x1080|960x540||3840x2160" "x1.33|1920x1080|1440x810||2560x1440" "x2 q30|1920x1080|960x540|30|3840x2160")
printf '%-8s %-18s %8s %8s %7s %9s\n' "" "" "PSNR dB" "SSIM" "VMAF" "GPU ms"
for c in "${cases[@]}"; do
  IFS='|' read -r label big small crf screen <<<"$c"
  W=${big%x*}; H=${big#*x}; w=${small%x*}; h=${small#*x}
  n=0
  for picture in "$@"; do
    n=$((n + 1))
    # The truth is the picture's middle, so that every picture is the same size.
    ff -i "$picture" -vf "scale=$W:$H:force_original_aspect_ratio=increase:flags=lanczos,crop=$W:$H,scale=out_color_matrix=bt709:out_range=tv:flags=accurate_rnd+full_chroma_int,format=yuv444p16le" \
      -frames:v 1 -f rawvideo "$work/truth.yuv"
    "$work/upbench" --in "$work/truth.yuv" $W $H 16 444 --out "$work/truth.$n.rgb" $W $H --iters 1 >/dev/null
    # The same picture as a file of its own size holds it, for the GPU's time.
    ff $(raw16 $big) -i "$work/truth.yuv" -vf format=yuv420p -frames:v 1 -f rawvideo "$work/whole.$n.yuv"
    to="scale=$w:$h:flags=bicubic+accurate_rnd+full_chroma_int,format=yuv420p"
    if [ -z "$crf" ]; then
      ff $(raw16 $big) -i "$work/truth.yuv" -vf "$to" -sws_dither none -frames:v 1 -f rawvideo "$work/small.$n.yuv"
    else
      # The same picture six times over: the fifth is one that was predicted, as most of a film's are.
      ff $(raw16 $big) -r 24 -stream_loop 5 -i "$work/truth.yuv" -vf "$to" -c:v libx264 -crf "$crf" -bf 0 -frames:v 6 "$work/small.mp4"
      ff -i "$work/small.mp4" -vf "select=eq(n\,4)" -frames:v 1 -f rawvideo -pix_fmt yuv420p "$work/small.$n.yuv"
    fi
  done
  for name in "${ways[@]}"; do
    case $name in "net, soft down" | "net, down as light") [ "$label" != "x1.33" ] && continue ;; esac
    way "$name" "$label"
    sums="0 0 0 0"
    for i in $(seq 1 $n); do
      # swscale puts the two colour planes of 4:2:0 in the middle of each four pixels.
      "$work/upbench" --in "$work/small.$i.yuv" $w $h 8 420 --chroma center --out "$work/out.rgb" $W $H --iters 1 "${args[@]}" >/dev/null
      scores=$(compare "$work/out.rgb" "$work/truth.$i.rgb" $big) || fail "ffmpeg could not compare the pictures (is it built with libvmaf?)"
      [ "$(wc -w <<<"$scores")" -eq 3 ] || fail "ffmpeg gave no PSNR, SSIM or VMAF (is it built with libvmaf?): '$scores'"
      ms=$("$work/upbench" --in "$work/whole.$i.yuv" $W $H 8 420 --chroma center --out - ${screen%x*} ${screen#*x} --iters 12 "${args[@]}" | burst)
      [ -n "$ms" ] || fail "no time for $name"
      sums=$(echo "$sums $scores $ms" | awk '{ print $1 + $5, $2 + $6, $3 + $7, $4 + $8 }')
    done
    echo "$sums $n" | awk -v l="$label" -v w="$name" '{ printf "%-8s %-18s %8.2f %8.4f %7.2f %9.1f\n", l, w, $1 / $5, $2 / $5, $3 / $5, $4 / $5 }'
  done
done

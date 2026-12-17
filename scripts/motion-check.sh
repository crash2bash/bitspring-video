#!/bin/bash
# Measure how near the truth the pictures are that the player draws between two of a film's
# (the "smooth" setting), on this Mac.
#
#   scripts/motion-check.sh <film> [start in seconds] [seconds] [player arguments...]
#
# Takes a stretch of the film, leaves out every second picture, and plays what is left with
# the setting on. The player is told (BSV_MOTION_CHECK) to draw every picture between two for
# the moment half-way, which is the moment of the picture left out, and to write the
# brightness of each to a file. Those are then compared with the pictures left out, and
# beside them what a player without the setting shows at that moment (the picture before,
# held) and what mixing the two neighbours gives.
#
# The film is halved in rate, so what is asked here is twice as hard as what the setting is
# asked while a film plays: at 24 pictures a second something moves half as far between two.
#
# Needs ffmpeg and ffprobe, python3 with numpy, and the player built (cargo build). The
# player's window has to be on screen and uncovered for as long as the stretch lasts.
#
# With --software after the seconds the pictures are decoded on the processor: the other
# road by which a picture reaches the finder of movement.
set -euo pipefail

film=${1:?"usage: scripts/motion-check.sh <film> [start] [seconds] [player arguments...]"}
start=${2:-60}
seconds=${3:-20}
shift $(( $# < 3 ? $# : 3 ))

root=$(cd "$(dirname "$0")/.." && pwd)
player="$root/target/debug/bitspring-video"
[ -x "$player" ] || { echo "build the player first: cargo build" >&2; exit 1; }

work=$(mktemp -d "${TMPDIR:-/tmp}/motion-check.XXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir "$work/drawn"

rate=$(ffprobe -v error -select_streams v:0 -show_entries stream=r_frame_rate -of csv=p=0 "$film")
IFS=, read -r width height <<<"$(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=p=0 "$film")"
half=$(python3 -c "from fractions import Fraction as F; print(F('$rate') / 2)")

# The pictures of the stretch as they are, brightness only and in the film's own range of
# levels (as 8 bits, which is what is played below): the truth, and the neighbours.
# Every decoded picture once, as the half below counts them: no picture repeated or dropped
# to keep a rate.
ffmpeg -v error -ss "$start" -t "$seconds" -i "$film" -map 0:v:0 -an -sn -vf "format=yuv420p,extractplanes=y" \
    -fps_mode passthrough -f rawvideo "$work/all.gray"

# Every second one, at half the rate, kept as near as a film's formats get to untouched.
ffmpeg -v error -ss "$start" -t "$seconds" -i "$film" -map 0:v:0 -an -sn \
    -vf "select='not(mod(n\,2))',setpts=N/($half)/TB" -r "$half" \
    -c:v libx265 -preset fast -crf 4 -pix_fmt yuv420p -tag:v hvc1 \
    -x265-params "log-level=error:colorprim=bt709:transfer=bt709:colormatrix=bt709:range=limited" \
    "$work/half.mkv"

echo '{"interpolation":"smooth"}' >"$work/settings.json"
quit=$(python3 -c "import math; print(math.ceil($seconds) + 4)")
if ! BSV_MOTION_CHECK="$work/drawn" "$player" --settings "$work/settings.json" --no-sound \
    --script "$quit:quit" "$@" "$work/half.mkv" >"$work/player.log" 2>&1; then
    tail -n 20 "$work/player.log" >&2
    echo "the player did not play the stretch through" >&2
    exit 1
fi

python3 "$root/scripts/motion-check/score.py" "$work/drawn" "$work/all.gray" "$width" "$height" "$half"

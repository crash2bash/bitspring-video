#!/bin/bash
# Put what was built in MSYS2 for Windows, and the libraries it needs, into one folder:
# the player's core (bitspring_video_core.dll), which the Windows application loads, and
# bitspring-video.exe, the same player without the application around it (for `--displays`,
# `--info` and scripted runs).
#
#   scripts/package-windows.sh        (in an MSYS2 UCRT64 shell, after
#                                      `cargo build --release -p bitspring-video -p bsv-winhost`)
#
# The application itself (windows/BitSpringVideo) is built separately with `dotnet build`,
# and its output goes into the same folder: see .github/workflows/windows.yml.
#
# With BSV_WINDOWS_LIBS naming the folder scripts/build-libraries-windows.sh made, the
# libraries are taken from there and from nowhere else; scripts/release-windows.sh does so, and
# makes what is given to other people. Without it they are MSYS2's, whose FFmpeg includes GPL
# parts: a folder made that way is for trying the player out, not for handing on.
set -euo pipefail
cd "$(dirname "$0")/.."

OUT="${BSV_PACKAGE:-target/bundle/BitSpring-Video-windows}"
rm -rf "$OUT"
mkdir -p "$OUT"
cp target/release/bitspring-video.exe target/release/bitspring_video_core.dll "$OUT/"

if [ -n "${BSV_WINDOWS_LIBS:-}" ]; then
  # Every library the two load, and those load in turn. One that is neither there nor
  # Windows' own stops the packaging.
  libs="$(cygpath -u "$BSV_WINDOWS_LIBS")/bin"
  system="$(cygpath -u "$SYSTEMROOT")/System32"
  waiting=("$OUT/bitspring-video.exe" "$OUT/bitspring_video_core.dll")
  while [ "${#waiting[@]}" -gt 0 ]; do
    file="${waiting[0]}"
    waiting=("${waiting[@]:1}")
    while read -r need; do
      [ ! -f "$OUT/$need" ] || continue
      if [ -f "$libs/$need" ]; then
        cp "$libs/$need" "$OUT/"
        waiting+=("$OUT/$need")
      elif [[ "${need,,}" != api-ms-win-* && ! -f "$system/$need" ]]; then
        echo "$(basename "$file") needs $need, which is not in $libs" >&2
        exit 1
      fi
    done < <(objdump -p "$file" | sed -n 's/^\tDLL Name: //p')
  done
else
  # Every library the two load that comes from MSYS2 rather than from Windows itself.
  ntldd -R "$OUT/bitspring-video.exe" "$OUT/bitspring_video_core.dll" |
    awk '{ print $3 }' | grep -i -E 'ucrt64|mingw64|clang64' | sort -u |
    while read -r dll; do
      cp "$(cygpath -u "$dll")" "$OUT/"
    done
fi

echo "$(find "$OUT" -name '*.dll' | wc -l) libraries, $(du -sh "$OUT" | cut -f1) in $OUT"

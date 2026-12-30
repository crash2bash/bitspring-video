#!/bin/bash
# Makes the Windows player as it is given to other people: a folder to be unpacked anywhere,
# with everything the player needs and the licence of everything in it, that folder as a zip,
# and the source of all of it, to be published beside it.
#
#   scripts/release-windows.sh              # target/release-windows/BitSpring-Video-<version>-windows-x64/ and .zip
#   scripts/release-windows.sh --sources    # and BitSpring-Video-<version>-windows-source.tar
#
# In an MSYS2 UCRT64 shell with rust, after scripts/build-libraries-windows.sh. The application
# needs the .NET 10 SDK: `dotnet` on the PATH, or named by $DOTNET.
#
# It is not signed, and there is no installer.
set -euo pipefail
cd "$(dirname "$0")/.."

[ "${MSYSTEM:-}" = UCRT64 ] || { echo "this is run in an MSYS2 UCRT64 shell" >&2; exit 1; }
case "${1:-}" in "" | --sources) ;; *) echo "unknown: $1" >&2; exit 1 ;; esac
DOTNET="${DOTNET:-$(command -v dotnet || true)}"
[ -n "$DOTNET" ] || { echo "the .NET 10 SDK is missing: name its dotnet.exe in DOTNET" >&2; exit 1; }

# Built to the end, and by the script as it is now: the source published with the player is
# that script's archives, so the libraries in it must be what they make.
LIBS="${BSV_WINDOWS_LIBS_HOME:-$PWD/target/windows-libs}/prefix"
if [ "$(cat "$LIBS/.ready" 2>/dev/null)" != "$(sha256sum scripts/build-libraries-windows.sh | cut -d' ' -f1)" ]; then
  echo "the libraries in $LIBS were not built to the end by scripts/build-libraries-windows.sh as it is now: run it" >&2
  exit 1
fi
export BSV_WINDOWS_LIBS="$(cygpath -m "$LIBS")"

VERSION="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' Cargo.toml)"
[ -n "$VERSION" ] || { echo "Cargo.toml no longer says the version where it is looked for" >&2; exit 1; }
HOME_DIR="target/release-windows"
NAME="BitSpring-Video-$VERSION-windows-x64"
OUT="$HOME_DIR/$NAME"

# A login shell of MSYS2's may start without these, and NuGet stops without them.
export USERPROFILE="${USERPROFILE:-$(cygpath -w -F 40)}" APPDATA="${APPDATA:-$(cygpath -w -F 26)}"
export LOCALAPPDATA="${LOCALAPPDATA:-$(cygpath -w -F 28)}" ProgramFiles="${ProgramFiles:-$(cygpath -w -F 38)}"
# Where things lay on the machine that built it, its owner's name among them, is nobody's to know.
CRATES="$(cygpath -w "${CARGO_HOME:-$USERPROFILE/.cargo}")"
export RUSTFLAGS="--remap-path-prefix=$CRATES=cargo --remap-path-prefix=$(cygpath -w "$PWD")=bitspring-video"

echo "Building BitSpring Video $VERSION"
cargo build --locked --release -p bitspring-video -p bsv-winhost
BSV_PACKAGE="$HOME_DIR/core" scripts/package-windows.sh

APP=windows/BitSpringVideo/bin/x64/Release/net10.0-windows10.0.19041.0/win-x64
# From nothing: what an earlier build left in the folder is not in the application now.
rm -rf windows/BitSpringVideo/bin/x64/Release windows/BitSpringVideo/obj/x64/Release
"$DOTNET" build windows/BitSpringVideo/BitSpringVideo.csproj -c Release -p:Platform=x64 --nologo -v quiet

rm -rf "$OUT"
cp -r "$APP" "$OUT"
rm -f "$OUT"/*.pdb
# Which of the Windows App SDK's libraries has which classes, for the Store's package
# (packaging/msstore): kept beside the folder it is of.
find windows/BitSpringVideo/obj/x64/Release -name WindowsAppSDK.manifest -exec cp {} "$OUT.WindowsAppSDK.manifest" \;
[ -s "$OUT.WindowsAppSDK.manifest" ] || { echo "the build left no WindowsAppSDK.manifest" >&2; exit 1; }
for file in "$HOME_DIR"/core/*; do
  [ ! -e "$OUT/$(basename "$file")" ] || { echo "in both halves: $(basename "$file")" >&2; exit 1; }
done
cp "$HOME_DIR"/core/* "$OUT/"

if grep -qaF "$(cygpath -w "$USERPROFILE")" "$OUT"/*.dll "$OUT"/*.exe; then
  echo "the folder of this machine's user is named in: $(grep -laF "$(cygpath -w "$USERPROFILE")" "$OUT"/*.dll "$OUT"/*.exe)" >&2
  exit 1
fi
PACKAGES="$("$DOTNET" nuget locals global-packages --list | sed -n 's/^global-packages: //p' | tr -d '\r')"
PYTHONUTF8=1 PYTHONDONTWRITEBYTECODE=1 python scripts/licenses-windows.py --libraries "$BSV_WINDOWS_LIBS" \
  --packages "$PACKAGES" --assets windows/BitSpringVideo/obj/project.assets.json \
  --rust "$(cygpath -m "$MINGW_PREFIX")/share/doc/rustc/COPYRIGHT-library.html" "$OUT"

rm -f "$OUT.zip"
python -c 'import shutil, sys; shutil.make_archive(sys.argv[1], "zip", sys.argv[2], sys.argv[3])' "$OUT" "$HOME_DIR" "$NAME"
echo "$OUT ($(du -sh "$OUT" | cut -f1)), zipped $(du -h "$OUT.zip" | cut -f1)"
if [ "${1:-}" = --sources ]; then
  scripts/build-libraries-windows.sh --sources "$HOME_DIR/BitSpring-Video-$VERSION-windows-source.tar"
fi

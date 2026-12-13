#!/bin/bash
# Build "BitSpring Video.app" into target/bundle, with everything it needs inside.
#
#   scripts/bundle-macos.sh
#
# The libraries are the ones scripts/build-libraries-macos.sh made (FFmpeg's LGPL parts,
# decoders only; all of them for the oldest macOS the app runs on), where they are:
# $BSV_MAC_LIBS, or target/macos-libs/prefix; MoltenVK alone is Homebrew's. Without them
# Homebrew's are taken, whose FFmpeg includes GPL parts (x264, x265) and which are built for
# the macOS of this machine: an app built that way is for your own use, not to be given out.
# The licence of each library goes into Contents/Resources/Licenses.txt.
set -euo pipefail
cd "$(dirname "$0")/.."

LIBS="${BSV_MAC_LIBS:-${BSV_MAC_LIBS_HOME:-$PWD/target/macos-libs}/prefix}"
if [ -f "$LIBS/lib/pkgconfig/libavcodec.pc" ]; then
  # Absolute, with its links resolved: cargo runs the engine's build script from the
  # engine's own folder, and the libraries are named by where they really are.
  export BSV_MAC_LIBS="$(cd "$LIBS" && pwd -P)"
  # Built to the end, and by the script as it is now: the source published with the app is
  # that script's archives, so the libraries in it must be what they make.
  if [ "$(cat "$BSV_MAC_LIBS/.ready" 2>/dev/null)" != "$(shasum -a 256 scripts/build-libraries-macos.sh | cut -d' ' -f1)" ]; then
    echo "the libraries in $BSV_MAC_LIBS were not built to the end by scripts/build-libraries-macos.sh as it is now: run it again" >&2
    exit 1
  fi
  echo "Libraries: $BSV_MAC_LIBS"
elif [ -n "${BSV_MAC_LIBS:-}" ]; then
  echo "BSV_MAC_LIBS names $BSV_MAC_LIBS, which has no libraries in it" >&2
  exit 1
else
  unset BSV_MAC_LIBS
  echo "Libraries: Homebrew's, whose FFmpeg is GPL: this app is not to be given out (see scripts/build-libraries-macos.sh)" >&2
fi

NAME="BitSpring Video"
IDENTIFIER="app.bitspring.video"
VERSION=$(cargo metadata --locked --no-deps --format-version 1 |
  python3 -c 'import json,sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"] == "bitspring-video"))')
APP="target/bundle/$NAME.app"
MOLTENVK="$(brew --prefix molten-vk)/lib/libMoltenVK.dylib"

echo "Building $NAME $VERSION"
# BSV_CARGO_FEATURES: "app-store" for the App Store's build (scripts/package-app-store.sh).
cargo build --locked --release -p bitspring-video ${BSV_CARGO_FEATURES:+--features "$BSV_CARGO_FEATURES"}
# The build took the libraries it was pointed at, and not others lying in a folder that a
# different library's .pc file names: whatever is not the system's is from there.
FFMPEG_LIBS="avcodec|avdevice|avfilter|avformat|avutil|postproc|swresample|swscale"
if [ -n "${BSV_MAC_LIBS:-}" ]; then
  stray="$(otool -L target/release/bitspring-video | tail -n +2 | awk '{print $1}' |
    grep -v -E '^(/usr/lib/|/System/)' | grep -v "^$BSV_MAC_LIBS/" || true)"
  [ -z "$stray" ] || { echo "the player is linked with libraries from elsewhere than $BSV_MAC_LIBS: $stray" >&2; exit 1; }
fi

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/vulkan/icd.d" "$APP/Contents/Frameworks"
cp target/release/bitspring-video "$APP/Contents/MacOS/bitspring-video"

# The app's icon, at every size the system asks for.
ICONSET="$(mktemp -d)/AppIcon.iconset"
mkdir -p "$ICONSET"
for size in 16 32 128 256 512; do
  sips -z $size $size assets/icon/icon.png --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
  sips -z $((size * 2)) $((size * 2)) assets/icon/icon.png --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"
rm -rf "$(dirname "$ICONSET")"

# The icons for its files: one for each format, with the format's name on it, and one with no
# name for any other video. Each line: the name, then the types that are files of that format
# (other players give Matroska and WebM type names of their own, and the one installed first
# wins, so theirs are listed too).
FORMATS="M3U public.m3u-playlist
MKV org.matroska.mkv io.iina.mkv io.mpv.mkv
WEBM org.webmproject.webm io.iina.webm io.mpv.webm
MP4 public.mpeg-4
M4V com.apple.m4v-video
MOV com.apple.quicktime-movie
TS public.mpeg-2-transport-stream
M2TS public.avchd-mpeg-2-transport-stream
AVI public.avi"
ICONS="$(mktemp -d)"
xcrun swiftc -O assets/icon/make-document-icon.swift -o "$ICONS/draw"
document_type() { # format name ("" for none), then its types
  local format=$1 icon="Document${1:+-$1}"
  shift
  "$ICONS/draw" "$format" "$ICONS/$icon.iconset"
  iconutil -c icns "$ICONS/$icon.iconset" -o "$APP/Contents/Resources/$icon.icns"
  echo "    <dict>"
  echo "      <key>CFBundleTypeName</key><string>${format:+$format }Video</string>"
  echo "      <key>CFBundleTypeRole</key><string>Viewer</string>"
  echo "      <key>CFBundleTypeIconFile</key><string>$icon</string>"
  echo "      <key>LSHandlerRank</key><string>Alternate</string>"
  echo "      <key>LSItemContentTypes</key>"
  echo "      <array>$(printf '<string>%s</string>' "$@")</array>"
  echo "    </dict>"
}
DOCUMENT_TYPES="$(
  while read -r format types; do
    # shellcheck disable=SC2086
    document_type "$format" $types
  done <<<"$FORMATS"
  document_type "" public.movie public.video
)"
rm -rf "$ICONS"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>$NAME</string>
  <key>CFBundleDisplayName</key><string>$NAME</string>
  <key>CFBundleIdentifier</key><string>$IDENTIFIER</string>
  <key>CFBundleExecutable</key><string>bitspring-video</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>LSMinimumSystemVersion</key><string>26.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.video</string>
  <key>NSHighResolutionCapable</key><true/>
  <!-- Shown by macOS the first time a video is opened from one of these places. -->
  <key>NSDocumentsFolderUsageDescription</key><string>Find subtitles, audio tracks and episodes in the same folder as the video.</string>
  <key>NSDownloadsFolderUsageDescription</key><string>Find subtitles, audio tracks and episodes in the same folder as the video.</string>
  <key>NSDesktopFolderUsageDescription</key><string>Find subtitles, audio tracks and episodes in the same folder as the video.</string>
  <key>NSRemovableVolumesUsageDescription</key><string>Open videos and related files on this drive.</string>
  <key>NSNetworkVolumesUsageDescription</key><string>Open videos and related files on this network drive.</string>
  <key>NSLocalNetworkUsageDescription</key><string>Let a TV discover this Mac and play videos from shared folders after you approve the TV.</string>
  <key>NSPrincipalClass</key><string>NSApplication</string>
  <!-- Every entry is offered in "Open With" and never takes a file type away from the player
       already chosen (the rank). Each names a picture for its files: without one a video file
       shows the system's camcorder page even where this player is the one chosen to open it. -->
  <key>CFBundleDocumentTypes</key>
  <array>
$DOCUMENT_TYPES
  </array>
  <!-- Types macOS does not know by itself. -->
  <key>UTImportedTypeDeclarations</key>
  <array>
    <dict>
      <key>UTTypeIdentifier</key><string>org.matroska.mkv</string>
      <key>UTTypeDescription</key><string>Matroska video</string>
      <key>UTTypeConformsTo</key><array><string>public.movie</string></array>
      <key>UTTypeTagSpecification</key>
      <dict><key>public.filename-extension</key><array><string>mkv</string></array></dict>
    </dict>
    <dict>
      <key>UTTypeIdentifier</key><string>org.webmproject.webm</string>
      <key>UTTypeDescription</key><string>WebM video</string>
      <key>UTTypeConformsTo</key><array><string>public.movie</string></array>
      <key>UTTypeTagSpecification</key>
      <dict><key>public.filename-extension</key><array><string>webm</string></array></dict>
    </dict>
  </array>
</dict>
</plist>
PLIST

for folder in crates/player/macos/Locales/*.lproj; do
  ditto "$folder" "$APP/Contents/Resources/${folder##*/}"
done

# Libraries. MoltenVK is not linked: the Vulkan loader opens it at run time through the
# driver description written below, so it is named here by hand.
python3 scripts/gather-libraries.py --licenses "$APP/Contents/Resources/Licenses.txt" \
  ${BSV_MAC_LIBS:+--only-from "$BSV_MAC_LIBS"} "$APP" "$MOLTENVK"
if [ -n "${BSV_MAC_LIBS:-}" ]; then
  # Every FFmpeg library given out says itself that it is LGPL, and none of the GPL encoders
  # came along.
  for lib in "$APP"/Contents/Frameworks/lib*.dylib; do
    name="$(basename "$lib" | cut -d. -f1)"
    [[ "$name" =~ ^lib($FFMPEG_LIBS)$ ]] || continue
    licence="$(strings "$lib" | sed -n "s/^$name license: //p")"
    [ "$licence" = "LGPL version 2.1 or later" ] \
      || { echo "the bundled $name says it is under \"$licence\"" >&2; exit 1; }
  done
  gpl="$(cd "$APP/Contents/Frameworks" && ls | grep -E '^lib(x264|x265|SvtAv1|mp3lame|vmaf|vpx)' || true)"
  [ -z "$gpl" ] || { echo "encoders that are not to be given out are in the bundle: $gpl" >&2; exit 1; }
fi
cat > "$APP/Contents/Resources/vulkan/icd.d/MoltenVK_icd.json" <<JSON
{
    "file_format_version": "1.0.0",
    "ICD": {
        "library_path": "../../../Frameworks/libMoltenVK.dylib",
        "api_version": "1.4.0",
        "is_portability_driver": true
    }
}
JSON

# Changing a library's references breaks its signature, and Apple silicon runs nothing
# unsigned. An ad hoc signature (no certificate) is enough on the machine that built it.
find "$APP/Contents/Frameworks" -name '*.dylib' -exec codesign --force --sign - {} + 2>/dev/null
codesign --force --sign - "$APP"
codesign --verify --deep --strict "$APP"

du -sh "$APP" | awk '{print "Built: '"$APP"' (" $1 ")"}'

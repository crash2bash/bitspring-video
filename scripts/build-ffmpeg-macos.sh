#!/bin/bash
# Builds the FFmpeg the Mac app is given out with: LGPL parts only, decoders only (and PNG for
# saving a frame), for Apple silicon.
#
#   scripts/build-ffmpeg-macos.sh
#
# Everything is kept under $BSV_FFMPEG_HOME (default: target/ffmpeg-macos): the archive as
# downloaded (src/), the build tree (build/) and the libraries the engine is pointed at
# (prefix/). Build and bundle with it:
#
#   BSV_FFMPEG="$PWD/target/ffmpeg-macos/prefix" cargo build --release
#   scripts/bundle-macos.sh        # takes target/ffmpeg-macos/prefix by itself when it is there
#
# What is left out of Homebrew's FFmpeg, and why:
# - --enable-gpl and --enable-version3: x264, x265 (GPL) and the rest are encoders, which a
#   player has no use for. Without them FFmpeg is under the LGPL 2.1 or later, which lets an
#   MIT-licensed app ship it as libraries of their own that anyone can replace.
# - TLS (OpenSSL, which is Apache-2.0 and would need --enable-version3, or SecureTransport):
#   the engine opens files and, for the torrent stream and the TV share, plain http on this
#   machine's loopback ("file,http,tcp" in bsv.c); it never asks for https.
# - libvpx, libopus, SVT-AV1, lame, vmaf: FFmpeg's own decoders read VP8, VP9, Opus and MP3,
#   and dav1d reads AV1 where the Mac's video decoder does not.
# - Everything FFmpeg would otherwise find by itself (--disable-autodetect): what is used is
#   named below, so the build does not change with what happens to be installed.
#
# dav1d is Homebrew's (BSD-2-Clause) and is bundled beside FFmpeg. The archive comes from
# ffmpeg.org and is checked against the sum written here: the same one
# scripts/android/build-libraries.sh uses.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
HOME_DIR="${BSV_FFMPEG_HOME:-$ROOT/target/ffmpeg-macos}"
mkdir -p "$HOME_DIR"
HOME_DIR="$(cd "$HOME_DIR" && pwd -P)" # the build runs in a folder of its own
JOBS="$(sysctl -n hw.ncpu)"
MACOS_MIN=26.0 # as MACOSX_DEPLOYMENT_TARGET in .cargo/config.toml

VERSION=9.1
ADDRESS="https://ffmpeg.org/releases/ffmpeg-$VERSION.tar.xz"
SUM=1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433

[ "$(uname -s)" = Darwin ] || { echo "this builds for the Mac, on a Mac" >&2; exit 1; }
DAV1D="$(brew --prefix dav1d 2>/dev/null)"
[ -f "$DAV1D/lib/pkgconfig/dav1d.pc" ] || { echo "dav1d is missing: brew install dav1d" >&2; exit 1; }

SRC_DIR="$HOME_DIR/src"
ARCHIVE="$SRC_DIR/ffmpeg-$VERSION.tar.xz"
BUILD="$HOME_DIR/build"
PREFIX="$HOME_DIR/prefix"
mkdir -p "$SRC_DIR"
if [ ! -f "$ARCHIVE" ]; then
    echo "fetching FFmpeg $VERSION" >&2
    curl -fsSL --retry 3 -o "$ARCHIVE.part" "$ADDRESS"
    mv "$ARCHIVE.part" "$ARCHIVE"
fi
echo "$SUM  $ARCHIVE" | shasum -a 256 -c - >/dev/null \
    || { echo "$ARCHIVE does not match its checksum" >&2; exit 1; }
# Unpacked afresh each time: what is built is what the checksum vouches for, never a tree
# changed since or left half unpacked.
SRC="$SRC_DIR/ffmpeg-$VERSION"
rm -rf "$SRC"
tar -xf "$ARCHIVE" -C "$SRC_DIR"

CONFIGURE=(
    --prefix="$PREFIX"
    --arch=aarch64 --target-os=darwin --cc=clang
    --extra-cflags="-arch arm64 -mmacosx-version-min=$MACOS_MIN"
    --extra-ldflags="-arch arm64 -mmacosx-version-min=$MACOS_MIN"
    --enable-shared --disable-static
    --disable-programs --disable-doc --disable-debug
    --disable-avdevice
    --disable-autodetect
    --enable-pthreads --enable-zlib --enable-bzlib
    # Subtitles in other character sets. With nothing autodetected configure looks for iconv
    # in libc alone, and on the Mac it is a library of the system's of its own.
    --enable-iconv --extra-libs=-liconv
    --enable-videotoolbox
    --enable-libdav1d
    --disable-encoders --enable-encoder=png
    --disable-muxers
    --disable-protocols --enable-protocol=file,http,tcp
)

# Only Homebrew's dav1d is to be found through pkg-config, nothing else installed.
export PKG_CONFIG_LIBDIR="$DAV1D/lib/pkgconfig"
export PKG_CONFIG_PATH=""

rm -rf "$BUILD" "$PREFIX"
mkdir -p "$BUILD"
( cd "$BUILD"
  "$SRC/configure" "${CONFIGURE[@]}" >configure.log 2>&1 \
      || { tail -20 configure.log >&2; exit 1; }
  make -j"$JOBS" >make.log 2>&1 || { tail -40 make.log >&2; exit 1; }
  make install >>make.log 2>&1 )

# What the app's licence file says of it (see scripts/gather-libraries.py): the licence's own
# text, and where the source is and how it was configured, which the LGPL asks to be given.
cp "$SRC/LICENSE.md" "$SRC/COPYING.LGPLv2.1" "$PREFIX/"
cat >"$PREFIX/LICENSE-INFO" <<EOF
name: FFmpeg
version: $VERSION
license: LGPL-2.1-or-later
source: $ADDRESS (sha256 $SUM)
note: This software is based in part on the work of the Independent JPEG Group (libavcodec's jrevdct.c, jfdctfst.c and jfdctint, as FFmpeg's LICENSE.md asks).
configuration: $(sed -n 's/^#define FFMPEG_CONFIGURATION "\(.*\)"$/\1/p' "$BUILD/config.h" | sed "s|$PREFIX|<prefix>|g")
EOF

# None of the GPL may have come in: FFmpeg says itself what licence it came out under.
LICENSE="$(sed -n 's/^#define FFMPEG_LICENSE "\(.*\)"$/\1/p' "$BUILD/config.h")"
if [ "$LICENSE" != "LGPL version 2.1 or later" ] || grep -q 'enable-gpl\|enable-nonfree\|enable-version3' "$BUILD/config.h"; then
    echo "FFmpeg came out as \"$LICENSE\", not the LGPL 2.1" >&2
    exit 1
fi
echo "FFmpeg $VERSION ready in $PREFIX ($LICENSE)"

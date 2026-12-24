#!/bin/bash
# Builds what the engine links against on Android: FFmpeg and libass (with FreeType, FriBidi and
# HarfBuzz under it), as static libraries for each kind of processor a TV has.
#
#   scripts/android/build-libraries.sh [arm64-v8a] [armeabi-v7a]
#   scripts/android/build-libraries.sh --sources <file.tar>
#
# Everything is kept under $BSV_ANDROID_HOME (default: target/android): the archives as
# downloaded (src/), the build trees (build/<abi>/) and what the engine is pointed at
# (prefix/<abi>/). The archives come from each project's own releases and are checked against
# the sums written here. FFmpeg is built without its GPL parts and without encoders.
#
# FFmpeg and FriBidi are under the LGPL, which asks that their source go with every copy of
# the application given out: --sources packs the archives, the scripts that build them and
# the application's own source as of the commit it is run at into one file, to be published
# beside each release. It builds nothing and needs no NDK, and refuses when a source the
# libraries were built from is no longer what its archive holds.
#
# Needs the Android NDK: $ANDROID_NDK_HOME, or the newest under ~/Library/Android/sdk/ndk.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
HOME_DIR="${BSV_ANDROID_HOME:-$ROOT/target/android}"
API=28 # Android 9: the oldest system the player is built for
JOBS="$(sysctl -n hw.ncpu 2>/dev/null || nproc)"

SOURCES_TO=
if [ "${1:-}" = "--sources" ]; then
    [ -n "${2:-}" ] || { echo "--sources needs the file to write" >&2; exit 1; }
    SOURCES_TO="$2"
fi

NDK="${ANDROID_NDK_HOME:-}"
if [ -z "$SOURCES_TO" ] && [ -z "$NDK" ]; then
    NDK="$(ls -d "$HOME"/Library/Android/sdk/ndk/* 2>/dev/null | sort -V | tail -1)"
fi
[ -n "$SOURCES_TO" ] || [ -d "$NDK" ] || { echo "no Android NDK found: set ANDROID_NDK_HOME" >&2; exit 1; }
HOST_TAG="$([ -n "$SOURCES_TO" ] || ls "$NDK/toolchains/llvm/prebuilt" | head -1)"
TOOLCHAIN="$NDK/toolchains/llvm/prebuilt/$HOST_TAG"
SYSROOT="$TOOLCHAIN/sysroot"

# name, version, address, sha256
SOURCES="
ffmpeg   9.1    https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz 1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433
libass   0.17.5 https://github.com/libass/libass/releases/download/0.17.5/libass-0.17.5.tar.xz 2dca25c0e0c837ddf00b52011b3f82cac1e4ddd3ad018227806b0c2288864acc
freetype 2.15.0 https://downloads.sourceforge.net/project/freetype/freetype2/2.15.0/freetype-2.15.0.tar.xz 93cd47eb719c325107f2d3cf087d06299e944c3b48a40b55537302304dea1dd5
fribidi  1.0.18 https://github.com/fribidi/fribidi/releases/download/v1.0.18/fribidi-1.0.18.tar.xz 1de5e8073d035388b71d0b2d452b1da1f8caeea8a7702997b401fe1b6250727f
harfbuzz 15.2.0 https://github.com/harfbuzz/harfbuzz/releases/download/15.2.0/harfbuzz-15.2.0.tar.xz e2ec49090744383cdbe7df808c1cedaafba06a97be8dc4211fe546ba585f12cb
"

# Download (once), check and unpack one source; prints the folder it is in.
source_of() {
    local name="$1" version address sum archive dir
    read -r _ version address sum <<<"$(echo "$SOURCES" | awk -v n="$name" '$1 == n')"
    dir="$HOME_DIR/src/$name"
    archive="$dir/$(basename "$address")"
    mkdir -p "$dir"
    if [ ! -f "$archive" ]; then
        echo "fetching $name $version" >&2
        curl -fsSL --retry 3 -o "$archive.part" "$address"
        mv "$archive.part" "$archive"
    fi
    echo "$sum  $archive" | shasum -a 256 -c - >/dev/null \
        || { echo "$archive does not match its checksum" >&2; exit 1; }
    if [ ! -d "$dir/$name-$version" ]; then
        tar -xf "$archive" -C "$dir"
    fi
    echo "$dir/$name-$version"
}

build_abi() {
    local abi="$1" triple cc_triple ffmpeg_arch ffmpeg_cpu
    case "$abi" in
        arm64-v8a)   triple=aarch64-linux-android;    cc_triple=aarch64-linux-android;    ffmpeg_arch=aarch64; ffmpeg_cpu=armv8-a ;;
        armeabi-v7a) triple=arm-linux-androideabi;    cc_triple=armv7a-linux-androideabi; ffmpeg_arch=arm;     ffmpeg_cpu=armv7-a ;;
        x86_64)      triple=x86_64-linux-android;     cc_triple=x86_64-linux-android;     ffmpeg_arch=x86_64;  ffmpeg_cpu=x86-64 ;;
        *) echo "unknown ABI $abi" >&2; exit 1 ;;
    esac

    local prefix="$HOME_DIR/prefix/$abi" build="$HOME_DIR/build/$abi"
    mkdir -p "$prefix/lib/pkgconfig" "$prefix/include" "$build"

    export CC="$TOOLCHAIN/bin/${cc_triple}${API}-clang"
    export CXX="$TOOLCHAIN/bin/${cc_triple}${API}-clang++"
    export AR="$TOOLCHAIN/bin/llvm-ar"
    export NM="$TOOLCHAIN/bin/llvm-nm"
    export RANLIB="$TOOLCHAIN/bin/llvm-ranlib"
    export STRIP="$TOOLCHAIN/bin/llvm-strip"
    export CFLAGS="-O2 -fPIC -ffunction-sections -fdata-sections"
    export CXXFLAGS="$CFLAGS"
    export LDFLAGS=""
    # Only what this script built is to be found, never the Mac's own libraries.
    export PKG_CONFIG_LIBDIR="$prefix/lib/pkgconfig"
    export PKG_CONFIG_PATH=""

    # ---- FriBidi: the order of right-to-left text ----
    if [ ! -f "$prefix/lib/libfribidi.a" ]; then
        local src; src="$(source_of fribidi)"
        rm -rf "$build/fribidi"; mkdir -p "$build/fribidi"
        ( cd "$build/fribidi"
          "$src/configure" --host="$triple" --prefix="$prefix" --enable-static --disable-shared \
              --disable-debug --disable-deprecated >configure.log 2>&1
          make -j"$JOBS" -C lib >make.log 2>&1
          make -C lib install >>make.log 2>&1
          make install-pkgconfigDATA >>make.log 2>&1 )
        echo "[$abi] fribidi built"
    fi

    # ---- FreeType: glyphs from font files ----
    if [ ! -f "$prefix/lib/libfreetype.a" ]; then
        local src; src="$(source_of freetype)"
        rm -rf "$build/freetype"; mkdir -p "$build/freetype"
        ( cd "$build/freetype"
          CC_BUILD=cc "$src/configure" --host="$triple" --prefix="$prefix" --enable-static --disable-shared \
              --with-zlib=yes --with-png=no --with-bzip2=no --with-brotli=no --with-harfbuzz=no \
              >configure.log 2>&1
          make -j"$JOBS" >make.log 2>&1
          make install >>make.log 2>&1 )
        echo "[$abi] freetype built"
    fi

    # ---- HarfBuzz: shaping. Its whole library is one source file, so no build system is needed ----
    if [ ! -f "$prefix/lib/libharfbuzz.a" ]; then
        local src version; src="$(source_of harfbuzz)"
        version="$(basename "$src" | sed 's/harfbuzz-//')"
        rm -rf "$build/harfbuzz"; mkdir -p "$build/harfbuzz" "$prefix/include/harfbuzz"
        ( cd "$build/harfbuzz"
          # No exceptions, no run-time type information, no guarded statics: nothing of the
          # C++ runtime is then needed by the C programs that link this.
          "$CXX" $CXXFLAGS -std=c++17 -fno-exceptions -fno-rtti -fno-threadsafe-statics \
              -DHAVE_PTHREAD=1 -DHB_NO_PRAGMA_GCC_DIAGNOSTIC_ERROR -DNDEBUG \
              -I"$src/src" -c "$src/src/harfbuzz.cc" -o harfbuzz.o >make.log 2>&1
          "$AR" rcs "$prefix/lib/libharfbuzz.a" harfbuzz.o )
        cp "$src"/src/hb.h "$src"/src/hb-*.h "$prefix/include/harfbuzz/"
        rm -f "$prefix"/include/harfbuzz/hb-*-private.h "$prefix"/include/harfbuzz/hb-*.hh
        cat >"$prefix/lib/pkgconfig/harfbuzz.pc" <<EOF
prefix=$prefix
libdir=\${prefix}/lib
includedir=\${prefix}/include

Name: harfbuzz
Description: HarfBuzz text shaping library
Version: $version
Libs: -L\${libdir} -lharfbuzz
Libs.private: -lm
Cflags: -I\${includedir}/harfbuzz
EOF
        echo "[$abi] harfbuzz built"
    fi

    # ---- libass: subtitles. Android has no fontconfig; fonts are handed to it by the player ----
    if [ ! -f "$prefix/lib/libass.a" ]; then
        local src; src="$(source_of libass)"
        rm -rf "$build/libass"; mkdir -p "$build/libass"
        ( cd "$build/libass"
          "$src/configure" --host="$triple" --prefix="$prefix" --enable-static --disable-shared \
              --disable-fontconfig --disable-require-system-font-provider --disable-libunibreak \
              >configure.log 2>&1
          make -j"$JOBS" >make.log 2>&1
          make install >>make.log 2>&1 )
        echo "[$abi] libass built"
    fi

    # ---- FFmpeg: reading files, decoding sound and subtitles, and video where the device's
    # own decoder is not used. LGPL parts only. ----
    if [ ! -f "$prefix/lib/libavcodec.a" ]; then
        local src; src="$(source_of ffmpeg)"
        rm -rf "$build/ffmpeg"; mkdir -p "$build/ffmpeg"
        ( cd "$build/ffmpeg"
          "$src/configure" \
              --prefix="$prefix" \
              --target-os=android --arch="$ffmpeg_arch" --cpu="$ffmpeg_cpu" \
              --enable-cross-compile --sysroot="$SYSROOT" \
              --cc="$CC" --cxx="$CXX" --ar="$AR" --nm="$NM" --ranlib="$RANLIB" --strip="$STRIP" \
              --pkg-config=pkg-config \
              --enable-static --disable-shared --enable-pic \
              --disable-programs --disable-doc --disable-debug \
              --disable-avdevice \
              --disable-encoders --enable-encoder=png \
              --disable-muxers --enable-muxer=spdif \
              --disable-vulkan --disable-iconv \
              --enable-jni --enable-mediacodec --enable-zlib \
              >configure.log 2>&1
          make -j"$JOBS" >make.log 2>&1
          make install >>make.log 2>&1 )
        echo "[$abi] ffmpeg built"
    fi
    echo "[$abi] ready in $prefix"
}

# The archives and the scripts that build them and the application, in one file: the
# corresponding source the LGPL asks to be given with each copy of the application.
pack_sources() {
    local out="$1" name address stage built changed commit of_application
    mkdir -p "$HOME_DIR"
    stage="$(mktemp -d "$HOME_DIR/sources.XXXXXX")"
    mkdir -p "$stage/archives" "$stage/scripts" "$stage/fresh"
    for name in $(echo "$SOURCES" | awk 'NF {print $1}'); do
        built="$(source_of "$name")"
        address="$(echo "$SOURCES" | awk -v n="$name" '$1 == n {print $3}')"
        cp "$HOME_DIR/src/$name/$(basename "$address")" "$stage/archives/"
        # The folder the libraries were built from still holds what the archive does: a file
        # changed there by hand would be in the application and not in what is given out.
        # What a build left beside the archive's own files is no matter.
        tar -xf "$stage/archives/$(basename "$address")" -C "$stage/fresh"
        changed="$(diff -rq "$stage/fresh/$(basename "$built")" "$built" \
            | awk -v extra="Only in $built" 'index($0, extra) != 1' || true)"
        if [ -n "$changed" ]; then
            echo "$built is not what its archive holds:" >&2
            echo "$changed" | sed -n '1,10p' >&2
            echo "remove that folder and build the libraries again" >&2
            rm -rf "$stage"
            exit 1
        fi
        rm -rf "$stage/fresh/$(basename "$built")"
    done
    rmdir "$stage/fresh"
    # The application's own source, as of the commit this is run at: with it and the
    # archives, the application can be built again with a library changed.
    of_application="The application's own source is at
https://github.com/crash2bash/bitspring-video."
    if commit="$(git -C "$ROOT" rev-parse HEAD 2>/dev/null)"; then
        mkdir -p "$stage/application"
        git -C "$ROOT" archive --format=tar --prefix="bitspring-video-$commit/" \
            -o "$stage/application/bitspring-video-$commit.tar" HEAD
        of_application="The application's own source as of commit $commit is in application/,
and at https://github.com/crash2bash/bitspring-video."
        [ -z "$(git -C "$ROOT" status --porcelain)" ] \
            || of_application="$of_application
The tree this was packed from had changes that are not in that commit."
    fi
    cp "$ROOT/scripts/android/build-libraries.sh" "$ROOT/scripts/android/build-core.sh" \
        "$ROOT/scripts/android/build-app.sh" "$ROOT/scripts/android/licenses.py" "$stage/scripts/"
    cat >"$stage/README.txt" <<EOF
The source of the libraries in BitSpring Video for Android TV, as built for it: each
project's archive as published (archives/), and the scripts that build them and the
application with them (scripts/). scripts/build-libraries.sh names every archive with its
address and sha256 and every option each was built with; put an archive in src/<name>/ under
the folder it builds in to build without downloading. $of_application
EOF
    tar -cf "$out" -C "$stage" .
    rm -rf "$stage"
    echo "sources: $out ($(du -h "$out" | cut -f1))"
}

if [ -n "$SOURCES_TO" ]; then
    pack_sources "$SOURCES_TO"
    exit 0
fi

if [ $# -eq 0 ]; then
    set -- arm64-v8a armeabi-v7a
fi
for abi in "$@"; do
    build_abi "$abi"
done

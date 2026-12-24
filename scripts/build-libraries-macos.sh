#!/bin/bash
# Builds every library the Mac app is given out with, from the projects' own source archives,
# for Apple silicon and the oldest macOS the app runs on: FFmpeg (LGPL parts, decoders only),
# dav1d, libplacebo with glslang, Little CMS and the Vulkan loader, libass with FreeType,
# FriBidi and HarfBuzz, and ncnn. MoltenVK alone is still Homebrew's: its bottles are built
# for macOS 12, and it is not linked, only opened by the Vulkan loader.
#
#   scripts/build-libraries-macos.sh            # what is not built yet
#   scripts/build-libraries-macos.sh --clean    # all of it again
#   scripts/build-libraries-macos.sh --sources <file.tar>
#                                               # the archives and these scripts, in one file
#
# Everything is kept under $BSV_MAC_LIBS_HOME (default: target/macos-libs): the archives as
# downloaded (src/), the build trees (build/), the build tools from PyPI (tools/) and the
# libraries the engine is pointed at (prefix/). Build and bundle with them:
#
#   BSV_MAC_LIBS="$PWD/target/macos-libs/prefix" cargo build --release
#   scripts/bundle-macos.sh        # takes target/macos-libs/prefix by itself when it is there
#
# Homebrew's bottles on a Mac with a newer system are built for that system, and its FFmpeg
# is GPL; these are built for MACOS_MIN below, from archives checked against the sums written
# here, so the source of what is given out is exactly these archives and this script (the
# LGPL asks for it with every copy: --sources packs it). Each project's licence texts and
# what it is go into prefix/share/licenses/<project>/, where scripts/gather-libraries.py
# reads them for the app's licence file.
#
# What is left out of FFmpeg, and why (see also crates/engine/c/bsv.c):
# - --enable-gpl and --enable-version3: x264, x265 (GPL) and the rest are encoders, which a
#   player has no use for. Without them FFmpeg is under the LGPL 2.1 or later.
# - TLS: the engine opens files and plain http on this machine's loopback ("file,http,tcp"),
#   never https. OpenSSL, being Apache-2.0, would have needed --enable-version3.
# - libvpx, libopus, SVT-AV1, lame, vmaf: FFmpeg's own decoders read VP8, VP9, Opus and MP3,
#   and dav1d reads AV1 where the Mac's video decoder does not.
# - Everything FFmpeg (or any other project) would otherwise find by itself: what is used is
#   named, so a build does not change with what happens to be installed.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
HOME_DIR="${BSV_MAC_LIBS_HOME:-$ROOT/target/macos-libs}"
mkdir -p "$HOME_DIR"
HOME_DIR="$(cd "$HOME_DIR" && pwd -P)" # the builds run in folders of their own
JOBS="$(sysctl -n hw.ncpu)"
# The oldest macOS the app runs on; LSMinimumSystemVersion in bundle-macos.sh and
# MACOSX_DEPLOYMENT_TARGET in .cargo/config.toml say the same.
MACOS_MIN=26.0

# name, version, address, sha256, licence (SPDX), licence files in the source
SOURCES="
vulkan-headers 1.4.363.0 https://github.com/KhronosGroup/Vulkan-Headers/archive/refs/tags/vulkan-sdk-1.4.363.0.tar.gz 4a078be12bef21cfebc09d878b77a63cff9d68f899254a0b00d0e37ef73e7f7e Apache-2.0 LICENSE.md
vulkan-loader  1.4.363.0 https://github.com/KhronosGroup/Vulkan-Loader/archive/refs/tags/vulkan-sdk-1.4.363.0.tar.gz 941eff558fc74f248745fb7df367640cf89a8457f216dae498a74ae14b6ba6f7 Apache-2.0 LICENSE.txt
glslang        16.6.0    https://github.com/KhronosGroup/glslang/archive/refs/tags/16.6.0.tar.gz 9c09b901149c729df745057dafa815278aaa101b84d2b6e14f16a42de52f97f2 BSD-3-Clause,MIT,Apache-2.0,GPL-3.0-or-later-WITH-Bison-exception-2.2 LICENSE.txt
lcms2          2.19.1    https://downloads.sourceforge.net/project/lcms/lcms/2.19.1/lcms2-2.19.1.tar.gz bfc54f7bab59fbc921012014a8032e4cba4abd46db47d46b76416a8c0b2815c8 MIT LICENSE
libplacebo     7.387.0   https://code.videolan.org/videolan/libplacebo/-/archive/v7.387.0/libplacebo-v7.387.0.tar.bz2 14ceeeb14d1c08fcdb1a782a06129da11f842c6fddbf3a43c1c4061406ad03d2 LGPL-2.1-or-later LICENSE
dav1d          1.5.4     https://code.videolan.org/videolan/dav1d/-/archive/1.5.4/dav1d-1.5.4.tar.bz2 2abfb0c89212e6e4733a54e0ae509ec00a5b845a6360946f918806e14aedb011 BSD-2-Clause COPYING
ffmpeg         9.1       https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz 1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433 LGPL-2.1-or-later LICENSE.md,COPYING.LGPLv2.1
freetype       2.15.0    https://downloads.sourceforge.net/project/freetype/freetype2/2.15.0/freetype-2.15.0.tar.xz 93cd47eb719c325107f2d3cf087d06299e944c3b48a40b55537302304dea1dd5 FTL LICENSE.TXT,docs/FTL.TXT,src/bdf/README,src/pcf/README
fribidi        1.0.18    https://github.com/fribidi/fribidi/releases/download/v1.0.18/fribidi-1.0.18.tar.xz 1de5e8073d035388b71d0b2d452b1da1f8caeea8a7702997b401fe1b6250727f LGPL-2.1-or-later COPYING
harfbuzz       15.2.0    https://github.com/harfbuzz/harfbuzz/releases/download/15.2.0/harfbuzz-15.2.0.tar.xz e2ec49090744383cdbe7df808c1cedaafba06a97be8dc4211fe546ba585f12cb MIT COPYING
libass         0.17.5    https://github.com/libass/libass/releases/download/0.17.5/libass-0.17.5.tar.xz 2dca25c0e0c837ddf00b52011b3f82cac1e4ddd3ad018227806b0c2288864acc ISC COPYING
ncnn           20261020  https://github.com/Tencent/ncnn/archive/refs/tags/20261020.tar.gz 968d8d8e65ccadc803322f8238736176e0f9c929fcf484895f58a63e6b227127 BSD-3-Clause LICENSE.txt
"
# Build tools, from PyPI, into tools/venv. Jinja2 and MarkupSafe are for libplacebo's code
# generator; none of them goes into the app.
TOOLS="meson==1.12.1 ninja==1.13.2 cmake==4.5.1 Jinja2==3.1.6 MarkupSafe==3.0.4"

SRC_DIR="$HOME_DIR/src"
BUILD_DIR="$HOME_DIR/build"
PREFIX="$HOME_DIR/prefix"
LICENSES="$PREFIX/share/licenses"

field() { echo "$SOURCES" | awk -v n="$1" -v i="$2" '$1 == n { print $i }'; }
archive_of() { local url; url="$(field "$1" 3)"; echo "$SRC_DIR/$1/$1-$(field "$1" 2).tar.${url##*.tar.}"; }

# Download (once) and check one archive.
fetch() {
    local name="$1" archive sum
    archive="$(archive_of "$name")"
    sum="$(field "$name" 4)"
    mkdir -p "$(dirname "$archive")"
    # Kept only once whole and right: a download cut short is not taken for the archive.
    # (In "$(...)" bash stops at no failure by itself, hence each one is looked at.)
    if [ ! -f "$archive" ]; then
        echo "fetching $name $(field "$name" 2)" >&2
        rm -f "$archive.part"
        curl -fsSL --retry 3 -o "$archive.part" "$(field "$name" 3)" \
            || { rm -f "$archive.part"; echo "could not download $name" >&2; exit 1; }
        echo "$sum  $archive.part" | shasum -a 256 -c - >/dev/null \
            || { rm -f "$archive.part"; echo "the download of $name does not match its checksum" >&2; exit 1; }
        mv "$archive.part" "$archive" || exit 1
    fi
    echo "$sum  $archive" | shasum -a 256 -c - >/dev/null \
        || { echo "$archive does not match its checksum" >&2; exit 1; }
}

# Unpack one archive afresh into build/<name>/src, so that what is built is what the checksum
# vouches for; prints that folder.
unpack() {
    local name="$1" dir="$BUILD_DIR/$1"
    fetch "$name"
    rm -rf "$dir" && mkdir -p "$dir/src" \
        && tar -xf "$(archive_of "$name")" -C "$dir/src" --strip-components=1 \
        || { echo "could not unpack $name" >&2; exit 1; }
    echo "$dir/src"
}

# What the app's licence file says of a project: its licence texts and LICENSE-INFO.
#   licence <name> <source folder> <libraries it is in> [note]
licence() {
    local name="$1" src="$2" libraries="$3" note="${4:-}" out="$LICENSES/$1" file
    rm -rf "$out"
    mkdir -p "$out"
    for file in $(field "$name" 6 | tr ',' ' '); do
        cp "$src/$file" "$out/${file//\//-}"
    done
    {
        echo "name: $name"
        echo "version: $(field "$name" 2)"
        echo "license: $(field "$name" 5 | sed 's/,/ AND /g; s/-WITH-/ WITH /g')"
        echo "source: $(field "$name" 3) (sha256 $(field "$name" 4))"
        echo "libraries: $libraries"
        [ -z "$note" ] || echo "note: $note"
    } >"$out/LICENSE-INFO"
}

# A project built is not built again; but what this script builds is what it says, so when it
# changes (a version, a sum, an option) everything is built again from nothing: the libraries
# given out are then always the ones the published script and archives make.
STAMP="$(shasum -a 256 "${BASH_SOURCE[0]}" | cut -d' ' -f1)"
# Code compiled in from elsewhere, under a licence of its own that asks for its notice to go
# with every copy: the comment that holds the notice, beside the project's licence texts.
#   notice <name> <source folder> <file in it> <words in the notice>
notice() {
    local out="$LICENSES/$1/NOTICE-$(basename "$3").txt"
    awk -v words="$4" '
        /\/\*/ { start = 1; text = ""; found = 0 }
        start { text = text $0 "\n" }
        start && index($0, words) { found = 1 }
        start && /\*\// { if (found) { printf "%s", text; exit } start = 0 }
    ' "$2/$3" >"$out"
    [ -s "$out" ] || { echo "$1: no notice with \"$4\" in $3" >&2; exit 1; }
}

built() { [ -f "$BUILD_DIR/$1/.built" ]; }
done_with() { touch "$BUILD_DIR/$1/.built"; echo "$1 $(field "$1" 2) built" >&2; }
log() { echo "$BUILD_DIR/$1/$2.log"; }
run() { # run <name> <step> <command...>: the output goes to its log, and its end is shown on failure
    local name="$1" step="$2"
    shift 2
    "$@" >"$(log "$name" "$step")" 2>&1 \
        || { tail -30 "$(log "$name" "$step")" >&2; echo "$name: $step failed" >&2; exit 1; }
}

CMAKE_ARGS=(
    -G Ninja -DCMAKE_BUILD_TYPE=Release
    -DCMAKE_INSTALL_PREFIX="$PREFIX" -DCMAKE_PREFIX_PATH="$PREFIX"
    -DCMAKE_OSX_ARCHITECTURES=arm64 -DCMAKE_OSX_DEPLOYMENT_TARGET="$MACOS_MIN"
    # Libraries are named by where they lie, as Homebrew's are, so a program built against
    # them runs where it is built; bundle-macos.sh makes the names the bundle's own.
    -DCMAKE_INSTALL_NAME_DIR="$PREFIX/lib"
    # Nothing of Homebrew's is to be found by CMake (check below makes sure).
    -DCMAKE_IGNORE_PREFIX_PATH="/opt/homebrew;/usr/local"
)
MESON_ARGS=(--prefix="$PREFIX" --libdir=lib --buildtype=release --default-library=shared
    -Db_ndebug=true --wrap-mode=nodownload)
CONFIGURE_ARGS=(--prefix="$PREFIX" --enable-shared --disable-static)

build_vulkan_headers() {
    local src; src="$(unpack vulkan-headers)"
    run vulkan-headers configure cmake -S "$src" -B "$BUILD_DIR/vulkan-headers/out" "${CMAKE_ARGS[@]}"
    run vulkan-headers install cmake --build "$BUILD_DIR/vulkan-headers/out" --target install
    done_with vulkan-headers
}

build_vulkan_loader() {
    local src; src="$(unpack vulkan-loader)"
    run vulkan-loader configure cmake -S "$src" -B "$BUILD_DIR/vulkan-loader/out" "${CMAKE_ARGS[@]}" \
        -DVULKAN_HEADERS_INSTALL_DIR="$PREFIX" -DBUILD_TESTS=OFF -DUPDATE_DEPS=OFF
    run vulkan-loader install cmake --build "$BUILD_DIR/vulkan-loader/out" --target install
    licence vulkan-loader "$src" libvulkan
    notice vulkan-loader "$src" loader/cJSON.c "Dave Gamble"
    done_with vulkan-loader
}

# glslang compiles libplacebo's and ncnn's shaders. Shared, since libplacebo's build looks for
# its static libraries only where the system keeps libraries.
build_glslang() {
    local src; src="$(unpack glslang)"
    run glslang configure cmake -S "$src" -B "$BUILD_DIR/glslang/out" "${CMAKE_ARGS[@]}" \
        -DBUILD_SHARED_LIBS=ON \
        -DENABLE_OPT=OFF -DGLSLANG_TESTS=OFF -DENABLE_GLSLANG_BINARIES=OFF \
        -DGLSLANG_ENABLE_INSTALL=ON -DENABLE_HLSL=OFF
    run glslang install cmake --build "$BUILD_DIR/glslang/out" --target install
    licence glslang "$src" "libglslang libSPIRV libglslang-default-resource-limits" \
        "The GPL-3.0-or-later part is Bison's parser skeleton, which may be used under the Bison exception given in the text below."
    done_with glslang
}

build_lcms2() {
    local src; src="$(unpack lcms2)"
    # Its plugins (fast_float, threaded) are GPL-3 and are not built: they are only when asked for.
    ( mkdir -p "$BUILD_DIR/lcms2/out" && cd "$BUILD_DIR/lcms2/out" && run lcms2 configure "$src/configure" "${CONFIGURE_ARGS[@]}" \
          --without-jpeg --without-tiff --without-zlib \
      && run lcms2 make make -j"$JOBS" && run lcms2 install make install )
    licence lcms2 "$src" liblcms2
    notice lcms2 "$src" src/cmssm.c "softSurfer"
    done_with lcms2
}

build_libplacebo() {
    local src; src="$(unpack libplacebo)"
    # Its build looks for glslang's SPIRV library in the folder named by vulkan-sdk, but for
    # glslang's own two in the compiler's folders alone, which on the Mac are the system's:
    # the one change made to its source here names the same folder for those.
    local glsl="$src/src/glsl/meson.build" find
    for find in "cxx.find_library('glslang-default-resource-limits', required: false" \
                "cxx.find_library('glslang', required: required, static: static"; do
        [ "$(grep -cF "$find)" "$glsl")" = 1 ] || { echo "libplacebo: $glsl has changed; look at the patch" >&2; exit 1; }
        sed -i '' "s|$find)|$find, dirs: [get_option('vulkan-sdk') / 'lib'])|" "$glsl"
    done
    CFLAGS="$CFLAGS -I$PREFIX/include" CXXFLAGS="$CXXFLAGS -I$PREFIX/include" \
    run libplacebo configure meson setup "$BUILD_DIR/libplacebo/out" "$src" "${MESON_ARGS[@]}" \
        -Dvulkan-sdk="$PREFIX" -Dvulkan=enabled -Dvulkan-registry="$PREFIX/share/vulkan/registry/vk.xml" \
        -Dglslang=enabled -Dshaderc=disabled -Dlcms=enabled \
        -Dopengl=disabled -Dd3d11=disabled -Dlibdovi=disabled -Dxxhash=disabled \
        -Ddemos=false -Dtests=false -Dbench=false -Dfuzz=false
    # Without a GLSL compiler it builds all the same, and no video is shown: "enabled" does
    # not stop it, so what it found is looked at here.
    grep -q '^#define PL_HAVE_GLSLANG 1' "$BUILD_DIR/libplacebo/out/src/include/libplacebo/config.h" \
        || { echo "libplacebo was configured without glslang" >&2; exit 1; }
    run libplacebo install meson install -C "$BUILD_DIR/libplacebo/out"
    licence libplacebo "$src" libplacebo \
        "Built with two lines of src/glsl/meson.build changed, so that glslang is found where it was installed (scripts/build-libraries-macos.sh, build_libplacebo)."
    notice libplacebo "$src" src/filters.c "Rougier"
    notice libplacebo "$src" src/convert.cc "Alexis Naveros"
    done_with libplacebo
}

build_dav1d() {
    local src; src="$(unpack dav1d)"
    run dav1d configure meson setup "$BUILD_DIR/dav1d/out" "$src" "${MESON_ARGS[@]}" \
        -Denable_tools=false -Denable_tests=false -Denable_examples=false
    run dav1d install meson install -C "$BUILD_DIR/dav1d/out"
    licence dav1d "$src" libdav1d
    done_with dav1d
}

build_ffmpeg() {
    local src; src="$(unpack ffmpeg)"
    local configure=(
        --prefix="$PREFIX" --arch=aarch64 --target-os=darwin --cc=clang
        --extra-cflags="-arch arm64 -mmacosx-version-min=$MACOS_MIN"
        --extra-ldflags="-arch arm64 -mmacosx-version-min=$MACOS_MIN"
        --enable-shared --disable-static
        --disable-programs --disable-doc --disable-debug
        --disable-avdevice
        --disable-autodetect
        --enable-pthreads --enable-zlib --enable-bzlib
        # Subtitles in other character sets. With nothing autodetected configure looks for
        # iconv in libc alone, and on the Mac it is a library of the system's of its own.
        --enable-iconv --extra-libs=-liconv
        --enable-videotoolbox
        --enable-libdav1d
        --disable-encoders --enable-encoder=png
        --disable-muxers
        --disable-protocols --enable-protocol=file,http,tcp
    )
    ( mkdir -p "$BUILD_DIR/ffmpeg/out" && cd "$BUILD_DIR/ffmpeg/out" && run ffmpeg configure "$src/configure" "${configure[@]}" \
      && run ffmpeg make make -j"$JOBS" && run ffmpeg install make install )
    # None of the GPL may have come in: FFmpeg says itself what licence it came out under.
    local licence_name
    licence_name="$(sed -n 's/^#define FFMPEG_LICENSE "\(.*\)"$/\1/p' "$BUILD_DIR/ffmpeg/out/config.h")"
    if [ "$licence_name" != "LGPL version 2.1 or later" ] \
        || grep -q 'enable-gpl\|enable-nonfree\|enable-version3' "$BUILD_DIR/ffmpeg/out/config.h"; then
        echo "FFmpeg came out as \"$licence_name\", not the LGPL 2.1" >&2
        exit 1
    fi
    licence ffmpeg "$src" "libavcodec libavfilter libavformat libavutil libswresample libswscale" \
        "This software is based in part on the work of the Independent JPEG Group (libavcodec's jrevdct.c, jfdctfst.c and jfdctint, as FFmpeg's LICENSE.md asks)."
    echo "configuration: $(sed -n 's/^#define FFMPEG_CONFIGURATION "\(.*\)"$/\1/p' "$BUILD_DIR/ffmpeg/out/config.h" \
        | sed "s|$PREFIX|<prefix>|g")" >>"$LICENSES/ffmpeg/LICENSE-INFO"
    done_with ffmpeg
}

build_freetype() {
    local src; src="$(unpack freetype)"
    # Without HarfBuzz (which is built on it), PNG glyphs, bzip2 or Brotli: what subtitles need.
    ( mkdir -p "$BUILD_DIR/freetype/out" && cd "$BUILD_DIR/freetype/out" && run freetype configure "$src/configure" "${CONFIGURE_ARGS[@]}" \
          --with-zlib=yes --with-png=no --with-bzip2=no --with-brotli=no --with-harfbuzz=no \
      && run freetype make make -j"$JOBS" && run freetype install make install )
    licence freetype "$src" libfreetype \
        "Under the FreeType License (FTL), chosen of the two. Portions of this software are copyright © 2026 The FreeType Project (https://freetype.org). All rights reserved."
    done_with freetype
}

build_fribidi() {
    local src; src="$(unpack fribidi)"
    ( mkdir -p "$BUILD_DIR/fribidi/out" && cd "$BUILD_DIR/fribidi/out" && run fribidi configure "$src/configure" "${CONFIGURE_ARGS[@]}" \
          --disable-debug --disable-deprecated \
      && run fribidi make make -j"$JOBS" -C lib && run fribidi install make -C lib install \
      && run fribidi pc make install-pkgconfigDATA )
    licence fribidi "$src" libfribidi
    done_with fribidi
}

build_harfbuzz() {
    local src; src="$(unpack harfbuzz)"
    run harfbuzz configure meson setup "$BUILD_DIR/harfbuzz/out" "$src" "${MESON_ARGS[@]}" \
        -Dglib=disabled -Dgobject=disabled -Dcairo=disabled -Dicu=disabled -Dgraphite2=disabled \
        -Dfreetype=disabled -Dcoretext=disabled -Dchafa=disabled -Dintrospection=disabled \
        -Dtests=disabled -Ddocs=disabled -Dutilities=disabled -Dbenchmark=disabled
    run harfbuzz install meson install -C "$BUILD_DIR/harfbuzz/out"
    licence harfbuzz "$src" libharfbuzz
    notice harfbuzz "$src" src/hb-ucd.cc "Grigori Goronzy"
    done_with harfbuzz
}

build_libass() {
    local src; src="$(unpack libass)"
    # Fonts come from CoreText, as with Homebrew's; fontconfig is not used.
    ( mkdir -p "$BUILD_DIR/libass/out" && cd "$BUILD_DIR/libass/out" && run libass configure "$src/configure" "${CONFIGURE_ARGS[@]}" \
          --disable-fontconfig --enable-coretext --disable-libunibreak \
      && run libass make make -j"$JOBS" && run libass install make install )
    licence libass "$src" libass
    done_with libass
}

build_ncnn() {
    local src; src="$(unpack ncnn)"
    # Vulkan through the loader built here (as libplacebo), not through ncnn's own loader,
    # which looks for libvulkan.dylib where an app bundle does not keep it. Its threads are
    # its own small OpenMP runtime, not libomp.
    run ncnn configure cmake -S "$src" -B "$BUILD_DIR/ncnn/out" "${CMAKE_ARGS[@]}" \
        -DNCNN_VERSION="$(field ncnn 2)" \
        -DNCNN_SHARED_LIB=ON -DNCNN_VULKAN=ON -DNCNN_SIMPLEVK=OFF \
        -DNCNN_SYSTEM_GLSLANG=ON -DGLSLANG_TARGET_DIR="$PREFIX/lib/cmake/glslang" \
        -DVulkan_INCLUDE_DIR="$PREFIX/include" -DVulkan_LIBRARY="$PREFIX/lib/libvulkan.dylib" \
        -DNCNN_OPENMP=ON -DNCNN_SIMPLEOMP=ON \
        -DNCNN_BUILD_TOOLS=OFF -DNCNN_BUILD_EXAMPLES=OFF -DNCNN_BUILD_BENCHMARK=OFF \
        -DNCNN_BUILD_TESTS=OFF -DNCNN_PYTHON=OFF
    run ncnn install cmake --build "$BUILD_DIR/ncnn/out" --target install
    licence ncnn "$src" libncnn
    done_with ncnn
}

# Everything in prefix/lib is for MACOS_MIN at most, for arm64 alone, and refers to nothing
# of Homebrew's.
check() {
    local lib bad=""
    for lib in "$PREFIX"/lib/*.dylib; do
        [ -L "$lib" ] && continue
        local minos archs
        minos="$(vtool -show-build "$lib" | awk '/minos/ {print $2; exit}')"
        archs="$(lipo -archs "$lib")"
        [ "$archs" = arm64 ] || bad+=$'\n'"$(basename "$lib"): built for $archs"
        [ "$(printf '%s\n%s\n' "$minos" "$MACOS_MIN" | sort -V | tail -1)" = "$MACOS_MIN" ] \
            || bad+=$'\n'"$(basename "$lib"): needs macOS $minos"
        if otool -L "$lib" | tail -n +2 | grep -q '/opt/homebrew\|/usr/local'; then
            bad+=$'\n'"$(basename "$lib"): refers to $(otool -L "$lib" | grep -o '/opt/homebrew[^ ]*\|/usr/local[^ ]*' | head -1)"
        fi
    done
    [ -z "$bad" ] || { echo "not fit to be given out:$bad" >&2; exit 1; }
}

# The archives, the scripts that build and bundle them and the app's own source as of the
# commit this is run at, in one file: the corresponding source the LGPL asks to be given
# with each copy of the app, and the GPL the app itself is under asks the same of it.
pack_sources() {
    local out="$1" name stage commit of_app
    for name in $(echo "$SOURCES" | awk 'NF {print $1}'); do fetch "$name"; done
    stage="$(mktemp -d "$HOME_DIR/sources.XXXXXX")"
    mkdir -p "$stage/archives" "$stage/scripts"
    for name in $(echo "$SOURCES" | awk 'NF {print $1}'); do
        cp "$(archive_of "$name")" "$stage/archives/"
    done
    cp "$ROOT/scripts/build-libraries-macos.sh" "$ROOT/scripts/bundle-macos.sh" \
        "$ROOT/scripts/gather-libraries.py" "$stage/scripts/"
    # The app's own source, as of the commit this is run at: the app is under the GPL, and
    # with this and the archives it can be built again as it was given out.
    of_app="The app's own source is at
https://github.com/crash2bash/bitspring-video."
    if commit="$(git -C "$ROOT" rev-parse HEAD 2>/dev/null)"; then
        mkdir -p "$stage/application"
        git -C "$ROOT" archive --format=tar --prefix="bitspring-video-$commit/" \
            -o "$stage/application/bitspring-video-$commit.tar" HEAD
        of_app="The app's own source as of commit $commit is in application/,
and at https://github.com/crash2bash/bitspring-video."
        [ -z "$(git -C "$ROOT" status --porcelain)" ] \
            || of_app="$of_app
The tree this was packed from had changes that are not in that commit."
    fi
    cat >"$stage/README.txt" <<EOF
The source of the libraries in BitSpring Video for the Mac, as built for it: each project's
archive as published (archives/), and the scripts that build them and put them in the app
(scripts/). scripts/build-libraries-macos.sh names every archive with its address and sha256
and every option each was built with; put the archives in src/<name>/ under the folder it
builds in to build without downloading. $of_app
EOF
    tar -cf "$out" -C "$stage" .
    rm -rf "$stage"
    echo "sources: $out ($(du -h "$out" | cut -f1))"
}

if [ "${1:-}" = "--sources" ]; then
    [ -n "${2:-}" ] || { echo "--sources needs the file to write" >&2; exit 1; }
    pack_sources "$2"
    exit 0
fi
[ "$(uname -s)" = Darwin ] || { echo "this builds for the Mac, on a Mac" >&2; exit 1; }
# What is half built is finished (each project's .built in build/ says it is in prefix/); if
# the libraries were built by another version of this script, or are not there at all,
# everything is built anew. .ready is written last, once all of it has been checked:
# bundle-macos.sh takes no libraries without it.
if [ "${1:-}" = "--clean" ] || [ "$(cat "$PREFIX/.built-by" 2>/dev/null)" != "$STAMP" ]; then
    rm -rf "$BUILD_DIR" "$PREFIX"
fi
mkdir -p "$PREFIX"
echo "$STAMP" >"$PREFIX/.built-by"
rm -f "$PREFIX/.ready"

# The build tools, in an environment of their own beside the build.
# Meson needs Python 3.10 or later; the system's own python3 is older.
VENV="$HOME_DIR/tools/venv"
if [ ! -x "$VENV/bin/meson" ] || ! "$VENV/bin/pip" freeze 2>/dev/null | grep -qx 'meson==1.12.1'; then
    PYTHON=""
    for candidate in "${BSV_PYTHON:-}" python3 /opt/homebrew/bin/python3; do
        if [ -n "$candidate" ] && command -v "$candidate" >/dev/null \
            && "$candidate" -c 'import sys; sys.exit(sys.version_info < (3, 10))' 2>/dev/null; then
            PYTHON="$candidate"
            break
        fi
    done
    [ -n "$PYTHON" ] || { echo "the build tools need Python 3.10 or later: brew install python, or name one in BSV_PYTHON" >&2; exit 1; }
    rm -rf "$VENV"
    "$PYTHON" -m venv "$VENV"
    PIP_CACHE_DIR="$HOME_DIR/tools/pip-cache" "$VENV/bin/pip" install -q $TOOLS
fi
export PATH="$VENV/bin:$PATH"
export MACOSX_DEPLOYMENT_TARGET="$MACOS_MIN"
export CFLAGS="-arch arm64 -O2" CXXFLAGS="-arch arm64 -O2" LDFLAGS="-arch arm64"
# Only what this script built is found through pkg-config, nothing of Homebrew's.
export PKG_CONFIG_LIBDIR="$PREFIX/lib/pkgconfig:$PREFIX/share/pkgconfig"
export PKG_CONFIG_PATH=""
mkdir -p "$PREFIX/lib/pkgconfig" "$BUILD_DIR" "$LICENSES"

for name in vulkan-headers vulkan-loader glslang lcms2 libplacebo dav1d ffmpeg \
            freetype fribidi harfbuzz libass ncnn; do
    built "$name" || "build_${name//-/_}"
done
check

# The app names its own MoltenVK to the loader. A player run straight from cargo's target
# folder has none, and this loader does not look where Homebrew keeps its driver
# descriptions: it is told of Homebrew's MoltenVK here, in a folder of its own search that
# nothing is taken from into the app.
MOLTENVK="$(brew --prefix molten-vk 2>/dev/null || true)/lib/libMoltenVK.dylib"
if [ -f "$MOLTENVK" ]; then
    mkdir -p "$PREFIX/etc/vulkan/icd.d"
    cat >"$PREFIX/etc/vulkan/icd.d/MoltenVK_icd.json" <<JSON
{
    "file_format_version": "1.0.0",
    "ICD": {
        "library_path": "$MOLTENVK",
        "api_version": "1.4.0",
        "is_portability_driver": true
    }
}
JSON
else
    echo "MoltenVK is not installed (brew install molten-vk): the player has no Vulkan without it" >&2
fi
echo "$STAMP" >"$PREFIX/.ready"
echo "ready in $PREFIX"

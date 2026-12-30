#!/bin/bash
# Builds every library the Windows player is given out with, from the projects' own source
# archives: FFmpeg (LGPL parts, decoders only) with zlib, bzip2, libiconv and dav1d,
# libplacebo with glslang, SPIRV-Tools, SPIRV-Cross and Little CMS, libass with FreeType, FriBidi and
# HarfBuzz, and ncnn. It is the Windows half of scripts/build-libraries-macos.sh, and names
# the same versions where both build a project.
#
#   scripts/build-libraries-windows.sh            # what is not built yet
#   scripts/build-libraries-windows.sh --clean    # all of it again
#   scripts/build-libraries-windows.sh --sources <file.tar>
#                                                 # the archives, these scripts and the
#                                                 # player's own source, in one file
#
# In an MSYS2 UCRT64 shell, which the compiler and the build tools come from:
#
#   pacman -S --needed make diffutils mingw-w64-ucrt-x86_64-{gcc,cmake,ninja,pkgconf,nasm,meson,python-jinja,vulkan-headers}
#
# (Vulkan itself is not built in: libplacebo reads its headers all the same.)
#
# Everything is kept under $BSV_WINDOWS_LIBS_HOME (default: target/windows-libs): the archives
# as downloaded (src/), the build trees (build/) and the libraries the engine is pointed at
# (prefix/). scripts/release-windows.sh builds the player with them and makes the folder to be
# given out; for a build by hand:
#
#   BSV_WINDOWS_LIBS="$(cygpath -m "$PWD")/target/windows-libs/prefix" cargo build --release
#
# MSYS2's own libraries are for the machine they are on: its FFmpeg is GPL (x264, x265 and
# other encoders) and brings a hundred libraries a player has no use for. The source of what is
# given out is exactly the archives named here, checked against the sums written here, and this
# script (the LGPL asks for it with every copy: --sources packs it). Each project's licence
# texts and what it is go into prefix/share/licenses/<project>/, where
# scripts/licenses-windows.py reads them for the player's licence file.
#
# What is left out of FFmpeg, and why (see also build-libraries-macos.sh and crates/engine/c/bsv.c):
# - --enable-gpl and --enable-version3: x264, x265 and the rest are encoders. Without them
#   FFmpeg is under the LGPL 2.1 or later.
# - TLS: the engine opens files and plain http on this machine's loopback, never https.
# - NVIDIA's, Intel's and AMD's own decoders: the player decodes through Direct3D 11.
#
# Four libraries are the compiler's and not built here: GCC's runtime (libgcc, libstdc++,
# libgomp, under the GPL with the GCC Runtime Library Exception, which lets programs built with
# GCC be given out with it) and winpthreads (MIT). They are copied from MSYS2, and --sources
# packs MSYS2's source packages of them.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
HOME_DIR="${BSV_WINDOWS_LIBS_HOME:-$ROOT/target/windows-libs}"
mkdir -p "$HOME_DIR"
HOME_DIR="$(cd "$HOME_DIR" && pwd -P)"

# name, version, address, sha256, licence (SPDX), licence files in the source
SOURCES="
zlib           1.4       https://github.com/madler/zlib/releases/download/v1.4/zlib-1.4.tar.xz 4f11c512053d7bab8d9e9b89bde3575add3e4c50a383b42ef6cb837035fc5a7c Zlib LICENSE
bzip2          1.0.8     https://sourceware.org/pub/bzip2/bzip2-1.0.8.tar.gz ab5a03176ee106d3f0fa90e381da478ddae405918153cca248e682cd0c4a2269 bzip2-1.0.6 LICENSE
libiconv       1.19.1    https://ftp.gnu.org/pub/gnu/libiconv/libiconv-1.19.1.tar.gz 9a06844846d664d7122161700c10a64480d7c7bcead3091925a785b38c91edab LGPL-2.1-or-later COPYING.LIB
spirv-headers  1.4.370.0 https://github.com/KhronosGroup/SPIRV-Headers/archive/vulkan-sdk-1.4.370.0/spirv-headers-1.4.370.0.tar.gz 81774784df75dbb93a5eb0561e66e90f656bf412f5ddd232cce7360e13fe0263 MIT LICENSE
spirv-tools    1.4.370.0 https://github.com/KhronosGroup/SPIRV-Tools/archive/vulkan-sdk-1.4.370.0/spirv-tools-1.4.370.0.tar.gz 0be17a836252c1337b9a9a77a77d3d9fcc7bf6f6c9b13b8c5106639b96a838a7 Apache-2.0 LICENSE
glslang        16.6.0    https://github.com/KhronosGroup/glslang/archive/refs/tags/16.6.0.tar.gz 9c09b901149c729df745057dafa815278aaa101b84d2b6e14f16a42de52f97f2 BSD-3-Clause,MIT,Apache-2.0,GPL-3.0-or-later-WITH-Bison-exception-2.2 LICENSE.txt
spirv-cross    1.4.370.0 https://github.com/KhronosGroup/SPIRV-Cross/archive/vulkan-sdk-1.4.370.0/spirv-cross-1.4.370.0.tar.gz b18cbcbc564ba21853e2d77956de949157cf70cf50928a7f97a5287e70494093 Apache-2.0 LICENSE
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
# Built one after another, except those on one line, which need nothing of each other.
ORDER="
zlib bzip2 libiconv dav1d lcms2 fribidi spirv-headers
spirv-tools spirv-cross harfbuzz freetype
glslang libass
libplacebo
ffmpeg ncnn
"
# The compiler's libraries: MSYS2's package, the libraries out of it, the SPDX licence, the
# licence files and the name of the package its source is in.
RUNTIME="
libgcc         libgcc_s_seh-1  GPL-3.0-or-later-WITH-GCC-exception-3.1 share/licenses/libgcc/COPYING3,share/licenses/libgcc/COPYING.RUNTIME gcc
libstdc++      libstdc++-6     GPL-3.0-or-later-WITH-GCC-exception-3.1 share/licenses/libgcc/COPYING3,share/licenses/libgcc/COPYING.RUNTIME gcc
libgomp        libgomp-1       GPL-3.0-or-later-WITH-GCC-exception-3.1 share/licenses/libgcc/COPYING3,share/licenses/libgcc/COPYING.RUNTIME gcc
libwinpthread  libwinpthread-1 MIT,BSD-3-Clause share/licenses/libwinpthread/COPYING winpthreads
"

SRC_DIR="$HOME_DIR/src"
BUILD_DIR="$HOME_DIR/build"
PREFIX_DIR="$HOME_DIR/prefix"
LICENSES="$PREFIX_DIR/share/licenses"

field() { echo "$SOURCES" | awk -v n="$1" -v i="$2" '$1 == n { print $i }'; }
names() { echo "$SOURCES" | awk 'NF { print $1 }'; }
archive_of() { local url; url="$(field "$1" 3)"; echo "$SRC_DIR/$1/$1-$(field "$1" 2).tar.${url##*.tar.}"; }
matches() { echo "$1  $2" | sha256sum -c - >/dev/null 2>&1; }

# Download (once) and check one archive. Kept only once whole and right.
fetch() {
    local name="$1" archive sum
    archive="$(archive_of "$name")"
    sum="$(field "$name" 4)"
    mkdir -p "$(dirname "$archive")"
    if [ ! -f "$archive" ]; then
        echo "fetching $name $(field "$name" 2)" >&2
        rm -f "$archive.part"
        curl -fsSL --retry 3 -o "$archive.part" "$(field "$name" 3)" \
            || { rm -f "$archive.part"; echo "could not download $name" >&2; exit 1; }
        matches "$sum" "$archive.part" \
            || { rm -f "$archive.part"; echo "the download of $name does not match its checksum" >&2; exit 1; }
        mv "$archive.part" "$archive" || exit 1
    fi
    matches "$sum" "$archive" || { echo "$archive does not match its checksum" >&2; exit 1; }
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

# What the player's licence file says of a project: its licence texts and LICENSE-INFO.
#   licence <name> <source folder> <libraries it is in, without version numbers> [note]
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

# What this script builds is what it says: when it changes, everything is built again.
STAMP="$(sha256sum "${BASH_SOURCE[0]}" | cut -d' ' -f1)"

built() { [ -f "$BUILD_DIR/$1/.built" ]; }
done_with() { touch "$BUILD_DIR/$1/.built"; echo "$1 $(field "$1" 2) built" >&2; }
log() { echo "$BUILD_DIR/$1/$2.log"; }
run() { # run <name> <step> <command...>: the output goes to its log, and its end is shown on failure
    local name="$1" step="$2"
    shift 2
    "$@" >"$(log "$name" "$step")" 2>&1 \
        || { tail -30 "$(log "$name" "$step")" >&2; echo "$name: $step failed" >&2; exit 1; }
}

cmake_project() { # cmake_project <name> <source folder> [options...]
    local name="$1" src="$2" out="$BUILD_DIR/$1/out"
    shift 2
    run "$name" configure cmake -S "$(cygpath -m "$src")" -B "$(cygpath -m "$out")" -G Ninja \
        -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$PREFIX" -DCMAKE_PREFIX_PATH="$PREFIX" \
        -DCMAKE_INSTALL_LIBDIR=lib "$@"
    run "$name" make cmake --build "$(cygpath -m "$out")" -j "$JOBS"
    run "$name" install cmake --install "$(cygpath -m "$out")" --strip
}
meson_project() { # meson_project <name> <source folder> [options...]
    local name="$1" src="$2" out="$BUILD_DIR/$1/out"
    shift 2
    run "$name" configure meson setup "$(cygpath -m "$out")" "$(cygpath -m "$src")" \
        --prefix="$PREFIX" --libdir=lib --buildtype=release --default-library=shared \
        -Db_ndebug=true --wrap-mode=nodownload "$@"
    run "$name" make meson compile -C "$(cygpath -m "$out")" -j "$JOBS"
    run "$name" install meson install -C "$(cygpath -m "$out")" --no-rebuild --strip
}

build_zlib() {
    local src; src="$(unpack zlib)"
    cmake_project zlib "$src" -DZLIB_BUILD_SHARED=ON -DZLIB_BUILD_STATIC=OFF -DZLIB_BUILD_TESTING=OFF
    licence zlib "$src" "libz zlib"
    done_with zlib
}

build_bzip2() {
    local src; src="$(unpack bzip2)"
    # Its Makefile makes no DLL: the seven files of the library, compiled as it says.
    ( cd "$src" && run bzip2 make gcc -shared -s -O2 -D_FILE_OFFSET_BITS=64 -o libbz2-1.dll \
          -Wl,--out-implib,libbz2.dll.a -Wl,--export-all-symbols \
          blocksort.c huffman.c crctable.c randtable.c compress.c decompress.c bzlib.c \
      && cp libbz2-1.dll "$PREFIX_DIR/bin/" && cp libbz2.dll.a "$PREFIX_DIR/lib/" \
      && cp bzlib.h "$PREFIX_DIR/include/" )
    licence bzip2 "$src" libbz2
    done_with bzip2
}

build_libiconv() {
    local src; src="$(unpack libiconv)"
    # For subtitles in other character sets. Its program (iconv, under the GPL) is not given out.
    ( cd "$src" && run libiconv configure ./configure --prefix="$PREFIX" \
          --build=x86_64-w64-mingw32 --host=x86_64-w64-mingw32 \
          --enable-shared --disable-static --disable-nls --disable-rpath --enable-extra-encodings \
      && run libiconv make make -j"$JOBS" && run libiconv install make install-strip )
    licence libiconv "$src" "libiconv libcharset"
    done_with libiconv
}

build_dav1d() {
    local src; src="$(unpack dav1d)"
    meson_project dav1d "$src" -Denable_asm=true \
        -Denable_tools=false -Denable_tests=false -Denable_examples=false
    licence dav1d "$src" libdav1d
    done_with dav1d
}

build_lcms2() {
    local src; src="$(unpack lcms2)"
    # Its plugins (fast_float, threaded) are GPL-3 and are not built.
    meson_project lcms2 "$src" -Dfastfloat=false -Dthreaded=false \
        -Djpeg=disabled -Dtiff=disabled -Dtests=disabled -Dutils=false
    licence lcms2 "$src" liblcms2
    notice lcms2 "$src" src/cmssm.c "softSurfer"
    done_with lcms2
}

build_spirv_headers() {
    local src; src="$(unpack spirv-headers)"
    cmake_project spirv-headers "$src" -DSPIRV_HEADERS_ENABLE_TESTS=OFF
    licence spirv-headers "$src" "glslang libglslang"
    done_with spirv-headers
}

# Goes into glslang whole. On the Mac glslang does without it; here it may not. libplacebo asks
# glslang to leave the names of variables out of a compiled shader, and without SPIRV-Tools
# they silently stay: SPIRV-Cross writes them into Direct3D's language, where one that is also
# a function of that language ("frac", in tone mapping at the best quality) stops the shader.
build_spirv_tools() {
    local src; src="$(unpack spirv-tools)"
    cmake_project spirv-tools "$src" -DBUILD_SHARED_LIBS=OFF -DSPIRV_TOOLS_BUILD_STATIC=ON \
        -DSPIRV-Headers_SOURCE_DIR="$PREFIX" -DSPIRV_WERROR=OFF \
        -DSPIRV_SKIP_EXECUTABLES=ON -DSPIRV_SKIP_TESTS=ON
    licence spirv-tools "$src" "glslang libglslang"
    done_with spirv-tools
}

# glslang compiles libplacebo's and ncnn's shaders.
build_glslang() {
    local src; src="$(unpack glslang)"
    cmake_project glslang "$src" -DBUILD_SHARED_LIBS=ON \
        -DENABLE_OPT=ON -DBUILD_EXTERNAL=OFF -DALLOW_EXTERNAL_SPIRV_TOOLS=ON -DGLSLANG_TESTS=OFF -DENABLE_GLSLANG_BINARIES=OFF \
        -DGLSLANG_ENABLE_INSTALL=ON -DENABLE_HLSL=OFF
    licence glslang "$src" "glslang libglslang libSPIRV SPIRV libglslang-default-resource-limits glslang-default-resource-limits" \
        "The GPL-3.0-or-later part is Bison's parser skeleton, which may be used under the Bison exception given in the text below."
    done_with glslang
}

# SPIRV-Cross writes those shaders again as Direct3D's, for libplacebo.
build_spirv_cross() {
    local src; src="$(unpack spirv-cross)"
    cmake_project spirv-cross "$src" -DSPIRV_CROSS_SHARED=ON -DSPIRV_CROSS_STATIC=ON \
        -DSPIRV_CROSS_CLI=OFF -DSPIRV_CROSS_ENABLE_TESTS=OFF
    licence spirv-cross "$src" libspirv-cross-c-shared
    done_with spirv-cross
}

build_libplacebo() {
    local src; src="$(unpack libplacebo)"
    # Its build looks for glslang's SPIRV library in the folder named by vulkan-sdk, but for
    # glslang's own two in the compiler's folders alone, where MSYS2's may lie: the one change
    # made to its source here names the same folder for those.
    local glsl="$src/src/glsl/meson.build" find
    for find in "cxx.find_library('glslang-default-resource-limits', required: false" \
                "cxx.find_library('glslang', required: required, static: static"; do
        [ "$(grep -cF "$find)" "$glsl")" = 1 ] || { echo "libplacebo: $glsl has changed; look at the patch" >&2; exit 1; }
        sed -i "s|$find)|$find, dirs: [get_option('vulkan-sdk') / 'lib'])|" "$glsl"
    done
    CFLAGS="-I$PREFIX/include" CXXFLAGS="-I$PREFIX/include" \
    meson_project libplacebo "$src" \
        -Dvulkan-sdk="$PREFIX" -Dd3d11=enabled -Dglslang=enabled -Dlcms=enabled \
        -Dshaderc=disabled -Dvulkan=disabled -Dopengl=disabled -Dlibdovi=disabled \
        -Dunwind=disabled -Dxxhash=disabled \
        -Ddemos=false -Dtests=false -Dbench=false -Dfuzz=false
    # Without a GLSL compiler it builds all the same, and no video is shown.
    local has
    for has in GLSLANG D3D11 LCMS; do
        grep -q "^#define PL_HAVE_$has 1" "$BUILD_DIR/libplacebo/out/src/include/libplacebo/config.h" \
            || { echo "libplacebo was configured without $has" >&2; exit 1; }
    done
    licence libplacebo "$src" libplacebo \
        "Built with two lines of src/glsl/meson.build changed, so that glslang is found where it was installed (scripts/build-libraries-windows.sh, build_libplacebo)."
    notice libplacebo "$src" src/filters.c "Rougier"
    notice libplacebo "$src" src/convert.cc "Alexis Naveros"
    done_with libplacebo
}

build_ffmpeg() {
    local src; src="$(unpack ffmpeg)"
    local configure=(
        --prefix="$PREFIX" --arch=x86_64 --target-os=mingw32 --cc=gcc --cxx=g++
        --pkg-config=pkg-config
        --extra-cflags="-I$PREFIX/include" --extra-ldflags="-L$PREFIX/lib"
        --enable-shared --disable-static
        --disable-programs --disable-doc --disable-debug
        --disable-avdevice
        --disable-autodetect
        --enable-x86asm
        --enable-w32threads --enable-zlib --enable-bzlib
        # Subtitles in other character sets (see build-libraries-macos.sh).
        --enable-iconv --extra-libs=-liconv
        --enable-d3d11va --enable-dxva2
        --enable-libdav1d
        --disable-encoders --enable-encoder=png
        --disable-muxers
        --disable-protocols --enable-protocol=file,http,tcp
    )
    ( cd "$src" && run ffmpeg configure ./configure "${configure[@]}" \
      && run ffmpeg make make -j"$JOBS" && run ffmpeg install make install )
    # None of the GPL may have come in: FFmpeg says itself what licence it came out under.
    local licence_name has
    licence_name="$(sed -n 's/^#define FFMPEG_LICENSE "\(.*\)"$/\1/p' "$src/config.h")"
    if [ "$licence_name" != "LGPL version 2.1 or later" ] \
        || grep -q 'enable-gpl\|enable-nonfree\|enable-version3' "$src/config.h"; then
        echo "FFmpeg came out as \"$licence_name\", not the LGPL 2.1" >&2
        exit 1
    fi
    for has in X86ASM ICONV ZLIB BZLIB D3D11VA LIBDAV1D HEVC_D3D11VA2_HWACCEL; do
        grep -hq "^#define \(HAVE\|CONFIG\)_$has 1" "$src/config.h" "$src/config_components.h" \
            || { echo "FFmpeg was configured without $has" >&2; exit 1; }
    done
    licence ffmpeg "$src" "avcodec avfilter avformat avutil swresample swscale" \
        "This software is based in part on the work of the Independent JPEG Group (libavcodec's jrevdct.c, jfdctfst.c and jfdctint, as FFmpeg's LICENSE.md asks)."
    {
        echo "copyright: Copyright (c) 2000-$(sed -n 's/^#define CONFIG_THIS_YEAR //p' "$src/config.h") the FFmpeg developers"
        echo "configuration: $(sed -n 's/^#define FFMPEG_CONFIGURATION "\(.*\)"$/\1/p' "$src/config.h" \
            | sed "s|$PREFIX|<prefix>|g")"
    } >>"$LICENSES/ffmpeg/LICENSE-INFO"
    done_with ffmpeg
}

build_freetype() {
    local src; src="$(unpack freetype)"
    # Without HarfBuzz (which is built on it), PNG glyphs, bzip2 or Brotli: what subtitles need.
    meson_project freetype "$src" -Dzlib=system -Dpng=disabled -Dbzip2=disabled \
        -Dbrotli=disabled -Dharfbuzz=disabled -Dtests=disabled
    licence freetype "$src" libfreetype \
        "Under the FreeType License (FTL), chosen of the two. Portions of this software are copyright © 2026 The FreeType Project (https://freetype.org). All rights reserved."
    done_with freetype
}

build_fribidi() {
    local src; src="$(unpack fribidi)"
    meson_project fribidi "$src" -Ddeprecated=false -Ddocs=false -Dbin=false -Dtests=false
    licence fribidi "$src" libfribidi
    # Whose it is, as its own source says (the LGPL asks for it beside the player's notice).
    echo "copyright: $(sed -n 's/^ \* \(Copyright (C) .*\)$/\1/p' "$src/lib/fribidi.c" | paste -sd'|' | sed 's/|/; /g')" \
        >>"$LICENSES/fribidi/LICENSE-INFO"
    done_with fribidi
}

build_harfbuzz() {
    local src; src="$(unpack harfbuzz)"
    meson_project harfbuzz "$src" -Dauto_features=disabled \
        -Dglib=disabled -Dgobject=disabled -Dcairo=disabled -Dicu=disabled -Dgraphite2=disabled \
        -Dfreetype=disabled -Dchafa=disabled -Dintrospection=disabled \
        -Dtests=disabled -Ddocs=disabled -Dutilities=disabled -Dbenchmark=disabled
    licence harfbuzz "$src" libharfbuzz
    notice harfbuzz "$src" src/hb-ucd.cc "Grigori Goronzy"
    done_with harfbuzz
}

build_libass() {
    local src; src="$(unpack libass)"
    # Fonts come from Windows itself (DirectWrite); fontconfig is not used.
    meson_project libass "$src" -Dauto_features=disabled \
        -Ddirectwrite=enabled -Dasm=enabled -Dfontconfig=disabled -Dlibunibreak=disabled
    licence libass "$src" libass
    done_with libass
}

build_ncnn() {
    local src; src="$(unpack ncnn)"
    # Its own small Vulkan loader opens the graphics driver's vulkan-1.dll when there is one,
    # so the player starts on a machine without it.
    cmake_project ncnn "$src" -DNCNN_VERSION="$(field ncnn 2)" \
        -DNCNN_SHARED_LIB=ON -DNCNN_VULKAN=ON -DNCNN_SIMPLEVK=ON \
        -DNCNN_SYSTEM_GLSLANG=ON -DGLSLANG_TARGET_DIR="$PREFIX/lib/cmake/glslang" \
        -DNCNN_OPENMP=ON -DNCNN_BUILD_TOOLS=OFF -DNCNN_BUILD_EXAMPLES=OFF \
        -DNCNN_BUILD_BENCHMARK=OFF -DNCNN_BUILD_TESTS=OFF -DNCNN_PYTHON=OFF
    licence ncnn "$src" libncnn
    done_with ncnn
}

runtime() { echo "$RUNTIME" | awk -v n="$1" -v i="$2" '$1 == n { print $i }'; }
runtime_version() { pacman -Q "$MINGW_PACKAGE_PREFIX-$1" | cut -d' ' -f2; }
runtime_source() { # the source package of MSYS2's a library was built from
    echo "https://repo.msys2.org/mingw/sources/mingw-w64-$(runtime "$1" 5)-$(runtime_version "$1").src.tar.zst"
}

# The compiler's libraries, as they are in MSYS2, with their licences.
copy_runtime() {
    local name file out
    for name in $(echo "$RUNTIME" | awk 'NF { print $1 }'); do
        cp "$MINGW_PREFIX/bin/$(runtime "$name" 2).dll" "$PREFIX_DIR/bin/"
        out="$LICENSES/$name"
        rm -rf "$out"
        mkdir -p "$out"
        for file in $(runtime "$name" 4 | tr ',' ' '); do cp "$MINGW_PREFIX/$file" "$out/"; done
        {
            echo "name: $name"
            echo "version: $(runtime_version "$name")"
            echo "license: $(runtime "$name" 3 | sed 's/,/ AND /g; s/-WITH-/ WITH /g')"
            echo "source: $(runtime_source "$name")"
            echo "libraries: $(runtime "$name" 2 | sed 's/-[0-9]*$//')"
            echo "note: The compiler's own library, as built by the MSYS2 project."
        } >"$out/LICENSE-INFO"
    done
}

# Every library in prefix/bin needs only its neighbours there and Windows itself: nothing of
# MSYS2's came in by the way.
check() {
    local dll need bad="" system
    system="$(cygpath -u "$SYSTEMROOT")/System32"
    for dll in "$PREFIX_DIR"/bin/*.dll; do
        while read -r need; do
            [ -f "$PREFIX_DIR/bin/$need" ] && continue
            case "${need,,}" in
                api-ms-win-*) continue ;;
                vulkan-1.dll) ;; # a graphics driver's, not on every machine
                *) [ ! -f "$system/$need" ] || continue ;;
            esac
            bad+=$'\n'"$(basename "$dll") needs $need"
        done < <(objdump -p "$dll" | sed -n 's/^\tDLL Name: //p')
    done
    [ -z "$bad" ] || { echo "not fit to be given out:$bad" >&2; exit 1; }
}

# The corresponding source of what is given out, in one file: the archives, the compiler's
# runtime, and the player's own source as it is in this folder now, which is what a build made
# now is of. What git ignores is left out.
pack_sources() {
    local out="$1" name stage commit url file of_player
    case "$out" in /*) ;; *) out="$PWD/$out" ;; esac
    for name in $(names); do fetch "$name"; done
    mkdir -p "$SRC_DIR/runtime"
    for name in $(echo "$RUNTIME" | awk 'NF { print $1 }'); do
        url="$(runtime_source "$name")"
        file="$SRC_DIR/runtime/${url##*/}"
        [ ! -f "$file" ] || continue
        echo "fetching ${url##*/}" >&2
        rm -f "$file.part"
        # Signed by MSYS2's packagers, whose keys pacman holds.
        curl -fsSL --retry 3 -o "$file.part" "$url" && curl -fsSL --retry 3 -o "$file.sig" "$url.sig" \
            && gpgv --keyring /etc/pacman.d/gnupg/pubring.gpg "$file.sig" "$file.part" >/dev/null 2>&1 \
            || { rm -f "$file.part" "$file.sig"; echo "could not download ${url##*/}, or its signature is wrong" >&2; exit 1; }
        mv "$file.part" "$file"
    done
    commit="$(git -C "$ROOT" rev-parse HEAD)"
    of_player="The player's own source, as of commit $commit, is in application/"
    [ -z "$(git -C "$ROOT" status --porcelain)" ] \
        || of_player="$of_player
with the changes made since that are not in it: it is the source this build is of"
    stage="$(mktemp -d "$HOME_DIR/sources.XXXXXX")"
    mkdir -p "$stage/archives/runtime" "$stage/application"
    for name in $(names); do cp "$(archive_of "$name")" "$stage/archives/"; done
    for name in $(echo "$RUNTIME" | awk 'NF { print $1 }'); do
        url="$(runtime_source "$name")"
        cp "$SRC_DIR/runtime/${url##*/}" "$stage/archives/runtime/"
    done
    git -C "$ROOT" ls-files -z --cached --others --exclude-standard \
        | while IFS= read -r -d '' file; do [ ! -e "$ROOT/$file" ] || printf '%s\0' "$file"; done \
        | tar -C "$ROOT" --null -T - --transform "s|^|bitspring-video/|" \
              -cf "$stage/application/bitspring-video.tar"
    cat >"$stage/README.txt" <<EOF
The source of BitSpring Video for Windows and of the libraries in it.

$of_player
(also at https://github.com/crash2bash/bitspring-video).
archives/ holds each library's source as its project published it, and archives/runtime/ that
of the compiler's own libraries, as the MSYS2 project built them.

scripts/build-libraries-windows.sh in the player's source names every archive with its address
and sha256 and every option each was built with; put the archives in target/windows-libs/src/<name>/
to build without downloading. scripts/release-windows.sh then makes the player.
EOF
    tar -cf "$out" -C "$stage" .
    rm -rf "$stage"
    echo "sources: $out ($(du -h "$out" | cut -f1))"
}

[ "${MSYSTEM:-}" = UCRT64 ] || { echo "this is run in an MSYS2 UCRT64 shell" >&2; exit 1; }
if [ "${1:-}" = "--sources" ]; then
    [ -n "${2:-}" ] || { echo "--sources needs the file to write" >&2; exit 1; }
    pack_sources "$2"
    exit 0
fi
for tool in make cmp gcc cmake ninja pkg-config nasm meson; do
    command -v "$tool" >/dev/null || { echo "$tool is missing: see the pacman line at the top of this script" >&2; exit 1; }
done

# As on the Mac: .ready is written last, once all of it has been checked, and
# release-windows.sh takes no libraries without it.
if [ "${1:-}" = "--clean" ] || [ "$(cat "$PREFIX_DIR/.built-by" 2>/dev/null)" != "$STAMP" ]; then
    rm -rf "$BUILD_DIR" "$PREFIX_DIR"
fi
mkdir -p "$PREFIX_DIR"/{bin,include,lib/pkgconfig} "$BUILD_DIR" "$LICENSES"
echo "$STAMP" >"$PREFIX_DIR/.built-by"
rm -f "$PREFIX_DIR/.ready"
# As Windows writes it: the compiler and the rest are Windows programs, and the .pc files
# are read by them.
PREFIX="$(cygpath -m "$PREFIX_DIR")"
# Only what this script built is found through pkg-config, nothing of MSYS2's.
export PKG_CONFIG_LIBDIR="$PREFIX/lib/pkgconfig"
export PKG_CONFIG_PATH=""
unset CFLAGS CXXFLAGS CPPFLAGS LDFLAGS

while read -r -a together; do
    waiting=()
    for name in "${together[@]}"; do built "$name" || waiting+=("$name"); done
    [ "${#waiting[@]}" -gt 0 ] || continue
    # The machine's processors, shared among those built at once.
    JOBS=$(( ($(nproc) + ${#waiting[@]} - 1) / ${#waiting[@]} ))
    pids=()
    for name in "${waiting[@]}"; do
        "build_${name//-/_}" &
        pids+=("$!")
    done
    failed=""
    for pid in "${pids[@]}"; do wait "$pid" || failed=1; done
    [ -z "$failed" ] || exit 1
done <<<"$(echo "$ORDER" | sed '/^$/d')"
copy_runtime
check
echo "$STAMP" >"$PREFIX_DIR/.ready"
echo "ready in $PREFIX_DIR"

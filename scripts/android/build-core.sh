#!/bin/bash
# Builds the player's core for Android (crates/androidhost, as libbitspring_video_core.so) for
# each kind of processor and puts it where the application's build picks it up
# (android/app/src/main/jniLibs/<abi>/).
#
#   scripts/android/build-core.sh [--debug] [arm64-v8a] [armeabi-v7a]
#
# The libraries it links are those of scripts/android/build-libraries.sh, under
# $BSV_ANDROID_HOME (default: target/android). That folder may have been moved, or its disk
# renamed, since they were made: they are read as lying where they are found
# (crates/engine/build.rs).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
export BSV_ANDROID_HOME="${BSV_ANDROID_HOME:-$ROOT/target/android}"
API=28

NDK="${ANDROID_NDK_HOME:-}"
if [ -z "$NDK" ]; then
    NDK="$(ls -d "$HOME"/Library/Android/sdk/ndk/* 2>/dev/null | sort -V | tail -1)"
fi
[ -d "$NDK" ] || { echo "no Android NDK found: set ANDROID_NDK_HOME" >&2; exit 1; }
HOST_TAG="$(ls "$NDK/toolchains/llvm/prebuilt" | head -1)"
BIN="$NDK/toolchains/llvm/prebuilt/$HOST_TAG/bin"

PROFILE=release
FLAG=--release
if [ "${1:-}" = "--debug" ]; then
    PROFILE=debug
    FLAG=
    shift
fi
if [ $# -eq 0 ]; then
    set -- arm64-v8a armeabi-v7a
fi

for abi in "$@"; do
    case "$abi" in
        arm64-v8a)   target=aarch64-linux-android;   cc=aarch64-linux-android ;;
        armeabi-v7a) target=armv7-linux-androideabi; cc=armv7a-linux-androideabi ;;
        x86_64)      target=x86_64-linux-android;    cc=x86_64-linux-android ;;
        *) echo "unknown ABI $abi" >&2; exit 1 ;;
    esac
    upper="$(echo "$target" | tr 'a-z-' 'A-Z_')"
    under="$(echo "$target" | tr '-' '_')"
    export "CC_$under=$BIN/${cc}${API}-clang"
    export "CXX_$under=$BIN/${cc}${API}-clang++"
    export "AR_$under=$BIN/llvm-ar"
    export "CARGO_TARGET_${upper}_LINKER=$BIN/${cc}${API}-clang"
    # Pages of 16 KB, which newer devices use, and nothing kept that nothing calls.
    export "CARGO_TARGET_${upper}_RUSTFLAGS=-C link-arg=-Wl,-z,max-page-size=16384 -C link-arg=-Wl,--gc-sections"
    ( cd "$ROOT" && cargo build $FLAG --target "$target" -p bsv-androidhost )
    out="$ROOT/android/app/src/main/jniLibs/$abi"
    mkdir -p "$out"
    cp "$ROOT/target/$target/$PROFILE/libbitspring_video_core.so" "$out/"
    "$BIN/llvm-strip" --strip-unneeded "$out/libbitspring_video_core.so"
    echo "[$abi] $(du -h "$out/libbitspring_video_core.so" | cut -f1) $out/libbitspring_video_core.so"
done

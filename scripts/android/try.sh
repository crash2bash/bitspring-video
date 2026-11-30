#!/bin/bash
# Builds the application for a 64-bit device or the emulator, installs it on whatever adb sees,
# plays a file that is already on the device and shows what the player says about it.
#
#   scripts/android/try.sh /sdcard/Movies/film.mkv [seconds to watch, default 8]
#
# A command goes to the player that is running the same way the remote's keys do:
#   adb shell am start -n app.bitspring.video/.PlayerActivity --es command "seek-to 90"
# (The `path` and `command` extras are read by a build made for debugging only, which this
# one is: any application could send them, and commands can write files.)
#
# For an emulator: an Android TV image, started with `-no-audio` (nothing then reaches this
# machine's sound output) and, to keep it off the screen, `-no-window`. Its decoders take 8-bit
# H.264 and HEVC only, and prove nothing about HDR, Dolby Vision or sound passed on as it is.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
ADB="$ANDROID_HOME/platform-tools/adb"
FILE="${1:?a file on the device, such as /sdcard/Movies/film.mkv}"

"$ROOT/scripts/android/build-core.sh" --debug arm64-v8a
( cd "$ROOT/android" && ./gradlew --console=plain -q assembleDebug )
"$ADB" install -r "$ROOT/android/app/build/outputs/apk/debug/app-debug.apk"
# Films and the files beside them are read by name, which needs access to all files.
"$ADB" shell appops set app.bitspring.video MANAGE_EXTERNAL_STORAGE allow
"$ADB" shell am force-stop app.bitspring.video
"$ADB" logcat -c
"$ADB" shell am start -n app.bitspring.video/.PlayerActivity --es path "$FILE" >/dev/null
sleep "${2:-8}"
"$ADB" logcat -d -s BitSpringVideo:V AndroidRuntime:E | cut -c32-

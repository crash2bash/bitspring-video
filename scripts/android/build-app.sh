#!/bin/bash
# Builds the Android TV application (android/) into an .apk, the core first, then the file
# of licences the application shows of what is in it (scripts/android/licenses.py).
#
#   scripts/android/build-app.sh [--debug-core] [gradle tasks ...]     default task: assembleDebug
#
# $ANDROID_HOME is the Android SDK (default: ~/Library/Android/sdk). $GRADLE_USER_HOME, when
# set, is where Gradle keeps what it downloads.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Library/Android/sdk}"

CORE_FLAG=
if [ "${1:-}" = "--debug-core" ]; then
    CORE_FLAG=--debug
    shift
fi
"$ROOT/scripts/android/build-core.sh" $CORE_FLAG
"$ROOT/scripts/android/licenses.py"

cd "$ROOT/android"
if [ $# -eq 0 ]; then
    set -- assembleDebug
fi
./gradlew --console=plain "$@"
ls -lh app/build/outputs/apk/*/*.apk 2>/dev/null || true

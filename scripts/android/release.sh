#!/bin/bash
# Builds the Android TV application as it is given out: the core for both kinds of processor,
# made smaller, signed with the person's own key, as one .apk that installs on any Android TV.
#
#   BSV_MARKETING_VERSION=1.2 scripts/android/release.sh    # the release, into target/release-android
#   scripts/android/release.sh --test                       # the same build for trying, signed
#                                                           # with the debugging key: not to give out
#
# The key is not in the repository. android/keystore.properties says where it is:
#
#   storeFile=/Users/you/keys/bitspring-video.jks
#   storePassword=...
#   keyAlias=bitspring-video
#   keyPassword=...
#
# Made once, with the JDK's own tool, and kept for good: a build signed with another key does
# not install over one that is on a device, and whoever has the key can sign as you. So it is
# kept outside this folder, where nothing can commit it by oversight.
#
#   keytool -genkeypair -v -keystore ~/keys/bitspring-video.jks -alias bitspring-video \
#       -keyalg RSA -keysize 4096 -validity 10000
#
# $BSV_ANDROID_HOME is where the libraries of scripts/android/build-libraries.sh are.
# BSV_ANDROID_VERSION_CODE says the number the system compares builds by, for a second build
# of the same version (default: 1.2.3 is 10203).
set -euo pipefail

cd "$(dirname "$0")/../.."
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Library/Android/sdk}"

TEST=0
case "$#:${1:-}" in
    0:) ;;
    1:--test) TEST=1 ;;
    *) echo "Usage: $0 [--test]" >&2; exit 2 ;;
esac

fail() { echo "$*" >&2; exit 1; }

# No version is assumed for a release: one built under the last one's number by oversight
# would be taken for it.
if [ $TEST = 0 ] && [ -z "${BSV_MARKETING_VERSION:-}" ]; then
    echo "say which version this is: BSV_MARKETING_VERSION=<version> $0" >&2
    exit 2
fi
VERSION="${BSV_MARKETING_VERSION:-0.1.0}"
# The number the system compares builds by leaves two figures each for the second and third
# parts (1.2.3 is 10203): past 99 one version's number would be another's.
[[ "$VERSION" =~ ^[0-9]+(\.[0-9]+){0,2}$ ]] || fail "\"$VERSION\" is not a version"
[ -n "${BSV_ANDROID_VERSION_CODE:-}" ] || [[ "$VERSION" =~ ^[0-9]{1,4}(\.[0-9]{1,2}){0,2}$ ]] || fail "\"$VERSION\" has no number of its own (the second and third parts go up to 99): say one, BSV_ANDROID_VERSION_CODE=<number>"
OUT="target/release-android"
APK="$OUT/BitSpring-Video-$VERSION-android-tv.apk"

# Everything that can stop a release is asked before the long build, not after it.
if [ $TEST = 0 ]; then
    git rev-parse --is-inside-work-tree >/dev/null 2>&1 || fail "this is not a checkout git can answer for: a release is built from a commit"
    [ -z "$(git status --porcelain)" ] || fail "the tree has changes that are not committed: a release is built from a commit"
    [ ! -e "$APK" ] || fail "already built: $APK. Keep it, or move it away to build that version again."
    [ -f android/keystore.properties ] || fail "no key to sign with: android/keystore.properties is not there (see the top of this script)"
    BUILT=android/app/build/outputs/apk/release/app-release.apk
else
    APK="$OUT/BitSpring-Video-$VERSION-android-tv-test.apk"
    [ -f android/keystore.properties ] || export BSV_ANDROID_TEST_SIGNING=1
    BUILT=android/app/build/outputs/apk/release/app-release.apk
fi
export BSV_MARKETING_VERSION="$VERSION"

scripts/android/build-core.sh arm64-v8a armeabi-v7a
( cd android && ./gradlew --console=plain clean assembleRelease )
[ -f "$BUILT" ] || fail "the build left no $BUILT"

# What is given out is looked at once more: signed, by whom, and holding both processors' cores.
SIGNER="$(ls -d "$ANDROID_HOME"/build-tools/* | sort -V | tail -1)/apksigner"
"$SIGNER" verify --print-certs "$BUILT" | sed -n '1,3p'
for abi in arm64-v8a armeabi-v7a; do
    unzip -l "$BUILT" "lib/$abi/libbitspring_video_core.so" >/dev/null || fail "the core for $abi is not in the .apk"
done

mkdir -p "$OUT"
cp "$BUILT" "$APK"
echo
ls -lh "$APK"
shasum -a 256 "$APK"
if [ $TEST = 1 ]; then
    echo "A build for trying, not to give out${BSV_ANDROID_TEST_SIGNING:+: signed with the debugging key}."
fi

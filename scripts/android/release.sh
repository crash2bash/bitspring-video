#!/bin/bash
# Builds the Android TV application as it is given out: the core for both kinds of processor,
# made smaller, signed with the person's own key. It comes out twice, from one build: as one
# .apk that installs on any Android TV, and as an .aab (an Android App Bundle), the only form
# Google Play takes a new application in. Play makes each device's .apk out of the bundle and
# signs those itself (Play App Signing); the key here then only tells Play the bundle is yours.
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
# not install over one that is on a device, Play refuses a bundle signed with another key than
# the first one was, and whoever has the key can sign as you. So it is kept outside this
# folder, where nothing can commit it by oversight.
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
NAME="BitSpring-Video-$VERSION-android-tv"
[ $TEST = 0 ] || NAME="$NAME-test"
APK="$OUT/$NAME.apk"
AAB="$OUT/$NAME.aab"
SOURCES="$OUT/$NAME-library-sources.tar"
BUILT=android/app/build/outputs/apk/release/app-release.apk
BUILT_AAB=android/app/build/outputs/bundle/release/app-release.aab

# Everything that can stop a release is asked before the long build, not after it.
if [ $TEST = 0 ]; then
    git rev-parse --is-inside-work-tree >/dev/null 2>&1 || fail "this is not a checkout git can answer for: a release is built from a commit"
    [ -z "$(git status --porcelain)" ] || fail "the tree has changes that are not committed: a release is built from a commit"
    for made in "$APK" "$AAB" "$SOURCES"; do
        [ ! -e "$made" ] || fail "already built: $made. Keep it, or move it away to build that version again."
    done
    [ -f android/keystore.properties ] || fail "no key to sign with: android/keystore.properties is not there (see the top of this script)"
else
    [ -f android/keystore.properties ] || export BSV_ANDROID_TEST_SIGNING=1
fi
export BSV_MARKETING_VERSION="$VERSION"

scripts/android/build-core.sh arm64-v8a armeabi-v7a
# What the application says of the libraries in it, and under which licences: written anew
# for every build, out of the sources those libraries were built from.
scripts/android/licenses.py
# One build makes both, so the .apk and the bundle hold the same code under the same number.
( cd android && ./gradlew --console=plain clean assembleRelease bundleRelease )
[ -f "$BUILT" ] || fail "the build left no $BUILT"
[ -f "$BUILT_AAB" ] || fail "the build left no $BUILT_AAB"

# What is given out is looked at once more: signed, by whom, and holding both processors' cores.
SIGNER="$(ls -d "$ANDROID_HOME"/build-tools/* | sort -V | tail -1)/apksigner"
CERTS="$("$SIGNER" verify --print-certs "$BUILT")"
echo "$CERTS" | sed -n '1,3p'
for abi in arm64-v8a armeabi-v7a; do
    unzip -l "$BUILT" "lib/$abi/libbitspring_video_core.so" >/dev/null || fail "the core for $abi is not in the .apk"
    unzip -l "$BUILT_AAB" "base/lib/$abi/libbitspring_video_core.so" >/dev/null || fail "the core for $abi is not in the .aab"
done
# The libraries' licences ask to go with every copy: neither form is given out without them.
unzip -l "$BUILT" assets/Licenses.txt >/dev/null || fail "the licences are not in the .apk"
unzip -l "$BUILT_AAB" base/assets/Licenses.txt >/dev/null || fail "the licences are not in the .aab"

# A bundle is signed the way a .jar is, which apksigner does not read and the JDK's tools do.
# Asked strictly, jarsigner answers with a sum: 1 when a file is not what was signed, 16 when
# a file was put in after the signing; the rest is about a key nobody else vouches for, which
# is every key made as the top of this script says. It finds nothing wrong with a bundle
# nobody signed, so the key is asked for as well: it has to be the one the .apk was signed with.
SAID=0
jarsigner -verify -strict "$BUILT_AAB" >/dev/null 2>&1 || SAID=$?
[ $((SAID & 17)) = 0 ] || fail "the .aab does not hold what was signed, or holds more"
APK_KEY="$(echo "$CERTS" | sed -n 's/^Signer #1 certificate SHA-256 digest: //p')"
AAB_CERTS="$(keytool -printcert -jarfile "$BUILT_AAB")"
AAB_KEY="$(echo "$AAB_CERTS" | sed -n 's/^[[:space:]]*SHA256: //p' | sed -n '1p' | tr -d ':' | tr 'A-F' 'a-f')"
[ -n "$AAB_KEY" ] || fail "the .aab is not signed"
[ "$AAB_KEY" = "$APK_KEY" ] || fail "the .aab is signed with another key ($AAB_KEY) than the .apk ($APK_KEY)"
echo "The .aab is signed with the same key."

mkdir -p "$OUT"
# The source of the libraries under the LGPL goes out with every copy: published beside it.
# Packed first, and under another name until the rest is there: were it to fail, nothing
# would be left that looks like a release, or that stops the next try.
scripts/android/build-libraries.sh --sources "$SOURCES.part"
cp "$BUILT" "$APK"
cp "$BUILT_AAB" "$AAB"
mv "$SOURCES.part" "$SOURCES"
echo
ls -lh "$APK" "$AAB" "$SOURCES"
shasum -a 256 "$APK" "$AAB" "$SOURCES"
[ $TEST = 1 ] || echo "Give out with it: $SOURCES. Nothing has been published."
if [ $TEST = 1 ]; then
    echo "A build for trying, not to give out${BSV_ANDROID_TEST_SIGNING:+: signed with the debugging key}."
fi

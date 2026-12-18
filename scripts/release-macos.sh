#!/bin/bash
# Build BitSpring Video as it is given out directly: the app signed with a Developer ID, in a
# disk image that Apple has notarized, with the source of its libraries beside it.
#
#   BSV_MARKETING_VERSION=1.2 scripts/release-macos.sh    # the release, into target/release-macos
#   scripts/release-macos.sh --test    # the same image signed for this Mac only: to try out
#
# It differs from the Mac App Store's copy (scripts/package-app-store.sh) in this: no sandbox
# and no entitlements, the loopback stream of BitSpring Torrent is in, and Apple checks it by
# notarization, not by review.
#
# The release needs, of the Apple Developer Program:
# - a "Developer ID Application" certificate with its key in this Mac's keychain (Xcode >
#   Settings > Accounts > Manage Certificates; only the account's holder can make one);
# - the credentials for notarization, stored once in the keychain under a name:
#     xcrun notarytool store-credentials bitspring-notary
#
# BSV_MARKETING_VERSION   the version given out, which a release has to be told: the one the
#                         app shows, and the one in the files' names (a test: the workspace's)
# BSV_APP_IDENTITY        the certificate's full name, when the keychain has several
# BSV_SIGNING_KEYCHAIN    a keychain of its own for signing, unlocked beforehand
# BSV_NOTARY_PROFILE      the name the credentials are stored under (default bitspring-notary)
# BSV_TEST_IDENTITY       with --test: an "Apple Development" identity, for a hardened build
set -euo pipefail
cd "$(dirname "$0")/.."

TEST=0
case "$#:${1:-}" in
    0:) ;;
    1:--test) TEST=1 ;;
    *) echo "Usage: $0 [--test]" >&2; exit 2 ;;
esac
NAME="BitSpring Video"
# No version is assumed for a release: one built under the last one's number by oversight
# would be taken for it.
if [ $TEST = 0 ] && [ -z "${BSV_MARKETING_VERSION:-}" ]; then
    echo "say which version this is: BSV_MARKETING_VERSION=<version> $0" >&2
    exit 2
fi
VERSION="${BSV_MARKETING_VERSION:-$(cargo metadata --locked --no-deps --format-version 1 |
    python3 -c 'import json,sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"] == "bitspring-video"))')}"
PROFILE="${BSV_NOTARY_PROFILE:-bitspring-notary}"
LIBS_HOME="${BSV_MAC_LIBS_HOME:-$PWD/target/macos-libs}"
OUT="target/release-macos"
STEM="$OUT/BitSpring-Video-$VERSION"
IMAGE="$STEM.dmg"

fail() { echo "$*" >&2; exit 1; }

[[ "$VERSION" =~ ^[0-9]+(\.[0-9]+){0,2}$ ]] || fail "\"$VERSION\" is not a version"
KEYCHAIN=(${BSV_SIGNING_KEYCHAIN:+--keychain "$BSV_SIGNING_KEYCHAIN"})

# Everything that can stop a release is asked before the long build, not after it.
if [ $TEST = 0 ]; then
    [ -z "$(git status --porcelain)" ] || fail "the tree has changes that are not committed: a release is built from a commit"
    [ ! -e "$IMAGE" ] || fail "already built: $IMAGE. Keep it, or move it away to build that version again."
    APP_IDENTITY="${BSV_APP_IDENTITY:-}"
    if [ -z "$APP_IDENTITY" ]; then
        found="$(security find-identity -v -p codesigning ${BSV_SIGNING_KEYCHAIN:+"$BSV_SIGNING_KEYCHAIN"} |
            sed -n 's/.*"\(Developer ID Application: .*\)"$/\1/p' | sort -u)"
        [ -n "$found" ] || fail "no \"Developer ID Application\" certificate in the keychain: create one in Xcode > Settings > Accounts > Manage Certificates"
        [ "$(wc -l <<<"$found")" -eq 1 ] || fail "several Developer ID certificates: name one in BSV_APP_IDENTITY"
        APP_IDENTITY="$found"
    fi
    [[ "$APP_IDENTITY" == "Developer ID Application: "* ]] \
        || fail "\"$APP_IDENTITY\" is not a Developer ID Application certificate, which is the one a disk image is signed with"
    xcrun notarytool history --keychain-profile "$PROFILE" >/dev/null 2>&1 \
        || fail "no notarization credentials under \"$PROFILE\": store them with xcrun notarytool store-credentials $PROFILE"
    SIGN=(codesign --force --timestamp --options runtime --sign "$APP_IDENTITY" ${KEYCHAIN[@]+"${KEYCHAIN[@]}"})
elif [ -n "${BSV_TEST_IDENTITY:-}" ]; then
    [[ "$BSV_TEST_IDENTITY" == "Apple Development: "* ]] || fail "BSV_TEST_IDENTITY must name an Apple Development identity"
    SIGN=(codesign --force --options runtime --sign "$BSV_TEST_IDENTITY" ${KEYCHAIN[@]+"${KEYCHAIN[@]}"})
else
    # No team, so no hardened runtime: the libraries would not be let in.
    SIGN=(codesign --force --sign -)
fi

# The app, from our own libraries only: Homebrew's carry the GPL and a newer macOS.
BSV_MAC_LIBS="$(cd "$LIBS_HOME/prefix" 2>/dev/null && pwd -P)" \
    || fail "no libraries in $LIBS_HOME/prefix: run scripts/build-libraries-macos.sh first"
export BSV_MAC_LIBS BSV_MAC_LIBS_HOME="$LIBS_HOME"
# Whatever the shell was last set up for: this is not the App Store's build.
unset BSV_CARGO_FEATURES
export CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_PROFILE_RELEASE_SPLIT_DEBUGINFO=packed
scripts/bundle-macos.sh

mkdir -p "$OUT"
APP="$OUT/$NAME.app"
rm -rf "$APP" "$OUT/bitspring-video.dSYM"
ditto "target/bundle/$NAME.app" "$APP"
ditto target/release/bitspring-video.dSYM "$OUT/bitspring-video.dSYM"

PLIST="$APP/Contents/Info.plist"
plist() { /usr/libexec/PlistBuddy -c "$1" "$PLIST"; }
plist "Set :CFBundleShortVersionString $VERSION"
plist "Set :CFBundleVersion $VERSION"
plist "Add :CFBundleDevelopmentRegion string en"
plist "Add :NSHumanReadableCopyright string Copyright © 2026 Oleksandr Hurov"

# The libraries first, each signed by itself, then the app around them.
find "$APP/Contents/Frameworks" -name '*.dylib' -print0 | xargs -0 "${SIGN[@]}"
"${SIGN[@]}" "$APP"
codesign --verify --deep --strict "$APP"
! codesign -d --entitlements - --xml "$APP" 2>/dev/null | grep -q 'get-task-allow' \
    || fail "the app was signed open to a debugger"

# What other people's Macs will ask of it: Apple silicon, and no newer a macOS than it says.
MINIMUM="$(plist "Print :LSMinimumSystemVersion")"
newer() { [ "$(printf '%s\n%s\n' "$1" "$2" | sort -t. -k1,1n -k2,2n -k3,3n | tail -1)" != "$2" ]; }
for file in "$APP/Contents/MacOS/bitspring-video" "$APP"/Contents/Frameworks/*.dylib; do
    lipo -archs "$file" | grep -qw arm64 || fail "not built for Apple silicon: $file"
    for target in $(xcrun vtool -show-build "$file" | awk '$1 == "minos" { print $2 }'); do
        ! newer "$target" "$MINIMUM" || fail "$file asks for macOS $target, and the app says $MINIMUM"
    done
done
ids() { xcrun dwarfdump --uuid "$1" | awk '{ print $2 }' | sort; }
[ "$(ids "$APP/Contents/MacOS/bitspring-video")" = "$(ids "$OUT/bitspring-video.dSYM")" ] \
    || fail "the debug symbols are not this executable's"

# The image: the app and a way to the Applications folder to drag it to.
image() {
    # Staged beside the result, on the disk the build is on.
    local stage="$OUT/staged"
    rm -rf "$stage"
    mkdir -p "$stage"
    ditto "$APP" "$stage/$NAME.app"
    ln -s /Applications "$stage/Applications"
    hdiutil create -quiet -ov -fs APFS -format ULFO -volname "$NAME" -srcfolder "$stage" "$1"
    rm -rf "$stage"
}

if [ $TEST = 1 ]; then
    image "$STEM-test.dmg"
    echo "Local test only: $STEM-test.dmg (not signed for other Macs, not notarized)"
    exit 0
fi

signature="$(codesign -dvv "$APP" 2>&1)"
grep -Fxq "Authority=$APP_IDENTITY" <<<"$signature" || fail "the app is not signed with the chosen Developer ID"
grep -q 'flags=.*runtime' <<<"$signature" || fail "the app was signed without the hardened runtime"

# Apple's check, twice: the app by itself, so that its ticket is in the app and it opens on a
# Mac that is offline, and then the image it is given out in.
notarize() {
    local answer
    answer="$(xcrun notarytool submit "$1" --keychain-profile "$PROFILE" --wait --output-format json)"
    [ "$(python3 -c 'import json,sys; print(json.load(sys.stdin).get("status"))' <<<"$answer")" = "Accepted" ] || {
        echo "$answer" >&2
        fail "Apple did not accept $1: see xcrun notarytool log <id> --keychain-profile $PROFILE"
    }
}
# Made in a folder of their own and moved to their names only when all of it holds: a release
# that stopped half way leaves nothing that looks like one, and can be run again.
WORK="$OUT/unfinished"
rm -rf "$WORK"
mkdir -p "$WORK"
ditto -c -k --keepParent "$APP" "$WORK/$NAME.zip"
notarize "$WORK/$NAME.zip"
rm -f "$WORK/$NAME.zip"
xcrun stapler staple "$APP"

FILE="${IMAGE##*/}"
image "$WORK/$FILE"
codesign --force --timestamp --sign "$APP_IDENTITY" ${KEYCHAIN[@]+"${KEYCHAIN[@]}"} "$WORK/$FILE"
notarize "$WORK/$FILE"
xcrun stapler staple "$WORK/$FILE"
xcrun stapler validate "$WORK/$FILE"
# As a Mac that has just downloaded them would judge them.
spctl --assess --type open --context context:primary-signature "$WORK/$FILE" || fail "Gatekeeper does not take the image"
spctl --assess --type execute "$APP" || fail "Gatekeeper does not take the app"

# Beside it: the source of the libraries in it (the LGPL asks for it with every copy), the
# symbols for crash reports, and the sums to check a download against.
scripts/build-libraries-macos.sh --sources "$WORK/${FILE%.dmg}-library-sources.tar"
ditto -c -k --keepParent "$OUT/bitspring-video.dSYM" "$WORK/${FILE%.dmg}.dSYM.zip"
(cd "$WORK" && shasum -a 256 "$FILE" "${FILE%.dmg}-library-sources.tar" > "${FILE%.dmg}.sha256")
mv "$WORK"/* "$OUT/"
rmdir "$WORK"

echo "Notarized: $IMAGE"
echo "Give out with it: $STEM-library-sources.tar and $STEM.sha256. Nothing has been published."

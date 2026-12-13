#!/bin/bash
# Build BitSpring Video for the Mac App Store: the app in the App Sandbox, signed for
# distribution, in an installer package ready for Transporter.
#
#   BSV_BUILD_NUMBER=7 BSV_PROVISIONING_PROFILE=~/Downloads/BitSpring_Video_Mac_App_Store.provisionprofile \
#     scripts/package-app-store.sh
#   scripts/package-app-store.sh --test     # the same app, signed for this Mac only, to try out
#
# It differs from the copy given out as a disk image (scripts/bundle-macos.sh) in this:
# - built with the "app-store" feature: no loopback stream of BitSpring Torrent;
# - sandboxed, with packaging/app-store/BitSpringVideo.entitlements;
# - CFBundleVersion is BSV_BUILD_NUMBER, which App Store Connect wants larger every upload;
# - the existing export declaration assumes exempt use. Review it for each release,
#   including the bundled libraries and authentication for home sharing.
#
# Signing needs, in this Mac's keychain, the certificates of the Apple Developer Program (Xcode >
# Settings > Accounts > Manage Certificates):
# - "Apple Distribution" for the app (not "Apple Development", which is for this Mac's own builds,
#   nor "Developer ID Application", which is for the disk image);
# - "Mac Installer Distribution" (once called "3rd Party Mac Developer Installer") for the package;
# and a Mac App Store distribution provisioning profile for app.bitspring.video, from
# developer.apple.com > Certificates, Identifiers & Profiles.
set -euo pipefail
cd "$(dirname "$0")/.."

TEST=0
case "$#:${1:-}" in
    0:) ;;
    1:--test) TEST=1 ;;
    *) echo "Usage: $0 [--test]" >&2; exit 2 ;;
esac
IDENTIFIER="app.bitspring.video"
# The Mac App Store version has a separate release cycle from the Cargo workspace.
VERSION="${BSV_MARKETING_VERSION:-1.0}"
ENTITLEMENTS="packaging/app-store/BitSpringVideo.entitlements"
LIBS_HOME="${BSV_MAC_LIBS_HOME:-$PWD/target/macos-libs}"
OUT="target/app-store"

fail() { echo "$*" >&2; exit 1; }

# The one signing identity in the keychain whose name begins with $1 (or the one named by $2).
identity() {
    local kind="$1" named="${2:-}" found
    if [ -n "$named" ]; then
        found="$named"
    else
        found="$(security find-identity -v ${3:+-p "$3"} ${BSV_SIGNING_KEYCHAIN:+"$BSV_SIGNING_KEYCHAIN"} | sed -n "s/.*\"\\($kind: .*\\)\"/\\1/p" | sort -u)"
        [ "$(printf '%s' "$found" | grep -c .)" -le 1 ] \
            || fail "more than one \"$kind\" certificate: name the one to use in ${4:-the environment}"$'\n'"$found"
    fi
    echo "$found"
}

if [ $TEST = 1 ]; then BSV_BUILD_NUMBER="${BSV_BUILD_NUMBER:-1}"; fi
[[ "$VERSION" =~ ^[0-9]+(\.[0-9]+){0,2}$ ]] \
    || fail "BSV_MARKETING_VERSION: use the numeric version in App Store Connect"
[[ "${BSV_BUILD_NUMBER:-}" =~ ^[1-9][0-9]{0,3}(\.[0-9]{1,2}){0,2}$ ]] \
    || fail "BSV_BUILD_NUMBER: use a positive build number greater than the last upload (for example 1 or 2)"

if [ $TEST = 0 ]; then
    APP_IDENTITY="$(identity "Apple Distribution" "${BSV_APP_IDENTITY:-}" codesigning BSV_APP_IDENTITY)"
    [ -n "$APP_IDENTITY" ] || fail "no \"Apple Distribution\" certificate in the keychain. Create one in Xcode > Settings > Accounts > Manage Certificates (it needs the Apple Developer Program); \"Apple Development\" signs builds for this Mac alone and the App Store refuses them."
    [[ "$APP_IDENTITY" == "Apple Distribution: "* ]] \
        || fail "\"$APP_IDENTITY\" is not an Apple Distribution certificate, which is the one the App Store takes"
    INSTALLER_IDENTITY="${BSV_INSTALLER_IDENTITY:-}"
    if [ -z "$INSTALLER_IDENTITY" ]; then
        INSTALLER_IDENTITY="$(identity "Mac Installer Distribution" "" "" BSV_INSTALLER_IDENTITY)"
        [ -n "$INSTALLER_IDENTITY" ] || INSTALLER_IDENTITY="$(identity "3rd Party Mac Developer Installer" "" "" BSV_INSTALLER_IDENTITY)"
    fi
    [ -n "$INSTALLER_IDENTITY" ] || fail "no \"Mac Installer Distribution\" certificate in the keychain, to sign the package: create one where the Apple Distribution one is made"

    PROFILE="${BSV_PROVISIONING_PROFILE:-}"
    [ -f "$PROFILE" ] || fail "BSV_PROVISIONING_PROFILE: the Mac App Store provisioning profile for $IDENTIFIER (developer.apple.com > Certificates, Identifiers & Profiles > Profiles)"
    PROFILE_PLIST="$(mktemp)"
    trap 'rm -f "$PROFILE_PLIST"' EXIT
    security cms -D -i "$PROFILE" >"$PROFILE_PLIST" 2>/dev/null || fail "$PROFILE is not a provisioning profile"
    read_profile() { /usr/libexec/PlistBuddy -c "Print :$1" "$PROFILE_PLIST" 2>/dev/null; }
    TEAM="$(read_profile 'TeamIdentifier:0')"
    [ "$(read_profile 'Entitlements:com.apple.application-identifier')" = "$TEAM.$IDENTIFIER" ] \
        || fail "the profile is for $(read_profile 'Entitlements:com.apple.application-identifier'), not $TEAM.$IDENTIFIER"
    # A development profile names the Macs it runs on; a distribution one does not.
    ! read_profile 'ProvisionedDevices' >/dev/null || fail "the profile is a development one (it lists Macs); the App Store wants a Mac App Store distribution profile"
    [ "$(read_profile 'ProvisionsAllDevices')" != "true" ] || fail "use a Mac App Store profile, not a Developer ID profile"
    read_profile 'Platform' | grep -Eq '^[[:space:]]*(OSX|macOS)$' || fail "the profile does not include macOS"
    [ "$(read_profile 'Entitlements:com.apple.security.get-task-allow')" != "true" ] || fail "the profile lets a debugger in: it is not a distribution profile"
    # The certificates must be the profile's, and of its team: App Store Connect refuses an app
    # signed by any other, however good the signature.
    [[ "$APP_IDENTITY" == *"($TEAM)" ]] || fail "\"$APP_IDENTITY\" is not of the profile's team ($TEAM)"
    [[ "$INSTALLER_IDENTITY" == "Mac Installer Distribution: "*"($TEAM)" || "$INSTALLER_IDENTITY" == "3rd Party Mac Developer Installer: "*"($TEAM)" ]] \
        || fail "\"$INSTALLER_IDENTITY\" is not a Mac Installer Distribution certificate of team $TEAM"
    APP_SHA1="$(security find-identity -v -p codesigning ${BSV_SIGNING_KEYCHAIN:+"$BSV_SIGNING_KEYCHAIN"} | awk -v name="\"$APP_IDENTITY\"" 'index($0, name) {print $2; exit}')"
    in_profile=0
    for ((i = 0; ; i++)); do
        cert="$(plutil -extract "DeveloperCertificates.$i" raw -o - "$PROFILE_PLIST" 2>/dev/null)" || break
        [ "$(printf '%s' "$cert" | base64 -D | shasum -a 1 | cut -d' ' -f1 | tr a-f A-F)" = "$APP_SHA1" ] && in_profile=1
    done
    [ $in_profile = 1 ] || fail "the profile was not made for the certificate \"$APP_IDENTITY\": make it again with that certificate chosen"
    EXPIRES="$(plutil -extract ExpirationDate raw -o - "$PROFILE_PLIST" 2>/dev/null || true)"
    [ "$(date -j -u -f '%Y-%m-%dT%H:%M:%SZ' "$EXPIRES" +%s 2>/dev/null || echo 0)" -gt "$(date +%s)" ] \
        || fail "the profile ran out on $EXPIRES (or its date could not be read)"
fi

# The app, built from our own libraries only: a sandboxed app given out with Homebrew's would
# carry their GPL and their newer macOS.
BSV_MAC_LIBS="$(cd "$LIBS_HOME/prefix" 2>/dev/null && pwd -P)" \
    || fail "no libraries in $LIBS_HOME/prefix: run scripts/build-libraries-macos.sh first"
export BSV_MAC_LIBS BSV_CARGO_FEATURES=app-store
export CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_PROFILE_RELEASE_SPLIT_DEBUGINFO=packed
scripts/bundle-macos.sh

NAME="BitSpring Video"
PACKAGE="$OUT/BitSpring-Video-$VERSION-$BSV_BUILD_NUMBER.pkg"
if [ $TEST = 0 ] && [ -e "$PACKAGE" ]; then
    fail "already packaged: $PACKAGE. Keep it and use a new build number."
fi
mkdir -p "$OUT"
APP="$OUT/$NAME.app"
# A local smoke test must not delete a previously signed installer.
rm -rf "$APP" "$OUT/bitspring-video.dSYM"
ditto "target/bundle/$NAME.app" "$APP"
ditto target/release/bitspring-video.dSYM "$OUT/bitspring-video.dSYM"
for folder in packaging/app-store/*.lproj; do
    ditto "$folder" "$APP/Contents/Resources/${folder##*/}"
done
python3 scripts/store-licenses.py "$APP/Contents/Resources/Licenses.txt"

PLIST="$APP/Contents/Info.plist"
plist() { /usr/libexec/PlistBuddy -c "$1" "$PLIST"; }
plist "Set :CFBundleShortVersionString $VERSION"
plist "Set :CFBundleVersion $BSV_BUILD_NUMBER"
plist "Add :CFBundleDevelopmentRegion string en"
plist "Add :NSHumanReadableCopyright string Copyright © 2026 Oleksandr Hurov"
plist "Add :DTPlatformName string macosx"
plist "Add :DTSDKName string macosx$(xcrun --sdk macosx --show-sdk-version)"
plist "Add :DTSDKBuild string $(xcrun --sdk macosx --show-sdk-build-version)"
plist "Add :DTXcodeBuild string $(xcodebuild -version | awk '/Build version/ {print $3}')"
plist "Add :ITSAppUsesNonExemptEncryption bool false"

SIGNING_ENTITLEMENTS="$(mktemp)"
cp "$ENTITLEMENTS" "$SIGNING_ENTITLEMENTS"
if [ $TEST = 0 ]; then
    # The installed app belongs to root. Every user must be able to verify it.
    install -m 0644 "$PROFILE" "$APP/Contents/embedded.provisionprofile"
    # What the profile grants the app by name: the same as Xcode adds.
    /usr/libexec/PlistBuddy -c "Add :com.apple.application-identifier string $TEAM.$IDENTIFIER" "$SIGNING_ENTITLEMENTS"
    /usr/libexec/PlistBuddy -c "Add :com.apple.developer.team-identifier string $TEAM" "$SIGNING_ENTITLEMENTS"
    SIGN=(codesign --force --timestamp --options runtime --sign "$APP_IDENTITY")
    if [ -n "${BSV_SIGNING_KEYCHAIN:-}" ]; then
        SIGN+=(--keychain "$BSV_SIGNING_KEYCHAIN")
    fi
elif [ -n "${BSV_TEST_IDENTITY:-}" ]; then
    [[ "$BSV_TEST_IDENTITY" == "Apple Development: "* ]] || fail "BSV_TEST_IDENTITY must name an Apple Development identity"
    SIGN=(codesign --force --options runtime --sign "$BSV_TEST_IDENTITY")
else
    # Ad hoc signatures have no Team ID. Library validation needs a real team
    # on the executable and every dylib. Never relax it for distribution.
    SIGN=(codesign --force --sign -)
fi

# The libraries first, each signed by itself, then the app around them with its entitlements.
find "$APP/Contents/Frameworks" -name '*.dylib' -print0 | xargs -0 "${SIGN[@]}"
"${SIGN[@]}" --entitlements "$SIGNING_ENTITLEMENTS" "$APP"
rm -f "$SIGNING_ENTITLEMENTS"

codesign --verify --deep --strict "$APP"
signed="$(codesign -d --entitlements - --xml "$APP" 2>/dev/null)"
grep -q '<key>com.apple.security.app-sandbox</key><true/>' <<<"$signed" || fail "the app was signed without its sandbox"
! grep -q 'get-task-allow' <<<"$signed" || fail "the app was signed open to a debugger"

if [ $TEST = 1 ]; then
    python3 scripts/check-store-app.py "$APP"
    echo "Local test only: $APP (sandboxed, not signed for distribution)"
    exit 0
fi

# Signed by someone, for distribution: what the App Store will see.
python3 scripts/check-store-app.py "$APP" --team "$TEAM"
signature="$(codesign -dvv "$APP" 2>&1)"
grep -Fxq "Authority=$APP_IDENTITY" <<<"$signature" || fail "the app is not signed with the selected Apple Distribution identity"
productbuild --component "$APP" /Applications --sign "$INSTALLER_IDENTITY" ${BSV_SIGNING_KEYCHAIN:+--keychain "$BSV_SIGNING_KEYCHAIN"} "$PACKAGE"
pkgutil --check-signature "$PACKAGE" >/dev/null || fail "the package's signature does not hold"
ditto -c -k --keepParent "$OUT/bitspring-video.dSYM" "${PACKAGE%.pkg}.dSYM.zip"

echo "Signed locally: $PACKAGE"
echo "Validate with Apple before submitting for review. Nothing has been uploaded."

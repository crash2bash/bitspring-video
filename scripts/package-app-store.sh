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
# - it says it uses no encryption but the system's (ITSAppUsesNonExemptEncryption), which spares
#   the export question on every upload: the player has no TLS of its own, and the keyed sums it
#   shares with a television are authentication, which is exempt.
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
[ "${1:-}" = "--test" ] && TEST=1
IDENTIFIER="app.bitspring.video"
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
        found="$(security find-identity -v ${3:+-p "$3"} | sed -n "s/.*\"\\($kind: .*\\)\"/\\1/p" | sort -u)"
        [ "$(printf '%s' "$found" | grep -c .)" -le 1 ] \
            || fail "more than one \"$kind\" certificate: name the one to use in ${4:-the environment}"$'\n'"$found"
    fi
    echo "$found"
}

if [ $TEST = 0 ]; then
    [[ "${BSV_BUILD_NUMBER:-}" =~ ^[0-9]+(\.[0-9]+){0,2}$ ]] \
        || fail "BSV_BUILD_NUMBER: the build's number, larger than the last one sent to App Store Connect (1, 2, 3 …)"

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
    [ "$(read_profile 'Entitlements:com.apple.security.get-task-allow')" != "true" ] || fail "the profile lets a debugger in: it is not a distribution profile"
    # As written in the profile, in UTC: not as PlistBuddy shows it, in a zone date cannot read.
    # The certificates must be the profile's, and of its team: App Store Connect refuses an app
    # signed by any other, however good the signature.
    [[ "$APP_IDENTITY" == *"($TEAM)" ]] || fail "\"$APP_IDENTITY\" is not of the profile's team ($TEAM)"
    [[ "$INSTALLER_IDENTITY" == "Mac Installer Distribution: "*"($TEAM)" || "$INSTALLER_IDENTITY" == "3rd Party Mac Developer Installer: "*"($TEAM)" ]] \
        || fail "\"$INSTALLER_IDENTITY\" is not a Mac Installer Distribution certificate of team $TEAM"
    APP_SHA1="$(security find-identity -v -p codesigning | awk -v name="\"$APP_IDENTITY\"" 'index($0, name) {print $2; exit}')"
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
scripts/bundle-macos.sh

NAME="BitSpring Video"
VERSION="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "target/bundle/$NAME.app/Contents/Info.plist")"
rm -rf "$OUT"
mkdir -p "$OUT"
APP="$OUT/$NAME.app"
ditto "target/bundle/$NAME.app" "$APP"

PLIST="$APP/Contents/Info.plist"
plist() { /usr/libexec/PlistBuddy -c "$1" "$PLIST"; }
plist "Set :CFBundleVersion ${BSV_BUILD_NUMBER:-1}"
plist "Add :ITSAppUsesNonExemptEncryption bool false"

SIGNING_ENTITLEMENTS="$(mktemp)"
cp "$ENTITLEMENTS" "$SIGNING_ENTITLEMENTS"
if [ $TEST = 0 ]; then
    cp "$PROFILE" "$APP/Contents/embedded.provisionprofile"
    # What the profile grants the app by name: the same as Xcode adds.
    /usr/libexec/PlistBuddy -c "Add :com.apple.application-identifier string $TEAM.$IDENTIFIER" "$SIGNING_ENTITLEMENTS"
    /usr/libexec/PlistBuddy -c "Add :com.apple.developer.team-identifier string $TEAM" "$SIGNING_ENTITLEMENTS"
    SIGN=(codesign --force --timestamp --options runtime --sign "$APP_IDENTITY")
else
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
    echo "Built for this Mac only: $APP (sandboxed; signed ad hoc, which the App Store does not take)"
    exit 0
fi

# Signed by someone, for distribution: what the App Store will see.
codesign -dvv "$APP" 2>&1 | grep -q "^Authority=Apple Distribution: " || fail "the app is not signed with Apple Distribution"
PACKAGE="$OUT/BitSpring-Video-$VERSION-$BSV_BUILD_NUMBER.pkg"
productbuild --component "$APP" /Applications --sign "$INSTALLER_IDENTITY" "$PACKAGE"
pkgutil --check-signature "$PACKAGE" >/dev/null || fail "the package's signature does not hold"

echo "Ready for App Store Connect: $PACKAGE"
echo "Send it with Transporter (from the App Store), signed in with the account of the Developer Program."

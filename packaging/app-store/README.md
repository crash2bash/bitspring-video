# BitSpring Video for the Mac App Store

The store build targets Apple silicon and macOS 26 or later. The bundle ID is
`app.bitspring.video`. The store package uses `BSV_MARKETING_VERSION` (default
`1.0`) independently of the workspace version. Match the version record in
App Store Connect. Check the upload history before choosing a build number.

## Rehearse locally

Use a release Xcode on an Apple silicon Mac. Install the Mac build prerequisites
in the [project guide](../../README.md), then run from the repository root.

```sh
scripts/build-libraries-macos.sh
scripts/package-app-store.sh --test
```

For a closer rehearsal, set `BSV_TEST_IDENTITY` to the full Apple Development
identity from `security find-identity -v -p codesigning` before running the test.
This enables Hardened Runtime and library validation. The fallback ad hoc build
lacks a Team ID and runs without Hardened Runtime. Neither test can be uploaded.
The output is `target/app-store/BitSpring Video.app` and its matching dSYM.
Keep the symbols for crash reports. The build also refreshes target/bundle.

The store feature excludes loopback download streams. The app uses the App Sandbox
and remembers security-scoped bookmarks for approved folders and the last 200 opened
files. If the user declines a folder prompt, the selected video still plays.
A playlist can only open files the sandbox can access. Remounting a shared disk may
require restarting the player before it appears on a TV. The disk image build has
separate preferences.

Run tests after building the libraries. The optional HEVC test needs a local clip
created with testdata/make-clips.sh.

```sh
export BSV_MAC_LIBS="$PWD/target/macos-libs/prefix"
export DYLD_LIBRARY_PATH="$BSV_MAC_LIBS/lib"
export BSV_GLANCE_FILE="$PWD/testdata/tracks-hdr10.mkv"
cargo test --locked --workspace --features bitspring-video/app-store -- --include-ignored
cargo clippy --locked --workspace --all-targets --features bitspring-video/app-store -- -D warnings
```

Before release, test the signed build under a fresh macOS account. Open a file
from Finder, decline a folder prompt, then allow a different folder. Restart and
check access, resume, playlists, subtitles and saving a frame. Check the application
menu for the offline privacy policy and licences. Try TV pairing, rejection and
revocation. Check HDR and SDR, switching displays, pause and seek, 4K60 and a
long film. Verify the minimum supported OS separately.

## Sign for distribution

1. Register the explicit Mac App ID above with the Apple Developer Program. Create
   the macOS record in App Store Connect if needed. Confirm the name, SKU, primary
   language and next build number with the account owner.
2. Install [Apple Distribution and Mac Installer Distribution identities](https://developer.apple.com/help/account/certificates/certificates-overview/)
   with their private keys in this Mac's keychain, both from the same team.
3. Create the [Mac App Store Connect profile](https://developer.apple.com/help/account/provisioning-profiles/create-an-app-store-provisioning-profile/)
   for that App ID and Apple Distribution certificate. Keep it outside the repository.
4. Set BSV_BUILD_NUMBER and BSV_PROVISIONING_PROFILE in the shell. When the keychain
   has several identities, also set BSV_APP_IDENTITY and BSV_INSTALLER_IDENTITY to
   the exact certificate names. For a separate signing keychain, set
   `BSV_SIGNING_KEYCHAIN` to its absolute path and unlock it before running the
   script. This lets the packaging tools use it without changing the default
   keychain search list. Run the following from a clean, committed release tree.

```sh
scripts/package-app-store.sh
```

The script checks the profile, builds with the pinned dependencies, signs each
library and the app, checks the entitlements, deployment target, symbols, localizations
and linked libraries, then runs productbuild and pkgutil. The output is
`target/app-store/BitSpring-Video-<version>-<build>.pkg`. Keep the matching
symbols and source archives with the build. A successful local check does not imply
acceptance by Apple. Validate with Transporter, then upload only when authorized.
TestFlight and App Review are separate steps. Choose manual release if the owner wants
to control the launch date.

## Localization checks

Run `python3 scripts/check-localizations.py` from the repository root to compare
Swift messages and placeholders with every Interface.json file. Run it again with
the path to the built Contents/Resources to check the shipped files. The packaging
check also validates each InfoPlist.strings and offline privacy policy.
After packaging, run `scripts/test-macos-menu.sh` to test the File menu, Command-O
and the offline policy for every language. Use `BSV_LANG=ar`, `BSV_LANG=de` or another supported tag to inspect the interface
without changing macOS preferences. System dialogs still follow macOS settings.

## App Store Connect

- Use the 24 localized listings in [metadata](metadata) and the private
  review instructions from [review-notes.txt](metadata/review-notes.txt). Provide a
  working reviewer phone and email privately in App Store Connect.
- Suggested categories are Photo & Video and Entertainment. Confirm price and
  availability, answer the age-rating questionnaire and complete any applicable
  business, tax and trader declarations. No price or rating is assumed in the copy.
- Use https://video.bitspring.app/ with /privacy/ and /support/ for English. For
  other locales, prefix all three paths with the lowercase app language tag such as
  /ru/, /pt-br/ or /zh-hant/. Check these
  pages anonymously before each submission. The published privacy page
  should include the retention, removal and unencrypted sharing details from
  [English](en.lproj/Privacy.txt) and [Russian](ru.lproj/Privacy.txt).
  Provide an actual support contact and a way to report private issues. Keep the
  policy accessible from the app as required by [guideline 5.1.1](https://developer.apple.com/app-store/review/guidelines/#privacy).
- Proposed privacy answer is Data Not Collected. Confirm against the shipped code,
  including dependencies and the optional local network feature, using
  [Apple's definitions](https://developer.apple.com/app-store/app-privacy-details/).
  The app has no developer account service or analytics. Device pairing and playback
  operate on the user's network. The [required reason APIs page](https://developer.apple.com/documentation/bundleresources/describing-use-of-required-reason-api)
  lists the relevant platforms separately from this native macOS target.
- Review [export compliance](https://developer.apple.com/help/app-store-connect/manage-app-information/overview-of-export-compliance/)
  for the app and its dependencies before upload. The current declaration is
  ITSAppUsesNonExemptEncryption = NO. TV pairing uses keyed hashes, media transfers
  are unencrypted, and the bundled FFmpeg build disables TLS. Verify the exemption
  and any reporting obligations for the selected territories.
- Review the agreement with the publisher. [Apple's standard EULA](https://www.apple.com/legal/internet-services/itunes/dev/stdeula/)
  section a includes an open-source exception. The existing [custom draft](EULA.txt)
  is incomplete. Do not submit it unchanged. Confirm the publisher, address, phone,
  email and [all minimum terms](https://www.apple.com/legal/internet-services/itunes/dev/minterms/).
  Confirm redistribution rights and any codec licensing requirements separately.
- Use actual [Mac screenshots](https://developer.apple.com/help/app-store-connect/reference/app-information/screenshot-specifications/)
  at 2560×1600 with no alpha. Use the first five original demo clips, starting with
  Orbit in HDR10. Leave the TV scene out until the companion app is publicly available.

## Source release

From the exact revision used for the upload, with VERSION and BUILD set to its
marketing and build numbers, create the public source attachments.

```sh
stem="BitSpring-Video-${VERSION}-${BUILD}"
COPYFILE_DISABLE=1 scripts/build-libraries-macos.sh --sources "$stem-libraries.tar"
git archive --format=tar.gz --prefix="$stem/" -o "$stem-player.tar.gz" HEAD
shasum -a 256 "$stem-libraries.tar" "$stem-player.tar.gz"
```

Publish both archives alongside the matching [GitHub release](https://github.com/crash2bash/bitspring-video/releases)
before public distribution. The first includes the upstream archives and build scripts
for the libraries built from source. The second includes the player, package scripts,
Rust lockfile and licences. MoltenVK comes from Homebrew. Keep signing assets, dSYM
files, private contact details and test packages out of the public attachments.

# BitSpring Video in the Mac App Store

What it takes to send the Mac app to the App Store, and what to answer there. The copy given out
as a disk image (`scripts/bundle-macos.sh`) is unaffected by any of it.

## The build

```
scripts/build-libraries-macos.sh                 # once, and after the script changes
scripts/package-app-store.sh --test              # sandboxed, signed for this Mac only: to try out
BSV_BUILD_NUMBER=1 BSV_PROVISIONING_PROFILE=<file> scripts/package-app-store.sh
```

The last one makes `target/app-store/BitSpring-Video-<version>-<build>.pkg`. Send it with
Transporter (free, from the App Store), signed in with the Developer Program's account.
`BSV_BUILD_NUMBER` is the build's number (`CFBundleVersion`), and App Store Connect wants a
larger one with every upload, even of the same version.

The App Store build differs from the disk image's in this:

- **The App Sandbox** (`BitSpringVideo.entitlements`): files the person opens; folders they allow,
  remembered (`crates/player/macos/Access.swift`); Pictures, for saved frames; the network, for
  the television.
- **No loopback stream** of BitSpring Torrent (cargo feature `app-store`): guideline 5.2.3 does not
  take apps that play torrents' downloads.
- **`ITSAppUsesNonExemptEncryption` = NO.** The player has no TLS of its own. The keyed sums it
  shares with a television are authentication, which export rules exempt.

### In the sandbox

The sandbox lets the app see the files the person opens, and not the folder they are in. The
player looks there for subtitles, other sound tracks and the next episodes. So the first time a
video is opened from a folder it cannot see, it asks for that folder once, in an Open panel. A
folder above it, a whole disk say, covers everything inside. The answer is kept:

- **a yes** as a bookmark, opened again at every start;
- **a no** so as not to ask about that folder again.

Each file opened is kept as a bookmark too (the last 200), so that "Played lately" and resuming
work after a restart. Folders shared with the television are bookmarked when they are chosen.

Known limits, in the App Store's build only:

- **Playlists:** a playlist naming videos outside the folders allowed plays only those it can see.
- **Old shared folders:** folders shared before the sandbox (in the disk image's settings) are not
  carried over. The App Store's copy keeps its settings in its own container.
- **A shared disk plugged in while the app runs:** the sandbox's access to it comes back when the
  disk is mounted, but the television sees the folder only after the next start. The disk image's
  copy has the same gap.

## Before the first upload

1. **The Apple Developer Program**, for the account (paid, yearly).
2. **Certificates,** in Xcode > Settings > Accounts > Manage Certificates > +:
   - **Apple Distribution**, to sign the app. The keychain here has only "Apple Development",
     which signs builds for this Mac alone; the script refuses it.
   - **Mac Installer Distribution**, to sign the package.
   - (**Developer ID Application**, for the disk image, is not used here.)
3. **An App ID** for `app.bitspring.video`, at developer.apple.com > Certificates, Identifiers &
   Profiles > Identifiers. It needs no capabilities beyond what every Mac app has.
4. **A provisioning profile** of type "Mac App Store Connect" for that App ID, with the Apple
   Distribution certificate. Download it, and name it in `BSV_PROVISIONING_PROFILE`.
5. **A new app in App Store Connect:** platform macOS, bundle ID `app.bitspring.video`, SKU of
   your choosing.

## What to answer in App Store Connect

- **Category:** Photo & Video. Secondary: Entertainment.
- **Price:** free.
- **Age rating:** 4+. No content of its own; it plays the person's files.
- **App Privacy:** Data Not Collected. Nothing is sent to the developer or anyone else. The
  television sharing stays on the home network, between the person's own devices.
- **Export compliance:** answered by `ITSAppUsesNonExemptEncryption` in the app; nothing to fill in.
- **Licence agreement:** a custom one, the text of `EULA.txt`. Apple's standard EULA forbids
  modifying and reverse engineering the app. The LGPL, under which FFmpeg, libplacebo and FriBidi
  are given, requires both to be allowed. App Information > License Agreement > Edit.
- **Sources:** each version's corresponding source must be published before it goes on sale:
  `scripts/build-libraries-macos.sh --sources BitSpring-Video-<version>-sources.tar`, attached to
  the GitHub release, which `EULA.txt` points to.
- **Notes for review:**

  > BitSpring Video plays video files the user opens: with the Open… button in the empty
  > window, Finder's "Open With", or by dragging them onto the window. No account or sign-in is
  > needed, and nothing is collected.
  >
  > The first time a video is opened from a folder, the app asks to see that folder. It looks
  > there for the video's subtitle files, other audio tracks and the next episodes. Choosing a
  > parent folder covers everything inside it. Declining still plays the video.
  >
  > The television button at the top of the window ("Films for the television") shares
  > folders the user chooses with BitSpring Video on an Android TV on the same home network. That is what the local network permission and the network
  > entitlements are for. It works only between the user's own devices, after the TV is let in
  > on the Mac once.
  >
  > Any .mp4 or .mkv file will do for a test. HDR10 files show as HDR on an HDR display.

## The store's texts

**Name:** BitSpring Video. **Subtitle** (30 characters at most): "HDR video, shown as graded".

**Keywords** (100 characters at most):
`video player,HDR,HDR10,HLG,4K,mkv,subtitles,film,movie,player,AV1,HEVC,television,frame rate`

**Description:**

> A video player built around one thing: showing HDR the way it was graded, on the display
> that is actually connected.
>
> BitSpring Video reads what your display can do, and what the film says about itself:
> HDR10's mastering data, HDR10+ and HLG. It maps one to the other with the renderer behind
> the best players. HDR stays HDR where the display takes it, and is mapped down with care
> where it does not. SDR stays SDR.
>
> • 4K HEVC, H.264, AV1 and VP9 on the Mac's video decoder, and nearly any other format
> • Sound in every common codec, on the output you choose, at the film's own rate
> • The display run at a multiple of the film's frame rate, where you ask for it, so that
>   24-frame film moves evenly
> • Styled subtitles in their own fonts, subtitle and sound files found beside the video
> • The next episode, the opening and credits skipped, playback resumed where you left off
> • Films from your Mac on BitSpring Video for Android TV, over your home network
>
> Free and open source: https://github.com/crash2bash/bitspring-video

**Описание (Russian):**

> Видеоплеер, построенный вокруг одного: показать HDR так, как его выставили при мастеринге, —
> на том дисплее, который подключён.
>
> BitSpring Video читает, что умеет ваш дисплей и что фильм говорит о себе (данные мастеринга
> HDR10, HDR10+, HLG), и сопоставляет одно с другим. HDR остаётся HDR там, где дисплей его
> принимает, и бережно сводится к SDR там, где нет. SDR остаётся SDR.
>
> • 4K HEVC, H.264, AV1 и VP9 на видеодекодере Mac, и почти любой другой формат
> • Звук в любом распространённом кодеке, на выбранный выход, с родной частотой фильма
> • Частота дисплея под частоту кадров фильма, если попросить: 24 кадра идут ровно
> • Стилизованные субтитры своими шрифтами; субтитры и звук рядом с видео находятся сами
> • Следующая серия, пропуск заставки и титров, продолжение с того же места
> • Фильмы с Mac на BitSpring Video для Android TV по домашней сети
>
> Бесплатный, с открытым кодом: https://github.com/crash2bash/bitspring-video

Dolby Vision is left out of the store's texts on purpose. Dolby's name in an app's description
needs Dolby's licence (guideline 5.2.1), and the player does not hold one.

**Screenshots:** 16:10, at one of 1280×800, 1440×900, 2560×1600 or 2880×1800. Take them of a
film the project owns, or one whose licence allows it. A frame of someone else's film is not
the project's to show.

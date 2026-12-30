<p align="center">
  <img src="assets/icon/icon.png" width="96" height="96" alt="">
</p>
<h1 align="center">BitSpring Video</h1>
<p align="center">
  <strong>A video player that matches HDR to your display.</strong><br>
  Play local files on your Mac and see exactly how the player handles the highlights.
</p>
<p align="center">
  <a href="https://video.bitspring.app/">Website</a> ·
  <a href="https://play.google.com/store/apps/details?id=app.bitspring.video">Android TV on Google Play</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="https://video.bitspring.app/support/">Support</a> ·
  <a href="REFERENCE.md">Reference</a> ·
  <a href="README.ru.md" lang="ru">Русский</a>
</p>

![Sunrise over Earth in BitSpring Video. The signal panel shows a 1,000-nit HDR10 video within the display’s reported 1,317-nit range.](assets/readme/Poster-en.jpg)

<p align="center">
  <a href="assets/readme/Orbit.mp4"><strong>Try Orbit in HDR10</strong></a> · 4K HEVC · 24 fps · 8 seconds · 1.1 MiB<br>
  <sub>The screenshot is SDR. Open the original clip in BitSpring Video to check HDR on your display.</sub>
</p>

## Quick start

**Android TV 9 or later:** install the player from [Google Play](https://play.google.com/store/apps/details?id=app.bitspring.video).

**Mac:** build from source on **Apple silicon with macOS 26 or later**. Install Xcode Command Line Tools, Homebrew and a current stable Rust toolchain, then run these commands from the repository root.

```sh
brew install ffmpeg dav1d libplacebo libass molten-vk vulkan-loader pkgconf ncnn
cargo build --locked --release -p bitspring-video
./target/release/bitspring-video assets/readme/Orbit.mp4
```

For a Finder app, run `scripts/bundle-macos.sh` and open `target/bundle/BitSpring Video.app`. Drop a movie onto the window or press <kbd>⌘</kbd> + <kbd>O</kbd>. Homebrew builds are for local use. See the [Mac build guide](REFERENCE.md#building-mac) for optional dependencies and redistribution.

## Is your display getting HDR?

Press <kbd>I</kbd> during playback. The **signal panel** compares the video's brightness range with the display's reported range and shows the selected output. **Brass** means the picture fits or passes through. **Violet** means the player adapts it.

*Orbit* reports a peak of **1,000 nits**. The monitor above reports **1,317 nits**, so the highlights fit. On a dimmer display, Auto maps them into the available range. With HDR off, the same file plays in SDR. On an external Mac display, check **System Settings → Displays → High Dynamic Range**.

| Output mode | What the player requests |
| --- | --- |
| **Auto** | Fit HDR10 or HLG to the active display. Keep SDR in SDR. |
| **Source range** | Pass the source range and transfer function through to the system. |
| **SDR** | Convert HDR to SDR even when HDR output is available. |

The OS and panel determine actual brightness. On Mac, [Dolby Vision metadata](REFERENCE.md#dolby-vision-on-mac) can guide HDR10 rendering. The Mac player does not switch a TV into Dolby Vision mode.

## While you watch

<p align="center">
  <a href="assets/readme/subtitles-en.jpg"><img src="assets/readme/subtitles-en.jpg" width="49%" alt="Aurora with Russian subtitles above the picture and English below"></a>
  <a href="assets/readme/picture-en.jpg"><img src="assets/readme/picture-en.jpg" width="49%" alt="Spiral with the picture settings open for live adjustments"></a>
</p>

- **Follow two languages.** Show one subtitle track above the picture and another below. Set subtitle brightness separately in HDR.
- **Tune the picture.** Preview adjustments while paused, upscale smaller videos and optionally match the display refresh rate to the film in full screen.
- **Hear the dialogue.** Boost speech in surround downmixes or turn on Night sound to soften loud passages.
- **Pick up a series.** Resume with your chosen tracks, preview frames as you seek and skip openings detected from chapters or repeated audio.

Play MKV, MP4, MOV and WebM files without an account. VideoToolbox handles supported HEVC, H.264, AV1 and VP9 streams on compatible hardware. FFmpeg provides software decoding.

[Keyboard shortcuts and CLI](REFERENCE.md#running) · [TV sharing](REFERENCE.md#films-from-the-computer-on-the-television) · [Privacy](https://video.bitspring.app/privacy/)

## Platform status

| Build | What has been tested |
| --- | --- |
| [macOS](REFERENCE.md#building-mac) | Primary platform. Native SwiftUI interface in 24 languages, 10-bit HDR output and HDR-to-SDR tone mapping. |
| [Windows](REFERENCE.md#building-windows) | WinUI 3 and Direct3D 11. HDR, hardware decoding and RTX Video tried on one machine (RTX 5080, HDR10 display). Audio still needs testing on physical hardware. |
| [Android TV](REFERENCE.md#building-android-tv) | Released on [Google Play](https://play.google.com/store/apps/details?id=app.bitspring.video), in English and Russian. Dolby Vision profile 8.1 tested on Shield TV Pro. The device handles video output and tone mapping. |

## Contributing

Start with the [source map](REFERENCE.md#layout). The shared Rust core separates [display decisions](crates/display), [decoding and rendering](crates/engine), [audio timing](crates/audio) and [playback](crates/player). Run the display tests with `cargo test --locked -p bsv-display`.

For a playback problem, [open an issue](https://github.com/crash2bash/bitspring-video/issues) with your OS, display model, HDR setting and steps to reproduce. On Mac, these commands show the display capabilities and the player's decision for a file.

```sh
./target/release/bitspring-video --displays
./target/release/bitspring-video --info assets/readme/Orbit.mp4
```

Remove private paths and identifiers before sharing logs. For rendering changes, include the source format and observed output before and after the change.

BitSpring Video is licensed under the [GNU General Public License, version 3 only](LICENSE). Versions already distributed under MIT may still be used under those terms; [NOTICE](NOTICE) keeps the original copyright and licence notices. Libraries by others keep their own licences: [Third-party credits](https://video.bitspring.app/credits/)

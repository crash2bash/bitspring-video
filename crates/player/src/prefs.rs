//! What the user has chosen, kept between runs in a small JSON file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use bsv_display::expand::AutoHdr;
use bsv_display::policy::HdrMode;
use bsv_engine::{Interpolation, Quality, Upscaler};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Preferences {
    /// Who fits HDR to the screen: "auto" (the player), "passthrough" (the display), "sdr".
    pub hdr_mode: String,
    /// SDR shown as HDR on a display that is in HDR, its highlights raised and nothing else
    /// changed: "off", or how far they are taken, "subtle", "standard", "vivid". On Windows
    /// also "rtx": made HDR by NVIDIA's driver.
    pub auto_hdr: String,
    /// The display's peak in cd/m² as the user set it; `None` to believe the display.
    pub display_peak: Option<f32>,
    /// "high", "balanced", "fast".
    pub quality: String,
    /// "off", "faithful", "restoring": a neural network doubles a picture smaller than the
    /// window before it is fitted there; the second also takes away what compression left.
    /// On Windows also "rtx": enlarged by the network in NVIDIA's driver.
    /// See [`Preferences::UPSCALING`] for what it is until chosen.
    pub upscaling: String,
    /// "off", "smooth", "fast", "neural". "smooth": every refresh of the display between two
    /// pictures shows the picture of its own moment, drawn from the movement between the
    /// two. "fast", "neural": a frame is made between every two of a video at up to 30
    /// pictures a second, by the system or by a neural network.
    pub interpolation: String,
    /// For "smooth": how far the pictures drawn between two follow the movement, 1 all
    /// the way (as fluid as the display allows), 0 not at all (the film's own cadence).
    pub smoothness: f32,
    pub hardware_decoding: bool,
    /// In full screen, the display is run at a whole multiple of the film's frame rate
    /// where it has one, and put back afterwards (the Mac).
    pub match_refresh: bool,
    /// For a file that is both Dolby Vision and a plain signal (HDR10 for profile 8.1): play
    /// the Dolby Vision version. `false`: play the plain one.
    pub dolby_vision: bool,
    /// Subtitle text size, 1.0 as styled.
    pub subtitle_scale: f32,
    /// How bright subtitle white is, cd/m².
    pub subtitle_nits: f32,
    /// Plain text subtitles (without styling of their own): "white" or "yellow", on an
    /// "outline" or a "box".
    pub subtitle_color: String,
    pub subtitle_background: String,
    /// How far above the bottom subtitles stand, in percent of the picture's height.
    pub subtitle_height: f32,
    /// Below a picture narrower than the window's shape, text goes into the black bar.
    pub subtitle_in_bars: bool,
    /// The picture's brightness, contrast and saturation, each from -100 to 100, 0 as made.
    pub picture_brightness: f32,
    pub picture_contrast: f32,
    pub picture_saturation: f32,
    /// ISO 639 code of the language to show subtitles in; empty for forced subtitles only.
    pub subtitle_language: String,
    /// ISO 639 code of the language to play sound in; empty for the file's own choice.
    pub audio_language: String,
    /// Milliseconds to hold the picture back, for a TV or receiver that delays sound.
    pub audio_delay_ms: f32,
    /// 0.0 to 1.0.
    pub volume: f32,
    /// When an episode ends, the next one in its folder starts by itself, and a playlist
    /// goes on to its next file.
    pub auto_next: bool,
    /// Loud passages brought down towards the speech, for listening late or quietly.
    pub night_mode: bool,
    /// The sound output to play through, by the id the system gives it; empty for the one
    /// the system itself uses (and follows when that changes).
    pub sound_device: String,
    /// Its name when it was chosen, to show while it is not connected.
    pub sound_device_name: String,
    /// Every file played at about the same loudness: quiet ones louder, loud ones quieter.
    pub level_loudness: bool,
    /// When 5.1 is folded down to stereo, the voices (the centre) louder and the rest quieter.
    pub clear_speech: bool,
    /// A Dolby stream handed to the output as it lies in the file, where the output takes
    /// one, for the television or a receiver to decode: what keeps Dolby Atmos. Only
    /// Android's output takes one.
    pub sound_pass_on: bool,
    /// Keys given to actions other than their usual ones (see `keys`), by action; an empty
    /// key for an action left without one.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub keys: BTreeMap<String, String>,
    /// At an episode's opening and its credits: "button" (offer to skip them), "auto" (skip
    /// them as they begin), "off".
    pub skip_segments: String,
    /// Films are served to the person's television over the home network (see `share`),
    /// while the player is open: out of these folders.
    pub share_on: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub share_folders: Vec<String>,
}

impl Default for Preferences {
    fn default() -> Preferences {
        Preferences {
            hdr_mode: "auto".into(),
            auto_hdr: "off".into(),
            display_peak: None,
            quality: "high".into(),
            upscaling: Preferences::UPSCALING.into(),
            interpolation: "off".into(),
            smoothness: 1.0,
            hardware_decoding: true,
            match_refresh: false,
            dolby_vision: true,
            subtitle_scale: 1.0,
            subtitle_nits: 203.0,
            subtitle_color: "white".into(),
            subtitle_background: "outline".into(),
            subtitle_height: 0.0,
            subtitle_in_bars: true,
            picture_brightness: 0.0,
            picture_contrast: 0.0,
            picture_saturation: 0.0,
            subtitle_language: String::new(),
            audio_language: String::new(),
            audio_delay_ms: 0.0,
            volume: 1.0,
            auto_next: true,
            night_mode: false,
            sound_device: String::new(),
            sound_device_name: String::new(),
            level_loudness: true,
            clear_speech: false,
            sound_pass_on: true,
            keys: BTreeMap::new(),
            skip_segments: "button".into(),
            share_on: false,
            share_folders: Vec::new(),
        }
    }
}

/// Limits of what can be set, shared with the interface's sliders (see `Settings` in
/// `macos/Overlay.swift`).
pub const DISPLAY_PEAK: (f32, f32) = (200.0, 4000.0);
pub const SUBTITLE_SCALE: (f32, f32) = (0.5, 2.0);
pub const SUBTITLE_NITS: (f32, f32) = (60.0, 400.0);
pub const SUBTITLE_HEIGHT: (f32, f32) = (0.0, 25.0);
pub const ADJUSTMENT: (f32, f32) = (-100.0, 100.0);
pub const AUDIO_DELAY_MS: (f32, f32) = (-200.0, 500.0);
/// How many folders can be shared with the television: a list a person can still read.
pub const MOST_SHARED: usize = 24;

impl Preferences {
    /// Where preferences live unless the command line says otherwise.
    pub fn default_path() -> PathBuf {
        #[cfg(target_os = "macos")]
        let base =
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"));
        #[cfg(windows)]
        let base = std::env::var_os("APPDATA").map(PathBuf::from);
        #[cfg(not(any(target_os = "macos", windows)))]
        let base = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config"));
        base.unwrap_or_else(|| PathBuf::from("."))
            .join("BitSpring Video")
            .join("settings.json")
    }

    /// Read the file. A missing or damaged file gives the defaults; a missing field, its default.
    pub fn load(path: &Path) -> Preferences {
        let mut prefs: Preferences = std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        prefs.tidy();
        prefs
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(path, text + "\n")
    }

    /// Bring every value inside its limits, whatever the file or the interface said.
    fn tidy(&mut self) {
        if !["auto", "passthrough", "sdr"].contains(&self.hdr_mode.as_str()) {
            self.hdr_mode = "auto".into();
        }
        if AutoHdr::named(&self.auto_hdr).is_none() {
            self.auto_hdr = "off".into();
        }
        // NVIDIA's driver does this on Windows only.
        if !cfg!(windows) && self.auto_hdr == "rtx" {
            self.auto_hdr = "standard".into();
        }
        if !["high", "balanced", "fast"].contains(&self.quality.as_str()) {
            self.quality = "high".into();
        }
        let known = ["off", "faithful", "restoring"].contains(&self.upscaling.as_str())
            || (cfg!(windows) && self.upscaling == "rtx");
        if !known {
            self.upscaling = Preferences::UPSCALING.into();
        }
        // A file written by hand may hold any number: one the interface cannot read back
        // (not finite) would cost it the whole of the player's state.
        self.smoothness = if self.smoothness.is_finite() {
            self.smoothness.clamp(0.0, 1.0)
        } else {
            1.0
        };
        crate::keys::tidy(&mut self.keys);
        if !["button", "auto", "off"].contains(&self.skip_segments.as_str()) {
            self.skip_segments = "button".into();
        }
        if !["off", "smooth", "fast", "neural"].contains(&self.interpolation.as_str()) {
            self.interpolation = "off".into();
        }
        // On Windows the neural network finds the movement for "smooth" and makes no frames of
        // its own any more: who had chosen it for that has it here.
        if cfg!(windows)
            && ["fast", "neural"].contains(&self.interpolation.as_str())
            && Interpolation::Motion.built()
        {
            self.interpolation = "smooth".into();
        }
        let within = |v: f32, (low, high): (f32, f32), fallback: f32| {
            if v.is_finite() {
                v.clamp(low, high)
            } else {
                fallback
            }
        };
        self.display_peak = self
            .display_peak
            .filter(|p| p.is_finite())
            .map(|p| p.clamp(DISPLAY_PEAK.0, DISPLAY_PEAK.1));
        self.subtitle_scale = within(self.subtitle_scale, SUBTITLE_SCALE, 1.0);
        self.subtitle_nits = within(self.subtitle_nits, SUBTITLE_NITS, 203.0);
        self.subtitle_height = within(self.subtitle_height, SUBTITLE_HEIGHT, 0.0);
        self.picture_brightness = within(self.picture_brightness, ADJUSTMENT, 0.0);
        self.picture_contrast = within(self.picture_contrast, ADJUSTMENT, 0.0);
        self.picture_saturation = within(self.picture_saturation, ADJUSTMENT, 0.0);
        if !["white", "yellow"].contains(&self.subtitle_color.as_str()) {
            self.subtitle_color = "white".into();
        }
        if !["outline", "box"].contains(&self.subtitle_background.as_str()) {
            self.subtitle_background = "outline".into();
        }
        self.audio_delay_ms = within(self.audio_delay_ms, AUDIO_DELAY_MS, 0.0);
        self.volume = within(self.volume, (0.0, 1.0), 1.0);
        if self.sound_device.is_empty() {
            self.sound_device_name.clear();
        }
    }

    /// Change one preference by its name in the file. Returns whether anything changed.
    pub fn set(&mut self, key: &str, value: &str) -> bool {
        let before = self.clone();
        let number = value.trim().parse::<f32>().ok();
        match key {
            "hdrMode" => self.hdr_mode = value.trim().to_string(),
            "autoHdr" => self.auto_hdr = value.trim().to_string(),
            "displayPeak" => self.display_peak = number,
            "quality" => self.quality = value.trim().to_string(),
            "upscaling" => self.upscaling = value.trim().to_string(),
            "interpolation" => self.interpolation = value.trim().to_string(),
            "smoothness" => {
                self.smoothness = number
                    .filter(|n| n.is_finite())
                    .unwrap_or(1.0)
                    .clamp(0.0, 1.0)
            }
            "hardwareDecoding" => self.hardware_decoding = matches!(value.trim(), "1" | "true"),
            "matchRefresh" => self.match_refresh = matches!(value.trim(), "1" | "true"),
            "dolbyVision" => self.dolby_vision = matches!(value.trim(), "1" | "true"),
            "subtitleScale" => self.subtitle_scale = number.unwrap_or(1.0),
            "subtitleNits" => self.subtitle_nits = number.unwrap_or(203.0),
            "subtitleColor" => self.subtitle_color = value.trim().to_string(),
            "subtitleBackground" => self.subtitle_background = value.trim().to_string(),
            "subtitleHeight" => self.subtitle_height = number.unwrap_or(0.0),
            "pictureBrightness" => self.picture_brightness = number.unwrap_or(0.0),
            "pictureContrast" => self.picture_contrast = number.unwrap_or(0.0),
            "pictureSaturation" => self.picture_saturation = number.unwrap_or(0.0),
            // All three back to the picture as made.
            "pictureAdjustment" => {
                self.picture_brightness = 0.0;
                self.picture_contrast = 0.0;
                self.picture_saturation = 0.0;
            }
            "subtitleInBars" => self.subtitle_in_bars = matches!(value.trim(), "1" | "true"),
            "subtitleLanguage" => self.subtitle_language = value.trim().to_string(),
            "audioLanguage" => self.audio_language = value.trim().to_string(),
            "audioDelay" => self.audio_delay_ms = number.unwrap_or(0.0),
            "volume" => self.volume = number.unwrap_or(1.0),
            "autoNext" => self.auto_next = matches!(value.trim(), "1" | "true"),
            "nightMode" => self.night_mode = matches!(value.trim(), "1" | "true"),
            "soundDevice" => self.sound_device = value.trim().to_string(),
            // "pause Space": that action's key; "pause" alone, none.
            "key" => {
                let (action, key) = value.trim().split_once(' ').unwrap_or((value.trim(), ""));
                crate::keys::assign(&mut self.keys, action, key.trim());
            }
            "keys" => self.keys.clear(),
            "clearSpeech" => self.clear_speech = matches!(value.trim(), "1" | "true"),
            "soundPassOn" => self.sound_pass_on = matches!(value.trim(), "1" | "true"),
            "levelLoudness" => self.level_loudness = matches!(value.trim(), "1" | "true"),
            "skipSegments" => self.skip_segments = value.trim().to_string(),
            "shareOn" => self.share_on = matches!(value.trim(), "1" | "true"),
            // A folder, by its whole path: one more to share, or one no longer to.
            "shareAdd" => {
                let folder = value.trim_end_matches(['\r', '\n']);
                if !folder.is_empty()
                    && self.share_folders.len() < MOST_SHARED
                    && !self.share_folders.iter().any(|f| f == folder)
                {
                    self.share_folders.push(folder.to_string());
                }
            }
            "shareRemove" => self.share_folders.retain(|f| f != value),
            _ => return false,
        }
        self.tidy();
        *self != before
    }

    /// Keep the chosen output's name, as it is called among `devices`, for when it is gone.
    pub fn name_device(&mut self, devices: &[bsv_audio::Device]) {
        if let Some(device) = devices.iter().find(|d| d.id == self.sound_device) {
            self.sound_device_name = device.name.clone();
        }
    }

    /// The picture's adjustment, for the renderer.
    pub fn adjustment(&self) -> bsv_engine::Adjustment {
        bsv_engine::Adjustment {
            brightness: self.picture_brightness / 100.0,
            contrast: self.picture_contrast / 100.0,
            saturation: self.picture_saturation / 100.0,
        }
    }

    /// How subtitles are shown, for the renderer.
    pub fn subtitle_style(&self) -> bsv_engine::SubtitleStyle {
        bsv_engine::SubtitleStyle {
            yellow: self.subtitle_color == "yellow",
            boxed: self.subtitle_background == "box",
            height: self.subtitle_height / 100.0,
            in_bars: self.subtitle_in_bars,
        }
    }

    /// The output chosen to play through; `None` for the system's.
    pub fn sound_output(&self) -> Option<String> {
        Some(self.sound_device.clone()).filter(|id| !id.is_empty())
    }

    pub fn mode(&self) -> HdrMode {
        match self.hdr_mode.as_str() {
            "passthrough" => HdrMode::Passthrough,
            "sdr" => HdrMode::Sdr,
            _ => HdrMode::Auto,
        }
    }

    pub fn auto_hdr(&self) -> AutoHdr {
        AutoHdr::named(&self.auto_hdr).unwrap_or_default()
    }

    pub fn set_mode(&mut self, mode: HdrMode) {
        self.hdr_mode = match mode {
            HdrMode::Auto | HdrMode::ToneMap => "auto",
            HdrMode::Passthrough => "passthrough",
            HdrMode::Sdr => "sdr",
        }
        .into();
    }

    pub fn render_quality(&self) -> Quality {
        match self.quality.as_str() {
            "balanced" => Quality::Balanced,
            "fast" => Quality::Fast,
            _ => Quality::High,
        }
    }

    /// Upscaling until the user chooses: off. The network is the dearest thing the player
    /// asks of a graphics card, and what it gives is a matter of taste: on a Mac given to
    /// other people it is theirs to switch on. (On Windows, besides, Direct3D takes twenty
    /// seconds over its shaders the first time, with the picture standing still, and it has
    /// not been judged on a real graphics card.)
    pub const UPSCALING: &'static str = "off";

    pub fn upscaler(&self) -> Option<Upscaler> {
        match self.upscaling.as_str() {
            "faithful" => Some(Upscaler::Faithful),
            "restoring" => Some(Upscaler::Restoring),
            "rtx" => Some(Upscaler::Rtx),
            _ => None,
        }
    }

    pub fn interpolation(&self) -> Option<Interpolation> {
        match self.interpolation.as_str() {
            // At none of the way there is nothing to draw, and no movement to find for it.
            "smooth" if self.smoothness > 0.0 => Some(Interpolation::Motion),
            "fast" => Some(Interpolation::System),
            "neural" => Some(Interpolation::Neural),
            _ => None,
        }
    }

    /// Where what was heard of each episode is kept, for comparing episodes (see `skips`):
    /// beside the preferences for any but the usual ones, as the shaders are.
    pub fn print_cache(settings: &Path) -> PathBuf {
        let shaders = Preferences::shader_cache(settings);
        let name = shaders
            .file_name()
            .map(|n| n.to_string_lossy().replace("shaders.cache", "heard"))
            .unwrap_or_else(|| "heard".into());
        shaders.with_file_name(name)
    }

    /// Upscaling shaders of the person's own, taken in place of the two built in: files
    /// named as [`Upscaler::file`] names them, in a folder `upscaler` beside the preferences.
    /// Such weights come of `scripts/upscale-train` run on one's own films, and are nobody
    /// else's to have. Says which were taken; to be called once, before anything plays.
    pub fn own_upscalers(settings: &Path) -> Vec<PathBuf> {
        let mut taken = Vec::new();
        for upscaler in [Upscaler::Faithful, Upscaler::Restoring] {
            let path = settings.with_file_name("upscaler").join(upscaler.file());
            // Such a shader is a fifth of a megabyte: anything far larger is something else.
            let small = std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() < 4 << 20);
            if !small {
                continue;
            }
            if std::fs::read_to_string(&path).is_ok_and(|text| upscaler.replace(text)) {
                taken.push(path);
            } else {
                eprintln!(
                    "[warn] {} is not an upscaling shader: left aside",
                    path.display()
                );
            }
        }
        taken
    }

    /// Where the renderer's compiled shaders are kept between runs, for preferences kept at
    /// `settings`: among the system's caches for the usual place, beside any other file.
    pub fn shader_cache(settings: &Path) -> PathBuf {
        if settings != Preferences::default_path() {
            let stem = settings
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("settings");
            return settings.with_file_name(format!("{stem}.shaders.cache"));
        }
        #[cfg(target_os = "macos")]
        let base = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Caches"));
        #[cfg(windows)]
        let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        #[cfg(not(any(target_os = "macos", windows)))]
        let base = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache"));
        base.unwrap_or_else(|| PathBuf::from("."))
            .join("BitSpring Video")
            .join("shaders.cache")
    }
}

/// The user's own folder of pictures, where saved frames go: a folder of the player's own
/// inside it (`BSV_PICTURES` names another).
pub fn pictures_folder() -> std::path::PathBuf {
    // Elsewhere for trying it out, so that test runs leave nothing among the user's pictures.
    if let Some(folder) = std::env::var_os("BSV_PICTURES") {
        return folder.into();
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    home.join("Pictures").join("BitSpring Video")
}

/// A file name for a frame of `video` at `seconds`: "Film 1.02.03.png", with a number added
/// when there is one of that name already.
pub fn frame_file(video: &str, seconds: f64) -> std::path::PathBuf {
    let stem = std::path::Path::new(video)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Frame".into());
    let s = seconds.max(0.0) as u64;
    let at = format!("{}.{:02}.{:02}", s / 3600, s / 60 % 60, s % 60);
    let folder = pictures_folder();
    let mut file = folder.join(format!("{stem} {at}.png"));
    let mut n = 2;
    while file.exists() {
        file = folder.join(format!("{stem} {at} ({n}).png"));
        n += 1;
    }
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_is_no_shader_is_not_taken_for_the_upscaler() {
        let folder =
            std::env::temp_dir().join(format!("bsv-prefs-upscaler-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("upscaler")).unwrap();
        let settings = folder.join("settings.json");
        // Nothing there: nothing taken.
        assert!(Preferences::own_upscalers(&settings).is_empty());
        std::fs::write(
            folder.join("upscaler").join(Upscaler::Faithful.file()),
            "not a shader",
        )
        .unwrap();
        std::fs::create_dir_all(folder.join("upscaler").join(Upscaler::Restoring.file())).unwrap();
        assert!(Preferences::own_upscalers(&settings).is_empty());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn values_are_kept_inside_their_limits() {
        let mut p = Preferences::default();
        assert!(p.set("displayPeak", "90000"));
        assert_eq!(p.display_peak, Some(4000.0));
        assert!(p.set("subtitleScale", "0.1"));
        assert_eq!(p.subtitle_scale, 0.5);
        assert!(p.set("audioDelay", "-900"));
        assert_eq!(p.audio_delay_ms, -200.0);
    }

    #[test]
    fn the_display_peak_can_go_back_to_automatic() {
        let mut p = Preferences::default();
        p.set("displayPeak", "1500");
        assert!(p.set("displayPeak", "auto"));
        assert_eq!(p.display_peak, None);
    }

    #[test]
    fn nonsense_falls_back_instead_of_sticking() {
        let mut p = Preferences::default();
        p.set("quality", "ludicrous");
        assert_eq!(p.quality, "high");
        assert!(p.set("upscaling", "restoring"));
        assert_eq!(p.upscaler(), Some(Upscaler::Restoring));
        p.set("upscaling", "enormous");
        assert_eq!(p.upscaling, Preferences::UPSCALING);
        assert_eq!(p.upscaler(), Preferences::default().upscaler());
        // Until chosen: off, on the Mac as elsewhere.
        assert_eq!(Preferences::default().upscaler(), None);
        assert!(p.set("upscaling", "faithful"));
        assert_eq!(p.upscaler(), Some(Upscaler::Faithful));
        p.set("upscaling", "off");
        assert_eq!(p.upscaler(), None);
        // The driver's own, where there can be such a driver.
        p.set("upscaling", "rtx");
        assert_eq!(p.upscaler(), cfg!(windows).then_some(Upscaler::Rtx));
        p.set("autoHdr", "rtx");
        assert_eq!(p.auto_hdr() == AutoHdr::Rtx, cfg!(windows));
        p.set("hdrMode", "");
        assert_eq!(p.hdr_mode, "auto");
        assert!(!p.set("noSuchThing", "1"));
    }

    #[test]
    fn a_chosen_output_keeps_its_name_until_the_system_is_chosen_again() {
        let mut p = Preferences::default();
        assert_eq!(p.sound_output(), None);
        let devices = [bsv_audio::Device {
            id: "coreaudio:DAC-1".into(),
            name: "The DAC".into(),
        }];
        assert!(p.set("soundDevice", "coreaudio:DAC-1"));
        p.name_device(&devices);
        assert_eq!(p.sound_output().as_deref(), Some("coreaudio:DAC-1"));
        // Unplugged: the name stays for the settings to say what is missing.
        p.name_device(&[]);
        assert_eq!(p.sound_device_name, "The DAC");
        assert!(p.set("soundDevice", ""));
        assert_eq!((p.sound_output(), p.sound_device_name.as_str()), (None, ""));
    }

    #[test]
    fn setting_the_same_value_is_not_a_change() {
        let mut p = Preferences::default();
        assert!(!p.set("quality", "high"));
        assert!(p.set("quality", "fast"));
    }

    #[test]
    fn a_file_from_an_older_version_fills_in_what_it_lacks() {
        let p: Preferences =
            serde_json::from_str(r#"{"quality":"fast","somethingRetired":3}"#).unwrap();
        assert_eq!(p.quality, "fast");
        assert_eq!(p.subtitle_nits, 203.0);
        assert!(p.hardware_decoding);
        // The display is left alone unless asked for.
        assert!(!p.match_refresh);
    }

    #[test]
    fn a_number_written_by_hand_is_held_to_what_the_interface_allows() {
        for (written, kept) in [("1e99", 1.0), ("-3", 0.0), ("0.7", 0.7)] {
            let mut p: Preferences =
                serde_json::from_str(&format!(r#"{{"smoothness":{written}}}"#)).unwrap();
            p.tidy();
            assert_eq!(p.smoothness, kept, "{written}");
        }
    }

    #[test]
    fn saved_preferences_read_back_the_same() {
        let path = std::env::temp_dir().join(format!("bsv-prefs-test-{}.json", std::process::id()));
        let mut p = Preferences::default();
        p.set("displayPeak", "1100");
        p.set("subtitleLanguage", "rus");
        p.save(&path).unwrap();
        assert_eq!(Preferences::load(&path), p);
        let _ = std::fs::remove_file(&path);
    }
}

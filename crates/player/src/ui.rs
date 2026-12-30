//! The native interface (`macos/*.swift`) as seen from Rust.
//!
//! Rust tells it the player's state as JSON a few times a second; it answers with short text
//! commands. The state's shape is mirrored by the `Status` struct in `macos/Model.swift`: keep
//! the two in step.

use std::ffi::c_void;
#[cfg(target_os = "macos")]
use std::ffi::{CStr, CString, c_char};
use std::sync::{Mutex, OnceLock};

use bsv_display::policy::{HdrMode, Primaries, SourceTransfer};
use bsv_display::{Display, HdrStatus, LuminanceSource, OsReport};
use bsv_engine::Transfer;
use serde::Serialize;

use crate::playback::{self, Command};
use crate::prefs::Preferences;
use crate::queue::QueueState;

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn bsv_app_prepare();
    fn bsv_ui_attach(
        parent: *mut c_void,
        callback: extern "C" fn(*const c_char, *mut c_void),
        user: *mut c_void,
    ) -> *mut c_void;
    fn bsv_ui_update(ui: *mut c_void, json: *const c_char);
    fn bsv_ui_perform(ui: *mut c_void, action: *const c_char);
    fn bsv_ui_detach(ui: *mut c_void);
}

/// Get ready for files opened from Finder. Call once, before the event loop starts.
pub fn prepare() {
    // SAFETY: registers an observer; no preconditions beyond being called on the main thread.
    #[cfg(target_os = "macos")]
    unsafe {
        bsv_app_prepare()
    };
}

/// Commands the interface has sent and nobody has taken yet.
static INBOX: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Wakes the event loop so a command is acted on at once.
static WAKE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

#[cfg(target_os = "macos")]
extern "C" fn receive(command: *const c_char, _user: *mut c_void) {
    // SAFETY: the interface passes a NUL-terminated string valid for this call.
    let text = unsafe { CStr::from_ptr(command) }
        .to_string_lossy()
        .into_owned();
    INBOX.lock().unwrap().push(text);
    if let Some(wake) = WAKE.get() {
        wake();
    }
}

/// What the interface asked for.
pub enum Request {
    Player(Command),
    /// Change a preference: its name and new value.
    Set(String, String),
    /// The controls appeared or went away.
    ControlsVisible(bool),
    /// Play this: a video, a folder, a playlist, or several of them. A subtitle file is
    /// shown with the video that is playing.
    Open(Vec<String>),
    /// Put these at the end of the list.
    Add(Vec<String>),
    /// The file after this one in the list, or the one before.
    Next,
    Previous,
    /// The next chapter (1) or the previous one (-1), within the file.
    Chapter(i32),
    /// What a "next track" or "previous track" key means for a film: the next chapter, and
    /// after the last one the next file; the same backwards.
    Skip(i32),
    /// Faster (positive) or slower by this much, from the speed it plays at now.
    SpeedBy(f64),
    /// Subtitles this many seconds later (negative: earlier) than they are now.
    SubtitleDelayBy(f64),
    /// Make a small picture of the video near this time, for over the seek bar.
    Thumbnail(f64),
    /// Save the picture on screen, whole, among the user's pictures.
    SaveFrame,
    /// Place the picture in the window another way.
    Picture(PictureChange),
    /// Look again at which sound outputs there are: the settings were opened.
    SoundDevices,
    /// The sleep timer: after this file, after so many minutes, or off.
    Sleep(crate::sleep::Asked),
    /// Past the opening or the credits playing now (the button over the picture).
    SkipSegment,
    /// Back to what was just skipped by itself.
    SkipBack,
    /// Play the file at this place in the list.
    Play(usize),
    /// Take the file at this place out of the list.
    Remove(usize),
    /// Move a file of the list from one place to another.
    Move(usize, usize),
    /// Write the list to this playlist file.
    Save(String),
    ToggleFullscreen,
    ExitFullscreen,
    /// Stop playing and let the file go: back to where a film is chosen. For an interface
    /// that is one screen at a time (a television's); a window is simply given another file.
    Close,
    /// The television asking to be let in is answered: yes or no.
    ShareAnswer(bool),
    /// No longer let in the television known by this.
    ShareForget(String),
}

/// One thing changed about how the picture is placed.
pub enum PictureChange {
    /// Width over height to show it at; `None` for its own.
    Shape(Option<f64>),
    /// A shape to cut it down to; `None` for none.
    Cut(Option<f64>),
    Fill(bool),
}

/// Read one command as the interface writes it: "toggle-pause", "seek-to 12.5", "open <path>".
/// Where a command takes several paths, each is on a line of its own.
pub fn parse(text: &str) -> Option<Request> {
    let (name, argument) = text.split_once(' ').unwrap_or((text, ""));
    let number = || argument.trim().parse::<f64>().ok();
    let place = || argument.trim().parse::<usize>().ok();
    let paths = || -> Option<Vec<String>> {
        let paths: Vec<String> = argument
            .lines()
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect();
        (!paths.is_empty()).then_some(paths)
    };
    Some(match name {
        "toggle-pause" => Request::Player(Command::TogglePause),
        "toggle-mute" => Request::Player(Command::ToggleMute),
        "seek-to" => Request::Player(Command::SeekTo(number()?)),
        "seek-by" => Request::Player(Command::SeekBy(number()?)),
        "volume" => Request::Player(Command::SetVolume(number()? as f32)),
        "volume-by" => Request::Player(Command::VolumeBy(number()? as f32)),
        "mode" => Request::Player(Command::SetHdrMode(match argument.trim() {
            "passthrough" => HdrMode::Passthrough,
            "sdr" => HdrMode::Sdr,
            _ => HdrMode::Auto,
        })),
        "audio-track" => Request::Player(Command::SelectAudio(number()? as i32)),
        "subtitle-track" => Request::Player(Command::SelectSubtitle(match argument.trim() {
            "off" => None,
            _ => Some(number()? as i32),
        })),
        "second-subtitle-track" => {
            Request::Player(Command::SelectSecondSubtitle(match argument.trim() {
                "off" => None,
                _ => Some(number()? as i32),
            }))
        }
        "controls" => Request::ControlsVisible(argument.trim() == "1"),
        "set" => {
            let (key, value) = argument.split_once(' ').unwrap_or((argument, ""));
            Request::Set(key.to_string(), value.to_string())
        }
        "close" => Request::Close,
        "share-answer" => Request::ShareAnswer(argument.trim() == "yes"),
        "share-forget" if !argument.trim().is_empty() => {
            Request::ShareForget(argument.trim().to_string())
        }
        "toggle-fullscreen" => Request::ToggleFullscreen,
        "exit-fullscreen" => Request::ExitFullscreen,
        "open" => Request::Open(paths()?),
        "queue-add" => Request::Add(paths()?),
        "next" => Request::Next,
        "previous" => Request::Previous,
        "chapter-next" => Request::Chapter(1),
        "chapter-previous" => Request::Chapter(-1),
        "speed" => Request::Player(Command::SetSpeed(number()?)),
        "speed-by" => Request::SpeedBy(number()?),
        "subtitle-delay" => Request::Player(Command::SetSubtitleDelay(number()?)),
        "subtitle-delay-by" => Request::SubtitleDelayBy(number()?),
        "thumbnail" => Request::Thumbnail(number()?),
        "save-frame" => Request::SaveFrame,
        "sound-devices" => Request::SoundDevices,
        "skip-segment" => Request::SkipSegment,
        "sleep" => Request::Sleep(crate::sleep::Asked::parse(argument)?),
        "skip-back" => Request::SkipBack,
        "step" => Request::Player(Command::Step(number()? as i32)),
        "picture-shape" => Request::Picture(PictureChange::Shape(number().filter(|a| *a > 0.0))),
        "picture-cut" => Request::Picture(PictureChange::Cut(number().filter(|a| *a > 0.0))),
        "picture-fill" => Request::Picture(PictureChange::Fill(argument.trim() == "1")),
        "skip-next" => Request::Skip(1),
        "skip-previous" => Request::Skip(-1),
        "queue-play" => Request::Play(place()?),
        "queue-remove" => Request::Remove(place()?),
        "queue-move" => {
            let (from, to) = argument.trim().split_once(' ')?;
            Request::Move(from.parse().ok()?, to.trim().parse().ok()?)
        }
        "queue-save" if !argument.is_empty() => Request::Save(argument.to_string()),
        _ => return None,
    })
}

/// Everything the interface asked for since the last call.
pub fn take_requests() -> Vec<Request> {
    let texts = std::mem::take(&mut *INBOX.lock().unwrap());
    texts.iter().filter_map(|t| parse(t)).collect()
}

/// The controls drawn over the picture. On the Mac that is the SwiftUI interface; elsewhere
/// there is none yet, and this stands in for it: the window's keys and title do the work.
pub struct Interface {
    #[cfg(target_os = "macos")]
    ptr: *mut c_void,
    #[cfg(target_os = "macos")]
    last: Option<State>,
}

impl Interface {
    /// Put the controls into a window, above everything already in `view`.
    ///
    /// # Safety
    /// `view` must be the live content view of a window, and this must be the main thread.
    #[cfg(target_os = "macos")]
    pub unsafe fn attach(view: *mut c_void, wake: impl Fn() + Send + Sync + 'static) -> Interface {
        let _ = WAKE.set(Box::new(wake));
        // SAFETY: upheld by the caller.
        let ptr = unsafe { bsv_ui_attach(view, receive, std::ptr::null_mut()) };
        Interface { ptr, last: None }
    }

    /// # Safety
    /// None to uphold here: there is nothing to attach.
    #[cfg(not(target_os = "macos"))]
    pub unsafe fn attach(_view: *mut c_void, wake: impl Fn() + Send + Sync + 'static) -> Interface {
        let _ = WAKE.set(Box::new(wake));
        Interface {}
    }

    /// Show this state. Does nothing when it is what the interface already has.
    #[cfg(target_os = "macos")]
    pub fn show(&mut self, state: State) {
        if self.last.as_ref() == Some(&state) {
            return;
        }
        let Ok(json) = serde_json::to_string(&state) else {
            return;
        };
        if let Ok(c) = CString::new(json) {
            // SAFETY: the string outlives the call; main thread, as `attach` required.
            unsafe { bsv_ui_update(self.ptr, c.as_ptr()) };
        }
        self.last = Some(state);
    }

    #[cfg(not(target_os = "macos"))]
    pub fn show(&mut self, _state: State) {}

    /// Interface-only actions for scripted runs: "panel", "settings", "pin".
    #[cfg(target_os = "macos")]
    pub fn perform(&self, action: &str) {
        if let Ok(c) = CString::new(action) {
            // SAFETY: as in `show`.
            unsafe { bsv_ui_perform(self.ptr, c.as_ptr()) };
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub fn perform(&self, _action: &str) {}
}

#[cfg(target_os = "macos")]
impl Drop for Interface {
    fn drop(&mut self) {
        // SAFETY: we own the interface.
        unsafe { bsv_ui_detach(self.ptr) };
    }
}

// ---- The state, as the interface reads it -----------------------------------------------------

#[derive(PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    file: Option<String>,
    /// The whole path of the file open.
    path: Option<String>,
    /// Files played lately, for when nothing is open.
    recent: Vec<RecentState>,
    error: Option<String>,
    position: f64,
    duration: f64,
    paused: bool,
    ended: bool,
    /// A video still being downloaded is waiting for data: it goes on by itself.
    waiting: bool,
    /// Where this file was picked up from, when it was not started from its beginning.
    resumed_from: Option<f64>,
    volume: f32,
    muted: bool,
    /// How fast it plays, 1 as made.
    speed: f64,
    /// Seconds subtitles are shown late (negative: early).
    subtitle_delay: f64,
    picture: PictureState,
    /// The latest small picture made for over the seek bar.
    thumbnail: Option<ThumbnailState>,
    /// Frames saved so far, and the last one's file (or why it could not be saved).
    saved_frames: u32,
    saved_frame: Option<String>,
    saved_frame_error: Option<String>,
    fullscreen: bool,
    mode: &'static str,
    video: Option<VideoState>,
    signal: Option<SignalState>,
    sound: Option<SoundState>,
    audio_tracks: Vec<TrackState>,
    subtitle_tracks: Vec<TrackState>,
    audio_track: Option<i32>,
    subtitle_track: Option<i32>,
    /// The track of text shown at the top as well.
    second_subtitle_track: Option<i32>,
    chapters: Vec<ChapterState>,
    /// The chapter playing, by its place in `chapters`.
    chapter: Option<usize>,
    /// The opening or the credits playing now, with a button to skip them.
    skip: Option<crate::skips::SkipState>,
    /// What was just skipped by itself ("opening", "credits"), with a way back to it.
    skipped: Option<&'static str>,
    /// dB the file is played louder by (negative: quieter) to even it out with others, once
    /// measured; and whether it is being measured.
    level_gain: Option<f64>,
    level_measuring: bool,
    /// The sleep timer, while it runs.
    sleep: Option<crate::sleep::SleepState>,
    display: DisplayState,
    settings: SettingsState,
    /// What plays after what: the folder's videos, or a playlist. `None` when nothing is open.
    queue: Option<QueueState>,
    /// Films shared with the person's television; `None` where there is no such thing (on
    /// the television itself).
    sharing: Option<crate::sharing::SharingState>,
}

/// The preferences the settings panel shows.
#[derive(PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct SettingsState {
    /// The user's own figure for the display's peak, when set.
    display_peak: Option<f32>,
    /// What the display itself reports.
    reported_peak: f32,
    quality: String,
    /// "off", "subtle", "standard", "vivid": SDR shown as HDR, its highlights raised; "rtx":
    /// made HDR by NVIDIA's driver.
    auto_hdr: String,
    /// What the film playing is drawn at, when that is less than `quality`: the GPU kept
    /// missing refreshes of the display at what was asked for.
    quality_now: Option<&'static str>,
    /// "off", "faithful", "restoring"; "rtx", by NVIDIA's driver.
    upscaling: String,
    /// Which of the two "rtx" there are on this machine.
    rtx_upscaling_offered: bool,
    rtx_hdr_offered: bool,
    /// "off", "fast", "neural"; and which of the last two this program can do at all.
    interpolation: String,
    interpolations: Vec<&'static str>,
    /// For "smooth": how far the pictures drawn between two follow the movement, 0 to 1.
    smoothness: f32,
    hardware_decoding: bool,
    /// The display run at a multiple of the film's rate in full screen.
    match_refresh: bool,
    dolby_vision: bool,
    subtitle_scale: f32,
    subtitle_nits: f32,
    subtitle_color: String,
    subtitle_background: String,
    subtitle_height: f32,
    subtitle_in_bars: bool,
    picture_brightness: f32,
    picture_contrast: f32,
    picture_saturation: f32,
    subtitle_language: String,
    audio_language: String,
    audio_delay: f32,
    auto_next: bool,
    night_mode: bool,
    /// Every action and its key.
    keys: Vec<crate::keys::Binding>,
    clear_speech: bool,
    sound_pass_on: bool,
    level_loudness: bool,
    /// "button", "auto", "off".
    skip_segments: String,
    /// The output chosen, by its id; empty for the system's own.
    sound_device: String,
    /// Its name; shown with "not connected" when it is not among `sound_devices`.
    sound_device_name: String,
    sound_devices: Vec<DeviceState>,
    /// What the system sends sound to now.
    system_device: Option<String>,
}

#[derive(PartialEq, Serialize)]
struct DeviceState {
    id: String,
    name: String,
}

#[derive(PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct RecentState {
    name: String,
    path: String,
    position: f64,
    duration: f64,
}

#[derive(PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct PictureState {
    /// Width over height it is shown at; 0 for its own.
    shape: f64,
    /// The shape it is cut down to; 0 for none.
    cut: f64,
    fill: bool,
}

#[derive(PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ThumbnailState {
    at: f64,
    path: String,
}

#[derive(PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ChapterState {
    start: f64,
    /// Empty when the file gives the chapter no title.
    title: String,
}

#[derive(PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct TrackState {
    id: i32,
    codec: String,
    profile: String,
    language: String,
    title: String,
    layout: String,
    forced: bool,
    hearing_impaired: bool,
    pictures: bool,
}

fn track_states(tracks: &[bsv_engine::Track], kind: bsv_engine::TrackKind) -> Vec<TrackState> {
    tracks
        .iter()
        .filter(|t| t.kind == kind)
        .map(|t| TrackState {
            id: t.index,
            codec: t.codec.clone(),
            profile: t.profile.clone(),
            language: t.language.clone(),
            title: t.title.clone(),
            layout: t.layout.clone(),
            forced: t.forced,
            hearing_impaired: t.hearing_impaired,
            pictures: t.bitmap,
        })
        .collect()
}

#[derive(PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct VideoState {
    codec: String,
    width: u32,
    height: u32,
    /// How wide one pixel is shown against its height: 1 for square pixels. An interface
    /// that lays the picture's window out itself (the television's) needs it.
    pixel_aspect: f64,
    /// How far the picture is turned, clockwise, to stand upright: 0, 90, 180 or 270.
    rotation: u32,
    bit_depth: u32,
    fps: f64,
    primaries: &'static str,
    transfer: &'static str,
    mastering_min: Option<f32>,
    mastering_max: Option<f32>,
    max_cll: Option<f32>,
    dolby_vision: Option<String>,
    /// What a Dolby Vision file is without its RPU ("HDR10", "HLG", "SDR"), when it can be
    /// played that way: the interface then offers the choice.
    base_layer: Option<&'static str>,
    enhancement_layer: bool,
    hardware: bool,
}

#[derive(PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct SignalState {
    dolby_vision: bool,
    hdr10_plus: bool,
    scene_peak: f32,
    output_transfer: &'static str,
    output_primaries: &'static str,
    output_bits: u32,
    output_peak: f32,
    passthrough: bool,
    /// The picture is SDR shown as HDR, its highlights raised: to `expand_now` cd/m² in this
    /// scene, of `output_peak` at most.
    expanded: bool,
    expand_now: f32,
    /// The picture on screen was doubled by the neural network before being fitted to the
    /// window, or enlarged by NVIDIA's (then `rtx_upscaling` is "on").
    upscaled: bool,
    /// What NVIDIA's driver does to the picture: "off" (not asked for, or nothing for it to
    /// do), "on", "refused" (asked for, and the driver leaves pictures as they are).
    rtx_upscaling: &'static str,
    rtx_hdr: &'static str,
    /// The network was switched off for this video: the graphics card did not keep up with it.
    upscaling_slow: bool,
    /// The video is interlaced, and its fields are made whole before they are shown.
    interlaced: bool,
    /// Frames in between: "off", "on", "unsuited" (not for this video), "slow" (given up),
    /// "unavailable" (the method does not run on this machine).
    in_between: &'static str,
    /// Where the pictures between two are drawn from the movement between them ("smooth"):
    /// at every which refresh of the display one is drawn anew. 1 for each.
    in_between_every: u32,
}

#[derive(PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct SoundState {
    codec: String,
    profile: String,
    layout: String,
    language: String,
    sample_rate: u32,
    channels: u32,
    device: String,
    device_rate: u32,
    device_channels: u16,
    /// The stream goes to the device undecoded: what it is handed on as.
    passed_on: Option<String>,
}

#[derive(PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct DisplayState {
    name: String,
    hdr: &'static str,
    peak: f32,
    min: Option<f32>,
    headroom: f32,
    peak_known: bool,
}

fn rtx_state(state: bsv_engine::Rtx) -> &'static str {
    match state {
        bsv_engine::Rtx::Idle => "off",
        bsv_engine::Rtx::Done => "on",
        bsv_engine::Rtx::Refused => "refused",
    }
}

fn primaries(p: Primaries) -> &'static str {
    match p {
        Primaries::Bt709 => "BT.709",
        Primaries::DisplayP3 => "Display P3",
        Primaries::Bt2020 => "BT.2020",
    }
}

fn mode_name(mode: HdrMode) -> &'static str {
    match mode {
        HdrMode::Auto | HdrMode::ToneMap => "auto",
        HdrMode::Passthrough => "passthrough",
        HdrMode::Sdr => "sdr",
    }
}

/// What is open, for [`State::new`].
pub struct Playing<'a> {
    pub file_name: &'a str,
    /// The whole path of the file; `None` for a stream.
    pub path: Option<&'a str>,
    pub status: &'a playback::Status,
    /// Where the file was picked up from, when it was seen before and not finished.
    pub resumed_from: Option<f64>,
    pub skip: Option<crate::skips::SkipState>,
    pub skipped: Option<&'static str>,
    pub level_gain: Option<f64>,
    pub level_measuring: bool,
    pub sleep: Option<crate::sleep::SleepState>,
}

/// Everything [`State::new`] draws on.
pub struct View<'a> {
    pub playing: Option<Playing<'a>>,
    /// The display as the player treats it (with the user's own peak, if set).
    pub display: &'a Display,
    /// The peak the display itself reports.
    pub reported_peak: f32,
    pub fullscreen: bool,
    pub error: Option<&'a str>,
    pub volume: f32,
    pub muted: bool,
    pub mode: HdrMode,
    pub prefs: &'a Preferences,
    pub queue: Option<QueueState>,
    /// Files played lately; shown when nothing is open.
    pub recent: &'a [crate::history::Recent],
    /// The sound outputs there are, and the name of the one the system uses.
    pub devices: &'a (Vec<bsv_audio::Device>, Option<String>),
    /// See [`crate::sharing::Sharing::state`].
    pub sharing: Option<crate::sharing::SharingState>,
}

impl State {
    pub fn new(view: View<'_>) -> State {
        let View {
            playing,
            display,
            reported_peak,
            fullscreen,
            error,
            volume,
            muted,
            mode,
            prefs,
            queue,
            recent,
            devices,
            sharing,
        } = view;
        let rtx = bsv_engine::rtx_offered();
        let mut settings = SettingsState {
            display_peak: prefs.display_peak,
            reported_peak,
            quality: prefs.quality.clone(),
            auto_hdr: prefs.auto_hdr.clone(),
            quality_now: None,
            upscaling: prefs.upscaling.clone(),
            rtx_upscaling_offered: rtx.super_resolution,
            rtx_hdr_offered: rtx.hdr,
            interpolation: prefs.interpolation.clone(),
            interpolations: [
                ("smooth", bsv_engine::Interpolation::Motion),
                ("fast", bsv_engine::Interpolation::System),
                ("neural", bsv_engine::Interpolation::Neural),
            ]
            .into_iter()
            .filter(|(_, method)| method.built())
            .map(|(name, _)| name)
            .collect(),
            smoothness: prefs.smoothness,
            hardware_decoding: prefs.hardware_decoding,
            match_refresh: prefs.match_refresh,
            dolby_vision: prefs.dolby_vision,
            subtitle_scale: prefs.subtitle_scale,
            subtitle_nits: prefs.subtitle_nits,
            subtitle_color: prefs.subtitle_color.clone(),
            subtitle_background: prefs.subtitle_background.clone(),
            subtitle_height: prefs.subtitle_height,
            subtitle_in_bars: prefs.subtitle_in_bars,
            picture_brightness: prefs.picture_brightness,
            picture_contrast: prefs.picture_contrast,
            picture_saturation: prefs.picture_saturation,
            subtitle_language: prefs.subtitle_language.clone(),
            audio_language: prefs.audio_language.clone(),
            audio_delay: prefs.audio_delay_ms,
            auto_next: prefs.auto_next,
            night_mode: prefs.night_mode,
            keys: crate::keys::bindings(&prefs.keys),
            clear_speech: prefs.clear_speech,
            sound_pass_on: prefs.sound_pass_on,
            level_loudness: prefs.level_loudness,
            skip_segments: prefs.skip_segments.clone(),
            sound_device: prefs.sound_device.clone(),
            sound_device_name: prefs.sound_device_name.clone(),
            sound_devices: devices
                .0
                .iter()
                .map(|d| DeviceState {
                    id: d.id.clone(),
                    name: d.name.clone(),
                })
                .collect(),
            system_device: devices.1.clone(),
        };
        let display_state = DisplayState {
            name: display.name.clone(),
            hdr: match display.hdr {
                HdrStatus::Active => "on",
                HdrStatus::Disabled => "off",
                HdrStatus::Unsupported => "unsupported",
            },
            peak: display.luminance.peak_nits,
            min: display.luminance.min_nits,
            headroom: match display.os {
                OsReport::MacOs { edr_now, .. } => edr_now,
                _ => 1.0,
            },
            peak_known: display.luminance.source != LuminanceSource::Assumed,
        };
        let recent: Vec<RecentState> = recent
            .iter()
            .map(|r| RecentState {
                name: r.name.clone(),
                path: r.path.clone(),
                position: r.position,
                duration: r.duration,
            })
            .collect();
        let Some(Playing {
            file_name,
            path,
            status,
            resumed_from,
            skip,
            skipped,
            level_gain,
            level_measuring,
            sleep,
        }) = playing
        else {
            return State {
                file: None,
                path: None,
                recent,
                error: error.map(str::to_string),
                position: 0.0,
                duration: 0.0,
                paused: false,
                ended: false,
                waiting: false,
                resumed_from: None,
                volume,
                muted,
                speed: 1.0,
                subtitle_delay: 0.0,
                picture: PictureState::default(),
                thumbnail: None,
                saved_frames: 0,
                saved_frame: None,
                saved_frame_error: None,
                fullscreen,
                mode: mode_name(mode),
                video: None,
                signal: None,
                sound: None,
                audio_tracks: Vec::new(),
                subtitle_tracks: Vec::new(),
                audio_track: None,
                subtitle_track: None,
                second_subtitle_track: None,
                chapters: Vec::new(),
                chapter: None,
                skip: None,
                skipped: None,
                level_gain: None,
                level_measuring: false,
                sleep: None,
                display: display_state,
                settings,
                queue: None,
                sharing,
            };
        };
        // Said in the settings beside what was chosen, for as long as this film plays so.
        settings.quality_now = status.eased.map(playback::quality_name);

        let video = status.info.as_ref().map(|info| VideoState {
            codec: info.codec.clone(),
            width: info.width,
            height: info.height,
            pixel_aspect: info.pixel_aspect,
            rotation: info.rotation,
            bit_depth: info.bit_depth,
            fps: info.fps,
            primaries: primaries(info.primaries),
            transfer: match info.transfer {
                SourceTransfer::Sdr => "SDR",
                SourceTransfer::Pq => "PQ",
                SourceTransfer::Hlg => "HLG",
            },
            mastering_min: info.mastering_nits.map(|(min, _)| min),
            mastering_max: info.mastering_nits.map(|(_, max)| max),
            max_cll: info.max_cll,
            dolby_vision: info.dolby_vision.map(|dv| {
                if dv.base_layer_compatibility != 0 {
                    format!("{}.{}", dv.profile, dv.base_layer_compatibility)
                } else {
                    dv.profile.to_string()
                }
            }),
            base_layer: info.dolby_vision.and_then(|dv| dv.base_layer()),
            enhancement_layer: info.dolby_vision.is_some_and(|dv| dv.enhancement_layer),
            hardware: info.hardware,
        });

        // Known once a frame has reached the screen.
        let stats = &status.stats;
        let signal = match (
            stats.output_transfer,
            stats.output_primaries,
            &status.output,
        ) {
            (Some(transfer), Some(out_primaries), Some(output)) => Some(SignalState {
                dolby_vision: stats.dolby_vision,
                hdr10_plus: stats.hdr10_plus,
                scene_peak: stats.scene_nits,
                output_transfer: match transfer {
                    Transfer::Sdr => "SDR",
                    Transfer::Pq => "PQ",
                    Transfer::Hlg => "HLG",
                },
                output_primaries: primaries(out_primaries),
                output_bits: stats.output_bits,
                output_peak: stats.output_nits.1,
                passthrough: output.passthrough
                    && transfer != Transfer::Sdr
                    && stats.source_transfer == Some(transfer)
                    && stats.source_primaries == Some(out_primaries),
                expanded: stats.expanded,
                expand_now: stats.expand_nits,
                upscaled: stats.upscaled,
                rtx_upscaling: rtx_state(stats.rtx_upscaled),
                rtx_hdr: rtx_state(stats.rtx_hdr),
                upscaling_slow: status.upscaling_slow,
                interlaced: stats.interlaced,
                in_between: match status.in_between {
                    playback::InBetween::Off => "off",
                    playback::InBetween::On => "on",
                    playback::InBetween::Unsuited => "unsuited",
                    playback::InBetween::TooSlow => "slow",
                    playback::InBetween::Unavailable => "unavailable",
                },
                in_between_every: status.movement_every.max(1),
            }),
            _ => None,
        };

        let sound = status.sound.as_ref().map(|s| SoundState {
            codec: s.track.codec.clone(),
            profile: s.track.profile.clone(),
            layout: s.track.layout.clone(),
            language: s.track.language.clone(),
            sample_rate: s.track.sample_rate,
            channels: s.track.channels,
            device: s.device.device.clone(),
            device_rate: s.device.sample_rate,
            device_channels: s.device.channels,
            passed_on: s.device.passed_on.clone(),
        });

        State {
            file: Some(file_name.to_string()),
            path: path.map(str::to_string),
            recent,
            error: None,
            // Whole tenths: the interface is only told when the time it shows could change.
            position: (status.position * 10.0).floor() / 10.0,
            duration: status.info.as_ref().map_or(0.0, |i| i.duration),
            paused: status.paused,
            ended: status.ended,
            waiting: status.waiting,
            resumed_from,
            volume: status.volume,
            muted: status.muted,
            speed: status.speed,
            // Whole hundredths: the steps the keys take are tenths.
            subtitle_delay: (status.subtitle_delay * 100.0).round() / 100.0,
            picture: PictureState {
                shape: status.picture.shape.unwrap_or(0.0),
                cut: status.picture.cut.unwrap_or(0.0),
                fill: status.picture.fill,
            },
            thumbnail: status.thumbnail.as_ref().map(|(at, path)| ThumbnailState {
                at: *at,
                path: path.clone(),
            }),
            saved_frames: status.saved_frames,
            saved_frame: status.saved_frame.clone().and_then(Result::ok),
            saved_frame_error: status.saved_frame.clone().and_then(Result::err),
            fullscreen,
            mode: mode_name(status.mode),
            video,
            signal,
            sound,
            audio_tracks: track_states(&status.tracks, bsv_engine::TrackKind::Audio),
            subtitle_tracks: track_states(&status.tracks, bsv_engine::TrackKind::Subtitle),
            audio_track: status.audio_track,
            subtitle_track: status.subtitle_track,
            second_subtitle_track: status.second_subtitle_track,
            chapters: status
                .chapters
                .iter()
                .map(|c| ChapterState {
                    start: c.start,
                    title: c.title.clone(),
                })
                .collect(),
            chapter: crate::chapters::current(&status.chapters, status.position),
            skip,
            skipped,
            // Tenths: the note says it to one place.
            // A stream handed on undecoded is as loud as it was made: nothing is evened out.
            level_gain: level_gain
                .filter(|_| {
                    status
                        .sound
                        .as_ref()
                        .is_none_or(|s| s.device.passed_on.is_none())
                })
                .map(|g| (g * 10.0).round() / 10.0),
            level_measuring,
            sleep,
            display: display_state,
            settings,
            queue,
            sharing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_with_paths_take_one_to_a_line() {
        let Some(Request::Open(paths)) = parse("open /films/a b.mkv\n/films/c.mkv") else {
            panic!("not read as an open");
        };
        assert_eq!(paths, ["/films/a b.mkv", "/films/c.mkv"]);
        assert!(parse("open ").is_none());
        assert!(matches!(parse("queue-move 3 0"), Some(Request::Move(3, 0))));
        assert!(matches!(parse("queue-play 2"), Some(Request::Play(2))));
        assert!(parse("queue-play two").is_none());
        assert!(matches!(parse("next"), Some(Request::Next)));
        assert!(matches!(
            parse("chapter-previous"),
            Some(Request::Chapter(-1))
        ));
        assert!(matches!(parse("skip-next"), Some(Request::Skip(1))));
        assert!(matches!(parse("speed-by -0.25"), Some(Request::SpeedBy(d)) if d == -0.25));
        assert!(matches!(
            parse("subtitle-delay -1.5"),
            Some(Request::Player(Command::SetSubtitleDelay(d))) if d == -1.5
        ));
    }
}

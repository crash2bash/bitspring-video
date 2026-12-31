//! Playback: three threads behind the window.
//!
//! - the reading thread takes packets from the file, decodes sound straight into the output
//!   device's buffer and passes video packets on;
//! - the video thread decodes pictures;
//! - the render thread shows the picture that belongs to the current time.
//!
//! Time comes from the sound device (see `bsv_audio`), so the picture follows the sound. A file
//! without sound, or a machine without an output device, falls back to the system clock.
//!
//! The sound may also come from a file next to the video (a dubbing kept beside it). The
//! reading thread then reads two files: the video's as before, without its sound, and the
//! sound file as fast as the device takes sound, both from the same place after every seek.
//!
//! The video may also be a stream: an address on this machine at which another program serves
//! a file it is still downloading (see `stream`). Reading it can wait, for as long as the
//! data takes to arrive. Time then stands still and the state says "waiting" (see
//! [`Status::waiting`]); a seek, or closing the player, calls the wait off.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{
    Receiver, Sender, SyncSender, TryRecvError, TrySendError, channel, sync_channel,
};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use bsv_audio::AudioOutput;
use bsv_display::Display;
use bsv_display::expand::{AutoHdr, Scene};
use bsv_display::policy::{HdrMode, Output, plan_with};

use crate::language;
use crate::sidecars::{self, Sidecar};
use crate::standing::{Standing, Turn};
use crate::strain::Verdict;
use bsv_engine::{
    Adjustment, AudioDecoder, AudioInfo, Between, Chapter, Decoded, Frame, Gpu, Home,
    Interpolation, Interpolator, Loopback, MediaInfo, Noted, Packet, Pull, Quality, Read,
    RenderStats, RenderStatus, Source, Still, SubtitleDecoder, SubtitleEvent, SubtitleKind,
    SubtitleStyle, Tempo, Track, TrackKind, Upscaler, VideoDecoder,
};

/// A rendering quality by the name the settings know it by.
pub fn quality_name(quality: Quality) -> &'static str {
    match quality {
        Quality::High => "high",
        Quality::Balanced => "balanced",
        Quality::Fast => "fast",
    }
}

/// Decoded frames waiting for the renderer. A 4K 10-bit frame is about 25 MB.
fn frames_ahead(width: u32, height: u32, fps: f64, hardware: bool) -> usize {
    // Four frames of 24 fps cinema already cover more time than eight at
    // 60 fps. Keep the extra runway for high rates and software decoding.
    if cfg!(target_os = "macos")
        && hardware
        && width.saturating_mul(height) >= 3840 * 1600
        && (1.0..=30.0).contains(&fps)
    {
        4
    } else {
        8
    }
}
/// Compressed video kept ahead of the decoder, in seconds of content. It also bounds how far
/// apart a file may store a moment's picture and its sound before one of them runs dry.
const VIDEO_PACKETS_AHEAD: f64 = 1.5;
/// The speeds playback can go at.
pub const MIN_SPEED: f64 = 0.5;
pub const MAX_SPEED: f64 = 2.0;
/// The furthest subtitles can be moved either way, in seconds. Shown early, they have to be
/// read that much ahead: at 4K a minute of video packets is a few hundred megabytes.
pub const MAX_SUBTITLE_DELAY: f64 = 30.0;
/// Sound made faster or slower is heard this much of the film early: the change of speed
/// lays its pieces down where they fit best, a little ahead of where they belong. Measured
/// with `scripts/sync-check.sh` (beep against flash, against -5 ms at normal speed): -36 ms at
/// 0.5x, -20 at 0.75x, -10 at 1.25x and 1.5x, -9 at 2x, which is about this much of the
/// film's time, heard at each speed.
const TEMPO_LEAD: f64 = 0.012;
/// Longest stretch of silence inserted when a sound track starts later than the picture.
const MAX_LEADING_SILENCE: f64 = 10.0;
/// Decoded sound the reading thread may hold beyond what the device's own buffer takes, in
/// seconds. The device takes nothing until the first picture is on screen, and a decoder may
/// want a second or more of the file before it gives that picture: the sound stored alongside
/// has to go somewhere meanwhile, or the reading stops and the picture never comes.
const SOUND_WAITING: f64 = 20.0;
/// Sound from a file next to the video kept decoded beyond the device's own buffer, in seconds.
const SOUND_AHEAD: f64 = 1.0;
/// A read of a stream that has gone on this long is waiting for data, not merely reading.
const WAITING_AFTER: Duration = Duration::from_millis(500);
/// Video read ahead, in seconds of content, before a stream that ran dry plays on. Less, and
/// a download that only just keeps up would stop the picture again at once.
const ENOUGH_TO_GO_ON: f64 = 1.0;

/// What is played.
#[derive(Clone, Debug, PartialEq)]
pub enum Opened {
    /// A file on this machine, by its path.
    File(String),
    /// A video another program on this machine is still downloading, by the address it is
    /// served at. It is not a path: nothing is looked for beside it.
    Stream(Loopback),
    /// A film on a computer of the home network that the person has approved, which serves
    /// it for a television to play (see `share`). Read like a stream: what the network has
    /// not delivered yet is waited for.
    Shared(Home),
}

impl Opened {
    /// The file's path; `None` for a stream.
    pub fn file(&self) -> Option<&str> {
        match self {
            Opened::File(path) => Some(path),
            Opened::Stream(_) | Opened::Shared(_) => None,
        }
    }
}

pub struct Options {
    pub opened: Opened,
    pub hardware: bool,
    pub mode: HdrMode,
    /// SDR shown as HDR, its highlights raised: off, or how far.
    pub auto_hdr: AutoHdr,
    /// Apply a Dolby Vision file's RPU, or show its base layer as the plain signal it also is.
    pub dolby_vision: bool,
    pub quality: Quality,
    /// The neural network that doubles pictures smaller than the window, when one is chosen.
    pub upscaler: Option<Upscaler>,
    /// The file compiled shaders are kept in between runs, if any.
    pub shader_cache: Option<std::path::PathBuf>,
    /// How frames in between are made (25 pictures a second become 50), when they are.
    pub interpolation: Option<Interpolation>,
    /// How far the pictures drawn between two follow the movement, where the renderer draws
    /// them ([`Interpolation::Motion`]): 1 all the way, 0 not at all. See [`crate::motion`].
    pub smoothness: f64,
    /// Extra libplacebo options, "key=value,key=value".
    pub renderer_options: String,
    /// Where to begin, in seconds.
    pub start: f64,
    pub sound: bool,
    /// Seconds to hold the picture back against the sound: positive when the sound arrives
    /// late (a TV or receiver that delays it).
    pub audio_delay: f64,
    /// How fast to play: 1 as made, 1.5 half as fast again. The sound keeps its pitch.
    pub speed: f64,
    /// Seconds subtitles are shown after the moment they are timed for (negative: before).
    pub subtitle_delay: f64,
    /// How the picture is placed in the window.
    pub picture: Picture,
    /// Loud passages brought down towards the speech.
    pub night: bool,
    /// Voices louder when channels are folded down.
    pub clear_speech: bool,
    /// Hand a Dolby stream to the output as it lies in the file, where the output takes one
    /// (Android: a television or a receiver that decodes it, which keeps Dolby Atmos).
    pub pass_on: bool,
    /// The sound output to play through, by its id; `None` for the one the system uses.
    pub sound_device: Option<String>,
    /// 0.0 to 1.0.
    pub volume: f32,
    pub muted: bool,
    /// Pixels at the bottom of the window that subtitles start out clear of.
    pub subtitle_lift: f32,
    /// Subtitle text size, 1.0 as styled; and how bright subtitle white is, in cd/m².
    pub subtitle_scale: f32,
    pub subtitle_nits: f32,
    pub subtitle_style: SubtitleStyle,
    pub adjustment: Adjustment,
    /// Languages to choose tracks by, as ISO 639 codes. Empty: sound as the file prefers,
    /// subtitles only when forced.
    pub audio_language: String,
    pub subtitle_language: String,
    /// Tracks chosen by hand the last time this file was played, by stream number; for
    /// subtitles `Some(None)` is "off". They come before the languages above.
    pub audio_track: Option<i32>,
    pub subtitles: Option<Option<i32>>,
    /// The language of the text track shown at the top as well, kept from the last file;
    /// empty for none.
    pub second_subtitle_language: String,
    /// The sound file to play instead of the video's own sound, by its place against the
    /// video (see [`Sidecar::place`]): the one chosen for this file before, or for the last
    /// file played from its folder.
    pub sound_place: Option<String>,
    /// The video's own sound was chosen by hand, here or for the last file of its folder: no
    /// sound file is put on in its place for the language's sake.
    pub own_sound: bool,
}

pub enum Command {
    Quit,
    Resize(u32, u32),
    /// Pixels per unit of the application's panel (Windows, composed into an application).
    Scale(f32),
    /// The user's pause, set or lifted. A film that is held as well stays still when it
    /// is lifted, until the hold is over.
    TogglePause,
    /// Paused, whatever it was: for what pauses by itself (the sleep timer), which may
    /// only know late whether the user has paused already and must not undo that. Said
    /// of a film that is paused it changes nothing.
    Pause,
    /// Hold the film still, picture and sound, while the display changes its refresh rate
    /// and shows nothing (`true`), or let it go again (`false`). This is no pause: what
    /// the user has asked for is left as it is, and is what the film does once let go.
    /// Said twice it is done once.
    HoldForDisplay(bool),
    SeekBy(f64),
    SeekTo(f64),
    /// The window is on this display now, or the display's state changed.
    Display(Box<Display>),
    CycleHdrMode,
    VolumeBy(f32),
    SetVolume(f32),
    ToggleMute,
    SetHdrMode(HdrMode),
    /// Show SDR as HDR with its highlights raised, or as it is.
    SetAutoHdr(AutoHdr),
    /// Play another sound track, by its stream number.
    SelectAudio(i32),
    /// Show this subtitle track, or none.
    SelectSubtitle(Option<i32>),
    /// Show this track of text at the top as well, or none there.
    SelectSecondSubtitle(Option<i32>),
    /// Keep subtitles clear of this many pixels at the bottom (the controls are showing there).
    SubtitleLift(f32),
    /// How subtitles are shown: colour and background of plain text, height, the black bars.
    SubtitleStyle(SubtitleStyle),
    /// The picture's brightness, contrast and saturation.
    SetAdjustment(Adjustment),
    /// Subtitle text size (1.0 as styled) and white level in cd/m².
    SubtitleLook {
        scale: f32,
        nits: f32,
    },
    SetQuality(Quality),
    SetUpscaler(Option<Upscaler>),
    SetInterpolation(Option<Interpolation>),
    SetSmoothness(f64),
    /// Play a Dolby Vision file as Dolby Vision, or as the plain signal its base layer is.
    SetDolbyVision(bool),
    /// Seconds to hold the picture back against the sound.
    SetAudioDelay(f64),
    /// Play this many times as fast (1 as made).
    SetSpeed(f64),
    /// Show subtitles this many seconds after the moment they are timed for (negative: before).
    SetSubtitleDelay(f64),
    /// One picture on (1) or back (-1), paused.
    Step(i32),
    /// Place the picture in the window this way.
    SetPicture(Picture),
    /// Bring loud passages down towards the speech, or not.
    SetNight(bool),
    /// Fold 5.1 down with the voices louder, or as usual.
    SetClearSpeech(bool),
    /// Hand a Dolby stream to the output undecoded where it takes one, or decode it here.
    SetPassOn(bool),
    /// Play the whole file this many dB louder (negative: quieter), to even it out with
    /// others. Reached gradually.
    SetLevel(f64),
    /// How loud as a share of the volume, 0 to 1: the sleep timer fading the sound out.
    SetFade(f32),
    /// Play through this sound output from here on (by its id), or through the system's.
    SetSoundDevice(Option<String>),
    /// Show the subtitles of this file, which may be anywhere: it was opened by hand.
    AddSubtitles(String),
    /// Play the sound of this file with the picture; it too was opened by hand.
    AddSound(String),
}

/// The sound track and the device it plays on.
#[derive(Clone, PartialEq)]
pub struct Sound {
    pub track: AudioInfo,
    pub device: bsv_audio::Format,
}

#[derive(Clone, Default)]
pub struct Status {
    pub position: f64,
    /// The user has it paused. A film can stand still without that: see [`held`](Self::held).
    pub paused: bool,
    /// It is held still for the display ([`Command::HoldForDisplay`]), whether paused or
    /// not, and plays on by itself when let go unless it is paused.
    pub held: bool,
    pub ended: bool,
    pub info: Option<MediaInfo>,
    pub stats: RenderStats,
    pub mode: HdrMode,
    pub output: Option<Output>,
    pub sound: Option<Sound>,
    /// Every sound and subtitle track in the file.
    pub tracks: Vec<Track>,
    /// The file's chapters, in order; empty when it has fewer than two.
    pub chapters: Vec<Chapter>,
    pub audio_track: Option<i32>,
    pub subtitle_track: Option<i32>,
    /// The track shown at the top as well, in another language.
    pub second_subtitle_track: Option<i32>,
    /// For each sound track that is a file next to the video, its place against the video.
    /// Empty for a file opened by hand, which the next episode has no counterpart of.
    pub sound_places: Vec<(i32, String)>,
    /// 0.0 to 1.0.
    pub volume: f32,
    pub muted: bool,
    /// How fast it plays, 1 as made.
    pub speed: f64,
    /// Seconds subtitles are shown late (negative: early).
    pub subtitle_delay: f64,
    pub picture: Picture,
    pub night: bool,
    /// The latest small picture asked for over the seek bar: its time, and the PNG it is in.
    pub thumbnail: Option<(f64, String)>,
    /// The frames saved whole so far, and where the last went (or why it could not be).
    pub saved_frames: u32,
    pub saved_frame: Option<Result<String, String>>,
    /// Gaps in the sound since the start: the device wanted samples that were not ready.
    pub underruns: u64,
    /// Whether frames in between are being made for this video, and what one takes to make,
    /// in milliseconds.
    pub in_between: InBetween,
    pub in_between_ms: f32,
    /// The way asked for is the one where the renderer draws the pictures between two from
    /// the movement found between them ([`Interpolation::Motion`]): `in_between_ms` is then
    /// what finding it takes, and no frame is added to the video's own.
    pub movement_followed: bool,
    /// At every which refresh of the display a picture between two is then drawn anew: 1
    /// for each, more once the GPU has shown it has no time for that.
    pub movement_every: u32,
    /// Pictures drawn during the last second: the video's own and those made in between.
    pub pictures: u32,
    /// What drawing a picture takes on the GPU, in milliseconds: the longest of the last second.
    pub picture_gpu_ms: f32,
    /// Refreshes of the display that came and went while a picture was still being drawn,
    /// since the start: the GPU is not keeping up.
    pub late: u64,
    /// The upscaling network was switched off for this file: with it the GPU went on missing
    /// refreshes (see `strain`).
    pub upscaling_slow: bool,
    /// The quality this film is drawn at, when that is lower than the one asked for: the
    /// GPU kept missing refreshes at the one asked for.
    pub eased: Option<Quality>,
    /// A stream is waiting for data that has not been downloaded yet: to open, to show the
    /// first picture after a seek, or to go on from where the picture ran dry. Playback is
    /// neither paused nor failed, and goes on by itself when the data arrives.
    pub waiting: bool,
    /// Set when playback cannot go on; the thread has stopped.
    pub error: Option<String>,
}

impl Status {
    /// The film's time is not running because it is paused or held: for whoever has to
    /// know that it really stands, and not what the user asked for.
    pub fn stands(&self) -> bool {
        self.paused || self.held
    }
}

pub struct Player {
    commands: Sender<Command>,
    status: Arc<Mutex<Status>>,
    thread: Option<JoinHandle<()>>,
    /// Pictures taken apart from playback, on a thread of their own.
    stills: Option<Sender<StillJob>>,
    stills_thread: Option<JoinHandle<()>>,
    /// The folder the small pictures are kept in, made for this player and removed with it.
    thumbnails: Option<std::path::PathBuf>,
    /// Set when the player is being closed: a stream's read that is waiting gives up.
    gone: Arc<AtomicBool>,
    /// Set while the display is changing its rate (see [`Player::display_changing`]).
    away: Arc<AtomicBool>,
    /// When a stream began to be opened; `None` for a file.
    stream_since: Option<Instant>,
}

/// How the picture is placed in the window.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Picture {
    /// Width over height to show it at; `None` for its own.
    pub shape: Option<f64>,
    /// A shape to cut it down to: 2.39 takes away the bars above and below a scope film.
    pub cut: Option<f64>,
    /// Fill the window, cutting what does not fit.
    pub fill: bool,
}

enum StillJob {
    /// A small picture for over the seek bar, near this time.
    Thumbnail(f64),
    /// The picture on screen at this time, whole, to this file.
    Save(f64, std::path::PathBuf),
}

/// Width of the small pictures over the seek bar, in pixels: twice what they are shown at.
const THUMBNAIL_WIDTH: u32 = 320;

/// The thread that takes pictures apart from playback. Small ones are made from the keyframe
/// before the time asked for and kept in `folder` for as long as the file is open; only the
/// latest one asked for is made, the pointer having moved on from the others.
fn stills_loop(
    path: String,
    folder: Option<std::path::PathBuf>,
    jobs: Receiver<StillJob>,
    status: Arc<Mutex<Status>>,
) {
    let mut still: Option<Still> = None;
    let mut waiting: VecDeque<StillJob> = VecDeque::new();
    loop {
        if waiting.is_empty() {
            // A short burst of hovering shares a decoder. Afterwards give
            // the frame pool back even if this movie stays open for hours.
            if still.is_some() {
                match jobs.recv_timeout(Duration::from_secs(10)) {
                    Ok(job) => waiting.push_back(job),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        still = None;
                        continue;
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                }
            } else {
                match jobs.recv() {
                    Ok(job) => waiting.push_back(job),
                    Err(_) => return,
                }
            }
        }
        while let Ok(job) = jobs.try_recv() {
            waiting.push_back(job);
        }
        // A frame to save is never passed over; of the small ones, only the last counts.
        let job = match waiting.iter().position(|j| matches!(j, StillJob::Save(..))) {
            Some(at) => waiting.remove(at).expect("there"),
            None => {
                let last = waiting.pop_back().expect("there");
                waiting.clear();
                last
            }
        };
        // A cached hover after an idle timeout needs no decoder at all.
        let thumbnail = if let StillJob::Thumbnail(at) = job {
            let Some(folder) = &folder else { continue };
            let file = folder.join(format!("{}.png", (at * 10.0).round() as i64));
            if file.exists() {
                status.lock().unwrap().thumbnail = Some((at, file.to_string_lossy().into_owned()));
                continue;
            }
            Some(file)
        } else {
            None
        };
        if still.is_none() {
            match Still::open(&path) {
                Ok(opened) => still = Some(opened),
                Err(e) => {
                    eprintln!("[warn] no pictures can be taken from the file: {e}");
                    // Answer what is asked all the same, so nobody waits for it.
                    if let StillJob::Save(..) = job {
                        let mut s = status.lock().unwrap();
                        s.saved_frames += 1;
                        s.saved_frame = Some(Err(e.to_string()));
                    }
                    continue;
                }
            }
        }
        let still = still.as_mut().expect("opened");
        match job {
            StillJob::Thumbnail(at) => {
                let file = thumbnail.expect("thumbnail path");
                if still.save(at, Some(THUMBNAIL_WIDTH), false, &file).is_ok() {
                    status.lock().unwrap().thumbnail =
                        Some((at, file.to_string_lossy().into_owned()));
                }
            }
            StillJob::Save(at, file) => {
                let saved = file
                    .parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .map_err(|e| e.to_string())
                    .and_then(|()| still.save(at, None, true, &file).map_err(|e| e.to_string()))
                    .map(|()| file.to_string_lossy().into_owned());
                match &saved {
                    Ok(path) => println!("Saved:   {path}"),
                    Err(e) => eprintln!("[warn] the frame was not saved: {e}"),
                }
                let mut s = status.lock().unwrap();
                s.saved_frames += 1;
                s.saved_frame = Some(saved);
            }
        }
    }
}

struct LayerPtr(*mut c_void);
// SAFETY: the layer is only used by the render thread; `Player::start`'s caller keeps it alive.
unsafe impl Send for LayerPtr {}

/// Where the picture is drawn.
enum Target {
    /// A `CAMetalLayer` (the Mac) or a window handle (Windows).
    #[cfg(not(target_os = "android"))]
    Surface(LayerPtr),
    /// Android: the window the device's decoder draws into, and the see-through one above it
    /// for subtitles (null for none). Both `ANativeWindow*`.
    #[cfg(target_os = "android")]
    Windows(LayerPtr, LayerPtr),
    /// A swapchain of the renderer's own making, for an application that composes its own
    /// window. `adopt` is called with it (an `IDXGISwapChain1*`, as an address) once it exists.
    #[cfg(windows)]
    Composition(Box<dyn FnOnce(usize) + Send>),
}

impl Player {
    /// Android: start playing into the window the device's decoder is to draw in, with
    /// subtitles in a see-through window above it (null for none). Both are `ANativeWindow*`;
    /// `size` is the overlay's, in pixels.
    ///
    /// # Safety
    /// Both windows must stay alive until the returned `Player` is dropped.
    #[cfg(target_os = "android")]
    pub unsafe fn start_in_windows(
        video: *mut c_void,
        overlay: *mut c_void,
        size: (u32, u32),
        display: Display,
        options: Options,
    ) -> Player {
        Player::spawn(
            Target::Windows(LayerPtr(video), LayerPtr(overlay)),
            size,
            display,
            options,
        )
    }

    /// Start playing into a `CAMetalLayer` (the Mac) or a window, by its handle (Windows).
    ///
    /// # Safety
    /// `layer` must stay alive until the returned `Player` is dropped.
    #[cfg(not(target_os = "android"))]
    pub unsafe fn start(
        layer: *mut c_void,
        size: (u32, u32),
        display: Display,
        options: Options,
    ) -> Player {
        Player::spawn(Target::Surface(LayerPtr(layer)), size, display, options)
    }

    /// Start playing into a swapchain that the player makes and the application shows:
    /// `adopt` receives it (an `IDXGISwapChain1*`, as an address) from the render thread.
    #[cfg(windows)]
    pub fn start_composed(
        size: (u32, u32),
        display: Display,
        options: Options,
        adopt: impl FnOnce(usize) + Send + 'static,
    ) -> Player {
        Player::spawn(Target::Composition(Box::new(adopt)), size, display, options)
    }

    fn spawn(target: Target, size: (u32, u32), display: Display, options: Options) -> Player {
        let (commands, rx) = channel();
        let status = Arc::new(Mutex::new(Status {
            mode: options.mode,
            volume: options.volume,
            muted: options.muted,
            speed: options.speed,
            subtitle_delay: options.subtitle_delay,
            picture: options.picture,
            night: options.night,
            ..Status::default()
        }));
        // Pictures apart from playback are taken from a file only. From a stream each one
        // would send the download off to another part of the video, away from what is playing.
        let (mut stills, mut stills_thread, mut thumbnails) = (None, None, None);
        if let Some(path) = options.opened.file() {
            let (jobs_tx, jobs) = channel();
            thumbnails = thumbnail_folder();
            let path = path.to_string();
            let status = status.clone();
            let folder = thumbnails.clone();
            stills = Some(jobs_tx);
            stills_thread = thread::Builder::new()
                .name("stills".into())
                .spawn(move || stills_loop(path, folder, jobs, status))
                .ok();
        }
        let stream_since = options.opened.file().is_none().then(Instant::now);
        let gone = Arc::new(AtomicBool::new(false));
        let away = Arc::new(AtomicBool::new(false));
        let shared = status.clone();
        // What the render thread is told without a command: that the player is closing,
        // and that the display is changing its rate.
        let told = (gone.clone(), away.clone());
        let thread = thread::Builder::new()
            .name("render".into())
            .spawn(move || {
                if let Err(e) = render_loop(target, size, display, options, rx, &shared, told) {
                    shared.lock().unwrap().error = Some(e.to_string());
                }
            })
            .expect("spawn the render thread");
        Player {
            commands,
            status,
            thread: Some(thread),
            stills,
            stills_thread,
            thumbnails,
            gone,
            away,
            stream_since,
        }
    }

    /// The display is about to change its refresh rate, and goes dark while it does: the
    /// refreshes that pass until [`Command::Display`] tells of the new rate are not counted
    /// as pictures drawn late ([`Status::late`]).
    pub fn display_changing(&self) {
        self.away.store(true, Ordering::Relaxed);
    }

    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    /// Ask for a small picture of the video near `seconds`, for over the seek bar. It turns
    /// up in [`Status::thumbnail`]. Times are taken in steps (a three-hundredth of the film,
    /// at least a second), so that pictures already made serve again.
    pub fn thumbnail(&self, seconds: f64) {
        let duration = self.status().info.map_or(0.0, |i| i.duration);
        let step = (duration / 300.0).max(1.0);
        let at = ((seconds / step).round() * step).clamp(0.0, duration.max(0.0));
        if let Some(stills) = &self.stills {
            let _ = stills.send(StillJob::Thumbnail(at));
        }
    }

    /// Save the picture on screen now, whole, as a PNG in `file`. How that went turns up in
    /// [`Status::saved_frame`].
    pub fn save_frame(&self, file: std::path::PathBuf) {
        let at = self.status().position;
        match &self.stills {
            Some(stills) => {
                let _ = stills.send(StillJob::Save(at, file));
            }
            // Answered all the same, so that nobody waits for it.
            None => {
                let mut s = self.status.lock().unwrap();
                s.saved_frames += 1;
                s.saved_frame = Some(Err(
                    "a frame cannot be saved from a video that is still being downloaded".into(),
                ));
            }
        }
    }

    pub fn status(&self) -> Status {
        let mut status = self.status.lock().unwrap().clone();
        // A stream that is taking long to open has no playback to say so yet.
        if let Some(since) = self.stream_since
            && status.info.is_none()
            && status.error.is_none()
            && since.elapsed() >= WAITING_AFTER
        {
            status.waiting = true;
        }
        status
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // First of all: the render thread may be waiting for a stream to open, and would
        // not hear the command.
        self.gone.store(true, Ordering::Relaxed);
        self.send(Command::Quit);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.stills = None;
        if let Some(thread) = self.stills_thread.take() {
            let _ = thread.join();
        }
        if let Some(folder) = self.thumbnails.take() {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

/// A new folder for the small pictures over the seek bar, among the system's temporary files:
/// under a name nobody could have guessed and made beforehand, readable by this user alone.
/// A folder that is there already is never used. `None` when none could be made: the seek
/// bar then goes without pictures.
fn thumbnail_folder() -> Option<std::path::PathBuf> {
    use std::hash::{BuildHasher, Hasher};
    for _ in 0..8 {
        // Seeded afresh by the system for every hasher: as good as random for a name.
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u32(std::process::id());
        let name = format!("bitspring-video-{:016x}", hasher.finish());
        let folder = std::env::temp_dir().join(name);
        // Changed only where folders have Unix permissions.
        #[allow(unused_mut)]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        if builder.create(&folder).is_ok() {
            return Some(folder);
        }
    }
    None
}

// ---- Time -----------------------------------------------------------------------------------

/// A clock that can be stopped and set: the time reference when there is no sound.
struct SystemClock {
    base: f64,
    running_since: Option<Instant>,
    /// Seconds of media in each second that passes.
    speed: f64,
}

impl SystemClock {
    fn stopped_at(position: f64, speed: f64) -> SystemClock {
        SystemClock {
            base: position,
            running_since: None,
            speed,
        }
    }

    fn position(&self) -> f64 {
        self.base
            + self
                .running_since
                .map_or(0.0, |t| t.elapsed().as_secs_f64() * self.speed)
    }

    fn stop(&mut self) {
        self.base = self.position();
        self.running_since = None;
    }

    fn run(&mut self) {
        if self.running_since.is_none() {
            self.running_since = Some(Instant::now());
        }
    }
}

/// Playback time: the sound device's when there is sound, the system's otherwise.
struct Timeline {
    sound: Option<(bsv_audio::Clock, bsv_audio::Controls)>,
    system: SystemClock,
    /// Time stands at `floor`: paused, or waiting for the first picture after a seek.
    held: bool,
    /// Time never runs behind this: the seek target, or the moment of the last pause.
    floor: f64,
    audio_delay: f64,
    /// Seconds of media in each second that passes: the speed the sound was last set to.
    speed: f64,
}

impl Timeline {
    fn position(&self) -> f64 {
        if self.held {
            return self.floor;
        }
        match &self.sound {
            // No reading yet means the sound for this position is still on its way.
            Some((clock, _)) => clock.position().map_or(self.floor, |p| {
                (p - self.audio_delay * self.speed).max(self.floor)
            }),
            None => self.system.position(),
        }
    }

    fn run(&mut self) {
        self.held = false;
        if let Some((_, controls)) = &self.sound {
            controls.set_playing(true);
        }
        self.system.run();
    }

    fn hold(&mut self) {
        self.floor = self.position();
        self.held = true;
        if let Some((_, controls)) = &self.sound {
            controls.set_playing(false);
        }
        self.system.stop();
    }

    fn jump(&mut self, to: f64) {
        self.hold();
        self.floor = to;
        self.system = SystemClock::stopped_at(to, self.speed);
    }

    /// A sound device was opened after playback began (the video has no sound of its own,
    /// and a sound file was put on): from now on time is the device's.
    fn adopt(&mut self, clock: bsv_audio::Clock, controls: bsv_audio::Controls) {
        controls.set_playing(!self.held);
        self.sound = Some((clock, controls));
    }
}

// ---- Between the threads --------------------------------------------------------------------

/// What has come of asking for frames in between, for the video that is open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InBetween {
    /// Not asked for.
    #[default]
    Off = 0,
    /// Every pair of neighbouring pictures of one shot gets a third between them.
    On = 1,
    /// This video is not of a kind the chosen method takes: too large, more than 8 bits,
    /// or already at more than 30 pictures a second.
    Unsuited = 2,
    /// Making one took longer than this machine has between two pictures: given up, so that
    /// the video itself keeps its pace.
    TooSlow = 3,
    /// The method did not start on this machine at all: the neural network without a
    /// graphics card that runs it.
    Unavailable = 4,
}

const NOT_DRAWN_BEHIND: u8 = 1;
const NOT_DRAWN_CANNOT: u8 = 2;

/// Whether the renderer is to draw the pictures between two: asked for, and followed at all
/// (at none of the way there is nothing to draw).
fn motion_drawn(method: Option<Interpolation>, smoothness: f64) -> bool {
    method == Some(Interpolation::Motion) && smoothness > 0.0
}

/// State every thread reads: which seek is current, and whether to stop.
struct Shared {
    generation: AtomicU64,
    quit: AtomicBool,
    /// The method asked for (an [`Interpolation`] as a number, 0 for none): the render thread
    /// sets it, the video thread follows.
    interpolation: AtomicU8,
    /// What the video thread made of it: an [`InBetween`], and milliseconds as `f32` bits.
    in_between: AtomicU8,
    in_between_ms: AtomicU32,
    /// The render thread does not draw the pictures between two ([`Interpolation::Motion`]),
    /// so the video thread need not find the movement: [`NOT_DRAWN_BEHIND`], the GPU has no
    /// time for them often enough to be worth it; [`NOT_DRAWN_CANNOT`], the renderer cannot
    /// draw them here at all. 0 while it does.
    not_drawn: AtomicU8,
    /// Counts the times the setting was asked for anew after the video thread had given it
    /// up: the video thread then opens its maker again even though the setting is the same.
    in_between_retry: AtomicU32,
    /// How fast to play, as `f64` bits: the reading thread sets the sound to it after a jump.
    speed: AtomicU64,
    /// Seconds of video read ahead beyond the usual, as `f64` bits: subtitles shown early
    /// have to have been read that much earlier.
    read_ahead: AtomicU64,
    /// Night mode, which the reading thread puts on the sound after a jump.
    night: AtomicBool,
    /// Clear speech, likewise.
    clear_speech: AtomicBool,
    /// The user lets a stream be handed to the output undecoded.
    pass_on: AtomicBool,
    /// The output was offered one and would not have it: not offered again for this file,
    /// or every seek would stop the sound to ask.
    pass_on_refused: AtomicBool,
    /// The refusal came from the output saying it takes no such stream, which it may say
    /// otherwise later (see [`offer_again`]), not from its losing the stream again and again.
    pass_on_retry: AtomicBool,
    /// An output that took the stream undecoded was lost, most likely to the television
    /// renegotiating HDMI for a new refresh rate or HDR: until this moment (in milliseconds
    /// since `began`; 0 for none) an output opened may wait for what is connected to say again
    /// that it takes the stream (see [`PASS_ON_SETTLING`]).
    pass_on_settling_until: AtomicU64,
    /// The seek the reading thread has got to: behind `generation` while a newer one is on
    /// its way to it.
    reading_for: AtomicU64,
    /// When the read or the seek now going on began, in milliseconds since `began` and one
    /// more; 0 while the reading thread is not inside one.
    reading_since: AtomicU64,
    /// The reading thread has nothing more to read until it is sent somewhere else: it is
    /// at the end of the file, or the reading failed.
    read_out: AtomicBool,
    began: Instant,
}

impl Shared {
    fn new(interpolation: Option<Interpolation>) -> Shared {
        Shared {
            generation: AtomicU64::new(0),
            quit: AtomicBool::new(false),
            interpolation: AtomicU8::new(interpolation.map_or(0, |i| i as u8)),
            in_between: AtomicU8::new(0),
            in_between_ms: AtomicU32::new(0),
            not_drawn: AtomicU8::new(0),
            in_between_retry: AtomicU32::new(0),
            speed: AtomicU64::new(1.0f64.to_bits()),
            read_ahead: AtomicU64::new(0.0f64.to_bits()),
            night: AtomicBool::new(false),
            clear_speech: AtomicBool::new(false),
            pass_on: AtomicBool::new(false),
            pass_on_refused: AtomicBool::new(false),
            pass_on_retry: AtomicBool::new(false),
            pass_on_settling_until: AtomicU64::new(0),
            reading_for: AtomicU64::new(0),
            reading_since: AtomicU64::new(0),
            read_out: AtomicBool::new(false),
            began: Instant::now(),
        }
    }

    fn speed(&self) -> f64 {
        f64::from_bits(self.speed.load(Ordering::Relaxed))
    }

    /// Whether sound may be handed to the output undecoded now: the user lets it, the output
    /// has not refused, and nothing is asked of the sound that only decoding it here can do
    /// (another speed, night sound).
    #[cfg(target_os = "android")]
    fn passes_on(&self) -> bool {
        self.pass_on.load(Ordering::Relaxed)
            && !self.pass_on_refused.load(Ordering::Relaxed)
            && !self.night.load(Ordering::Relaxed)
            && (self.speed() - 1.0).abs() < 1e-3
    }

    /// What the reading thread is doing is no longer wanted: the player is closing, or a
    /// newer seek has been asked for than the one it is reading for. A stream's read asks
    /// this while it waits for data, and gives up on a yes: the command that is on its way
    /// would otherwise wait behind a download.
    fn overtaken(&self) -> bool {
        self.quit.load(Ordering::Relaxed)
            || self.generation.load(Ordering::Relaxed) != self.reading_for.load(Ordering::Relaxed)
    }

    /// Run a read or a seek of the source, keeping note of when it began.
    fn timed<T>(&self, work: impl FnOnce() -> T) -> T {
        let now = self.began.elapsed().as_millis() as u64 + 1;
        self.reading_since.store(now, Ordering::Relaxed);
        let done = work();
        self.reading_since.store(0, Ordering::Relaxed);
        done
    }

    /// The read or the seek going on has taken long enough to be a wait for data.
    fn read_waiting(&self) -> bool {
        let since = self.reading_since.load(Ordering::Relaxed);
        let now = self.began.elapsed().as_millis() as u64 + 1;
        since != 0 && now.saturating_sub(since) >= WAITING_AFTER.as_millis() as u64
    }

    /// How much video, in seconds of content, is read ahead of the decoder.
    fn packets_ahead(&self) -> f64 {
        VIDEO_PACKETS_AHEAD + f64::from_bits(self.read_ahead.load(Ordering::Relaxed))
    }

    /// Work started for `generation` is no longer wanted.
    fn stale(&self, generation: u64) -> bool {
        self.quit.load(Ordering::Relaxed) || self.generation.load(Ordering::Relaxed) != generation
    }
}

enum Item {
    Packet(Packet),
    /// A seek happened: forget what is in flight, then drop frames that end before `to`.
    Flush {
        generation: u64,
        to: f64,
    },
    End,
    Failed(String),
}

/// Video packets on their way to the decoder, bounded by how much playing time they hold.
struct PacketQueue {
    state: Mutex<(VecDeque<Item>, f64)>,
    changed: Condvar,
}

impl PacketQueue {
    fn new() -> PacketQueue {
        PacketQueue {
            state: Mutex::new((VecDeque::new(), 0.0)),
            changed: Condvar::new(),
        }
    }

    /// Add a packet, waiting while the queue is full. Returns `false` (and drops the packet)
    /// when a seek or quit made it stale in the meantime. `meanwhile` is called every few
    /// milliseconds of the wait: the sound must not stand still because the picture does.
    fn push(
        &self,
        packet: Packet,
        generation: u64,
        shared: &Shared,
        mut meanwhile: impl FnMut(),
    ) -> bool {
        let mut state = self.state.lock().unwrap();
        while state.1 >= shared.packets_ahead() {
            if shared.stale(generation) {
                return false;
            }
            drop(state);
            meanwhile();
            state = self.state.lock().unwrap();
            if state.1 < shared.packets_ahead() {
                break;
            }
            state = self
                .changed
                .wait_timeout(state, Duration::from_millis(10))
                .unwrap()
                .0;
        }
        state.1 += packet.duration;
        state.0.push_back(Item::Packet(packet));
        self.changed.notify_all();
        true
    }

    fn push_control(&self, item: Item) {
        self.state.lock().unwrap().0.push_back(item);
        self.changed.notify_all();
    }

    fn pop(&self, timeout: Duration) -> Option<Item> {
        let mut state = self.state.lock().unwrap();
        if state.0.is_empty() {
            state = self.changed.wait_timeout(state, timeout).unwrap().0;
        }
        let item = state.0.pop_front()?;
        if let Item::Packet(p) = &item {
            state.1 = (state.1 - p.duration).max(0.0);
        }
        self.changed.notify_all();
        Some(item)
    }

    fn clear(&self) {
        let mut state = self.state.lock().unwrap();
        state.0.clear();
        state.1 = 0.0;
        self.changed.notify_all();
    }

    /// How much video is waiting here, in seconds of content.
    fn ahead(&self) -> f64 {
        self.state.lock().unwrap().1
    }
}

enum ReaderCommand {
    /// Go to `to`. Optionally switch to another sound track or subtitle track on the way: a
    /// track change is a seek to where playback already is, so everything restarts in step.
    Seek {
        to: f64,
        generation: u64,
        audio: Option<i32>,
        subtitle: Option<Option<i32>>,
        /// The track shown at the top as well.
        second: Option<Option<i32>>,
    },
    /// The subtitle files there are for the video (found near it, or opened by hand), in the
    /// order of their track numbers.
    Sidecars(Vec<String>),
    /// The same for sound files: one for each of their tracks.
    Sounds(Vec<OutsideSound>),
    /// Play through this output (by its id; `None`: the system's). A seek follows, which
    /// starts the sound again from where the picture is.
    Device(Option<String>),
}

/// News from the reading thread that is not a packet.
enum FromReader {
    /// A subtitle track was opened (what it is made of), or subtitles were turned off.
    Subtitles {
        generation: u64,
        kind: Option<SubtitleKind>,
    },
    Subtitle {
        generation: u64,
        event: SubtitleEvent,
    },
    /// The same for the second track, shown at the top.
    SecondSubtitles {
        generation: u64,
        kind: Option<SubtitleKind>,
    },
    SecondSubtitle {
        generation: u64,
        event: SubtitleEvent,
    },
    /// The sound track now playing.
    Sound(AudioInfo),
    /// Which track that is, after a change of track was asked for: the one asked for, or the
    /// one before it when that could not be opened.
    Playing(Option<i32>),
    /// A sound device was opened after playback began.
    Device(SoundSetup),
    /// The chosen output went away while playing.
    DeviceLost,
    /// The output takes the stream undecoded again, which it would not before: the sound is
    /// to be opened again, to hand it on. (Only Android's output hands a stream on.)
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    PassOnAgain,
    /// A font that came with a subtitle file.
    Font { name: String, data: Vec<u8> },
}

/// What the reading thread reports once it has tried to open the sound device.
struct SoundSetup {
    clock: bsv_audio::Clock,
    controls: bsv_audio::Controls,
    sound: Sound,
}

/// Messages from the video thread to the renderer.
enum FromVideo {
    Frame {
        generation: u64,
        frame: Frame,
    },
    End {
        generation: u64,
    },
    /// Sent once real decoding has started: HDR metadata from the bitstream, and whether the
    /// hardware took the stream, are known only then.
    Info(MediaInfo),
    Failed(String),
}

// ---- The reading thread ---------------------------------------------------------------------

struct SoundPath {
    output: AudioOutput,
    decoder: AudioDecoder,
    /// The time base has been declared for the current position.
    based: bool,
    /// Samples of silence owed to the device before anything in `waiting`: the stretch
    /// between where playback starts and where a track that begins later does.
    silence: usize,
    /// Decoded sound the device's buffer had no room for yet, oldest first.
    waiting: VecDeque<f32>,
    /// The file has no more sound: the device is told once `waiting` has gone through.
    ending: bool,
    /// The longest silence put before a track that begins after the picture, in seconds.
    most_silence: f64,
    /// How fast the sound plays since the last flush; through `tempo` when not 1.
    speed: f64,
    tempo: Option<Tempo>,
    /// The stream is handed to the output as it lies in the file, for the television or a
    /// receiver to decode (see [`passable`]): the decoder then has nothing to do, and none
    /// of what is done to decoded sound (speed, night sound, volume, mixing down) applies.
    passed_on: bool,
    /// The track such a stream was opened for: another track wants an output of its own.
    handed_on: Option<AudioInfo>,
    /// Packets of such a stream the output had no room for yet, oldest first.
    units: VecDeque<Unit>,
    /// Seconds of sound in `units`, and bytes.
    units_held: f64,
    units_bytes: usize,
    /// Where a packet without a time of its own belongs: after the one before it.
    next_pts: f64,
    /// When the output was opened.
    opened: Instant,
}

/// One packet of a stream handed on undecoded.
struct Unit {
    data: Vec<u8>,
    frames: u32,
    duration: f64,
}

/// The most that is held of a stream the output has no room for yet, besides
/// [`SOUND_WAITING`] seconds: packets and bytes. What a file says of its packets is not
/// taken on trust, so the wait does not rest on their length in time alone. (At the highest
/// rate Dolby Digital Plus runs at, twenty seconds are fifteen megabytes.)
const UNITS_WAITING: usize = 4096;
const UNITS_BYTES_WAITING: usize = 16 << 20;

/// How many frames of sound a packet of Dolby Digital ("ac3") or Dolby Digital Plus ("eac3")
/// holds, read from the stream itself: the count the output's clock runs on, which the file's
/// own word for the packet's length is not to be trusted with. `None` when the packet is not
/// what the track says it is.
fn dolby_frames(codec: &str, packet: &[u8]) -> Option<u32> {
    /// The frames of one block, and the blocks of a Dolby Digital frame.
    const BLOCK: u32 = 256;
    const SYNC: [u8; 2] = [0x0B, 0x77];
    if codec == "ac3" {
        // One frame of six blocks in a packet, whatever its size.
        return (packet.len() >= 6 && packet[..2] == SYNC).then_some(6 * BLOCK);
    }
    if codec != "eac3" {
        return None;
    }
    // A packet is a run of frames: the programme's own, each perhaps followed by frames
    // that add channels to it and no time. Only the first programme's own count.
    let mut frames = 0u32;
    let mut rest = packet;
    while rest.len() >= 6 {
        if rest[..2] != SYNC {
            return None;
        }
        let kind = rest[2] >> 6;
        let stream = (rest[2] >> 3) & 7;
        let size = ((((rest[2] & 7) as usize) << 8 | rest[3] as usize) + 1) * 2;
        if size < 6 || size > rest.len() {
            return None;
        }
        if kind != 1 && stream == 0 {
            // Two bits say the sampling rate; with all of them set the frame has six
            // blocks, and otherwise the next two say how many.
            let blocks = match (rest[4] >> 6, (rest[4] >> 4) & 3) {
                (3, _) | (_, 3) => 6,
                (_, n) => n as u32 + 1,
            };
            frames += blocks * BLOCK;
        }
        rest = &rest[size..];
    }
    (frames > 0).then_some(frames)
}

/// The ways `track` can be handed to an output undecoded, the one that keeps most first.
/// Empty when it is to be decoded here: it is not a kind an output takes, or decoding it
/// loses nothing that handing it on would keep.
#[cfg(target_os = "android")]
fn passable(track: &AudioInfo) -> Vec<bsv_audio::Encoding> {
    use bsv_audio::Encoding;
    let atmos = track.profile.contains("Atmos");
    // Two channels of Dolby Digital are two channels either way, and decoded here they can
    // be evened out, slowed down and turned down. More than two, or objects, are worth handing
    // on: a television's own decoder places them, and a receiver has speakers for them.
    if !atmos && track.channels <= 2 {
        return Vec::new();
    }
    match track.codec.as_str() {
        "eac3" if atmos => vec![Encoding::Eac3Atmos, Encoding::Eac3],
        "eac3" => vec![Encoding::Eac3],
        "ac3" => vec![Encoding::Ac3],
        _ => Vec::new(),
    }
}

/// Whether `track` would be handed on undecoded if the sound were opened now.
fn would_pass_on(track: &AudioInfo, shared: &Shared) -> bool {
    #[cfg(target_os = "android")]
    return shared.passes_on() && !passable(track).is_empty();
    #[cfg(not(target_os = "android"))]
    {
        let _ = (track, shared);
        false
    }
}

/// Offer the output one unit of an undecoded stream. Returns whether it was taken.
fn hand_on(output: &mut AudioOutput, unit: &[u8], frames: u32) -> bool {
    #[cfg(target_os = "android")]
    return output.write_encoded(unit, frames);
    #[cfg(not(target_os = "android"))]
    {
        let _ = (output, unit, frames);
        true
    }
}

impl SoundPath {
    fn open(
        source: &Source,
        track: &AudioInfo,
        device: Option<&str>,
        shared: &Shared,
    ) -> Result<SoundPath, String> {
        let handed_on = SoundPath::open_handing_on(track, shared);
        let passed_on = handed_on.is_some();
        let output = match handed_on {
            Some(output) => output,
            None => AudioOutput::open(track.sample_rate, track.channels as u16, device)
                .map_err(|e| e.to_string())?,
        };
        let format = output.format();
        let decoder = AudioDecoder::open(source, format.sample_rate, format.channels)
            .map_err(|e| e.to_string())?;
        Ok(SoundPath {
            output,
            decoder,
            based: false,
            silence: 0,
            waiting: VecDeque::new(),
            ending: false,
            most_silence: MAX_LEADING_SILENCE,
            speed: 1.0,
            tempo: None,
            passed_on,
            handed_on: passed_on.then(|| track.clone()),
            units: VecDeque::new(),
            units_held: 0.0,
            units_bytes: 0,
            next_pts: 0.0,
            opened: Instant::now(),
        })
    }

    /// An output that takes `track` undecoded, when it is to be handed on (see
    /// [`would_pass_on`]) and what is connected takes it in one of the forms it can go in.
    #[cfg(target_os = "android")]
    fn open_handing_on(track: &AudioInfo, shared: &Shared) -> Option<AudioOutput> {
        if !would_pass_on(track, shared) {
            return None;
        }
        let force = bsv_audio::android::forced();
        // Just after the television renegotiated HDMI, it says for a moment that it takes no
        // such stream: asked again until it does, or until it has had time enough to.
        let began = Instant::now();
        let until = shared.pass_on_settling_until.swap(0, Ordering::Relaxed);
        let now = shared.began.elapsed().as_millis() as u64;
        let patience = Duration::from_millis(until.saturating_sub(now));
        loop {
            let mut refused = Vec::new();
            for encoding in passable(track) {
                let rate = track.sample_rate;
                match AudioOutput::open_encoded(encoding, rate, track.channels as u16, force) {
                    Ok(output) => {
                        if !patience.is_zero() {
                            eprintln!(
                                "[info] sound: the output takes {} again after {:.1} s",
                                encoding.name(),
                                began.elapsed().as_secs_f64()
                            );
                        }
                        return Some(output);
                    }
                    Err(e) => refused.push(e),
                }
            }
            if began.elapsed() >= patience || shared.quit.load(Ordering::Relaxed) {
                for e in refused {
                    eprintln!("[info] sound: {e}: decoded here instead");
                }
                break;
            }
            thread::sleep(Duration::from_millis(100));
            // Night sound or another speed asked for meanwhile, or handing on turned off:
            // decoded here, as asked, and not because the output refused.
            if !would_pass_on(track, shared) {
                return None;
            }
        }
        shared.pass_on_refused.store(true, Ordering::Relaxed);
        // Asked again later only when the output said it takes no such stream: one that says
        // it does and then will not open would be opened again and again for nothing.
        let says_no = !passable(track).into_iter().any(|encoding| {
            bsv_audio::android::accepts(encoding, track.sample_rate, track.channels as u16)
        });
        shared.pass_on_retry.store(says_no, Ordering::Relaxed);
        None
    }

    /// Only Android's output takes a stream undecoded.
    #[cfg(not(target_os = "android"))]
    fn open_handing_on(_track: &AudioInfo, _shared: &Shared) -> Option<AudioOutput> {
        None
    }

    /// Hand the device whatever it has room for, and tell it when the last of the sound is in.
    fn settle(&mut self) {
        if self.passed_on {
            // What is left of the unit before, which the output may have taken only in part.
            hand_on(&mut self.output, &[], 0);
            while let Some(unit) = self.units.front() {
                if !hand_on(&mut self.output, &unit.data, unit.frames) {
                    break;
                }
                self.units_held = (self.units_held - unit.duration).max(0.0);
                self.units_bytes = self.units_bytes.saturating_sub(unit.data.len());
                self.units.pop_front();
            }
            if self.ending && self.units.is_empty() {
                self.output.set_ended();
                self.ending = false;
            }
            return;
        }
        settle(&mut self.output, &mut self.silence, &mut self.waiting);
        if self.ending && self.silence == 0 && self.waiting.is_empty() {
            self.output.set_ended();
            self.ending = false;
        }
    }

    /// Seconds of sound held here that the device has had no room for yet.
    fn held(&self) -> f64 {
        if self.passed_on {
            return self.units_held;
        }
        let format = self.output.format();
        (self.silence + self.waiting.len()) as f64
            / (format.sample_rate as f64 * format.channels.max(1) as f64)
    }

    /// Whether the path is of the kind `track` would be opened with now: handed on undecoded,
    /// or decoded here. When it is not, the sound has to be opened again.
    fn suits(&self, track: &AudioInfo, shared: &Shared) -> bool {
        match &self.handed_on {
            // An output opened for one kind of stream takes no other.
            Some(opened_for) => would_pass_on(track, shared) && opened_for == track,
            None => !would_pass_on(track, shared),
        }
    }

    /// The next packet of the track, or `None` at its end: decoded and moved on towards the
    /// device, or handed on as it is.
    fn feed(
        &mut self,
        packet: Option<Packet>,
        start: f64,
        generation: u64,
        shared: &Shared,
    ) -> Result<(), String> {
        if !self.passed_on {
            self.decoder.send(packet).map_err(|e| e.to_string())?;
            return self.pump(start, generation, shared);
        }
        let Some(packet) = packet else {
            return Ok(());
        };
        let rate = self.output.format().sample_rate as f64;
        // How long the packet lasts is read from the stream inside it. A packet that is not
        // what the track says is not handed on: an output would make noise of it, or nothing.
        let codec = self.handed_on.as_ref().map_or("", |t| t.codec.as_str());
        let Some(frames) = dolby_frames(codec, packet.data()) else {
            return Ok(());
        };
        let duration = frames as f64 / rate.max(1.0);
        let pts = packet.pts.unwrap_or(self.next_pts);
        self.next_pts = pts + duration;
        if !self.based {
            if pts + duration <= start {
                return Ok(()); // entirely before the starting point
            }
            // A packet cannot be cut into, nor silence put before it: it is heard from its
            // own beginning, and time is counted from there. That is within a packet's
            // length (a thirtieth of a second) of the place asked for, unless the track
            // itself begins later than the picture.
            self.output.set_base(pts, 1.0);
            self.based = true;
        }
        let data = packet.data().to_vec();
        self.units_held += duration;
        self.units_bytes += data.len();
        self.units.push_back(Unit {
            data,
            frames,
            duration,
        });
        loop {
            self.settle();
            let room = self.units_held <= SOUND_WAITING
                && self.units.len() <= UNITS_WAITING
                && self.units_bytes <= UNITS_BYTES_WAITING;
            // An output that has gone will make no room: the reading thread goes back to say
            // so, and the sound is opened again.
            if room || shared.stale(generation) || self.output.lost() {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(2));
        }
    }

    /// Forget everything not yet played: the step before sound from a new position. From
    /// there it plays at `speed`, and with `night` its loud passages evened out.
    fn flush(&mut self, speed: f64, night: bool) {
        self.decoder.flush();
        self.output.flush();
        self.silence = 0;
        self.waiting.clear();
        self.units.clear();
        self.units_held = 0.0;
        self.units_bytes = 0;
        self.ending = false;
        self.based = false;
        // A fresh one each time: what the last one held belongs to the old position.
        self.tempo = None;
        self.speed = 1.0;
        if self.passed_on {
            return;
        }
        let faster = (speed - 1.0).abs() > 1e-3;
        if faster || night {
            let format = self.output.format();
            match Tempo::open(format.sample_rate, format.channels, speed, night) {
                Ok(tempo) => {
                    self.tempo = Some(tempo);
                    self.speed = if faster { speed } else { 1.0 };
                }
                Err(e) => eprintln!("[warn] the sound plays as it is: {e}"),
            }
        }
    }

    /// How far ahead of its time the sound is heard, in the film's seconds.
    fn lead(&self) -> f64 {
        if self.speed != 1.0 { TEMPO_LEAD } else { 0.0 }
    }

    /// The file has no more sound. If none came at all for where playback starts (the track
    /// is shorter than the picture), time starts there all the same and runs over silence.
    fn finish(&mut self, start: f64) {
        if !self.based {
            self.output.set_base(start + self.lead(), self.speed);
            self.based = true;
        }
        // What the change of speed still holds is the end of the sound.
        if let Some(tempo) = &mut self.tempo {
            tempo.finish();
            while let Some(out) = tempo.receive() {
                self.waiting.extend(out);
            }
        }
        self.ending = true;
        self.settle();
    }

    /// Move everything the decoder has ready into the device's buffer. `start` is where
    /// playback begins (zero, or the last seek target): sound before it is cut away.
    fn pump(&mut self, start: f64, generation: u64, shared: &Shared) -> Result<(), String> {
        let rate = self.output.format().sample_rate as f64;
        let channels = self.output.format().channels as usize;
        let lead = self.lead();
        loop {
            let samples = match self.decoder.receive().map_err(|e| e.to_string())? {
                Decoded::Some(s) => s,
                Decoded::NeedsPacket | Decoded::Finished => return Ok(()),
            };
            let mut data = samples.data;
            if !self.based {
                let frames = data.len() / channels;
                let end = samples.pts + frames as f64 / rate;
                if end <= start {
                    continue; // entirely before the starting point
                }
                if samples.pts < start {
                    let skip = (((start - samples.pts) * rate).round() as usize).min(frames);
                    data = &data[skip * channels..];
                } else if samples.pts > start + 0.005 {
                    // The track begins after the picture: fill the gap so both stay on one
                    // timeline. Played faster, the same stretch of film takes less silence.
                    let gap = (samples.pts - start).min(self.most_silence) / self.speed;
                    self.silence = (gap * rate) as usize * channels;
                    self.output.set_base(start + lead, self.speed);
                    self.based = true;
                }
                if !self.based {
                    self.output
                        .set_base(start.max(samples.pts) + lead, self.speed);
                    self.based = true;
                }
            }
            let queued = match &mut self.tempo {
                None => queue(
                    &mut self.output,
                    &mut self.silence,
                    &mut self.waiting,
                    data,
                    generation,
                    shared,
                ),
                Some(tempo) => {
                    tempo.send(data).map_err(|e| e.to_string())?;
                    let mut all = true;
                    while all && let Some(out) = tempo.receive() {
                        all = queue(
                            &mut self.output,
                            &mut self.silence,
                            &mut self.waiting,
                            out,
                            generation,
                            shared,
                        );
                    }
                    all
                }
            };
            if !queued {
                return Ok(());
            }
        }
    }
}

/// Move waiting sound into the device's buffer, as much as it has room for: first the
/// silence owed before it.
fn settle(output: &mut AudioOutput, silence: &mut usize, waiting: &mut VecDeque<f32>) {
    const QUIET: [f32; 4096] = [0.0; 4096];
    while *silence > 0 {
        let taken = output.write(&QUIET[..QUIET.len().min(*silence)]);
        if taken == 0 {
            return;
        }
        *silence -= taken;
    }
    while !waiting.is_empty() {
        let taken = output.write(waiting.make_contiguous());
        if taken == 0 {
            return;
        }
        waiting.drain(..taken);
    }
}

/// Add samples behind those already waiting for the device. Waits only when more than
/// [`SOUND_WAITING`] seconds are held; returns `false` if a seek or quit interrupted that.
fn queue(
    output: &mut AudioOutput,
    silence: &mut usize,
    waiting: &mut VecDeque<f32>,
    data: &[f32],
    generation: u64,
    shared: &Shared,
) -> bool {
    let format = output.format();
    let limit = (SOUND_WAITING * format.sample_rate as f64) as usize * format.channels as usize;
    waiting.extend(data);
    loop {
        settle(output, silence, waiting);
        // An output that has gone will make no room: see `SoundPath::feed`.
        if waiting.len() <= limit || output.lost() {
            return true;
        }
        if shared.stale(generation) {
            return false;
        }
        thread::sleep(Duration::from_millis(2));
    }
}

/// Track numbers from here up stand for subtitle files next to the video, not streams inside it.
const SIDECAR_BASE: i32 = 1000;
/// And from here up, for the sound tracks of sound files next to it.
const SOUND_BASE: i32 = 2000;

/// One sound track of a file next to the video.
#[derive(Clone)]
struct OutsideSound {
    path: String,
    /// The track's stream number in that file.
    stream: i32,
    /// See [`Sidecar::place`]; empty for a file opened by hand.
    place: String,
}

/// The sound tracks in a sound file, as the tracks they are listed as: numbered from
/// `SOUND_BASE + first`. Empty when the file cannot be read or has no sound this build plays.
fn outside_tracks(file: &Sidecar, first: usize) -> Vec<(Track, OutsideSound)> {
    let source = match Source::open_sound(&file.path) {
        Ok(source) => source,
        Err(e) => {
            eprintln!("[warn] {}: {e}", file.path);
            return Vec::new();
        }
    };
    let streams: Vec<Track> = source
        .tracks()
        .into_iter()
        .filter(|t| t.kind == TrackKind::Audio)
        .collect();
    let several = streams.len() > 1;
    streams
        .into_iter()
        .enumerate()
        .map(|(n, mut track)| {
            let stream = track.index;
            track.index = SOUND_BASE + (first + n) as i32;
            // What the file says of itself comes before what its name and folders suggest.
            if track.language.is_empty() || track.language == "und" {
                track.language = file.language.clone();
            }
            // Where the file is says whose sound it is; its tracks' own names are needed
            // only to tell several of them apart.
            track.title = match (several, track.title.is_empty()) {
                (true, false) => format!("{}, {}", file.title, track.title),
                (true, true) => format!("{}, {}", file.title, n + 1),
                (false, _) => file.title.clone(),
            };
            track.is_default = false;
            let place = match (file.place.is_empty(), several) {
                (true, _) => String::new(),
                (false, true) => format!("{}#{n}", file.place),
                (false, false) => file.place.clone(),
            };
            let outside = OutsideSound {
                path: file.path.clone(),
                stream,
                place,
            };
            (track, outside)
        })
        .collect()
}

/// Which of the sound files found next to a video is put on without being asked for, if any.
/// `own` are the video's own tracks.
///
/// In order: the file chosen before, for this video or for the last one played from its
/// folder (the same dubbing of the next episode). Then none, if the video's own sound was
/// chosen by hand. Then a file in the language asked for, when the video has no track in it;
/// or any file at all, when the video has no sound.
fn sound_file_wanted(
    options: &Options,
    own: &[Track],
    found: &[(Track, OutsideSound)],
) -> Option<usize> {
    let in_language = |t: &Track| language::same(&t.language, &options.audio_language);
    let first_in_language = || found.iter().position(|(track, _)| in_language(track));
    let mut own = own.iter().filter(|t| t.kind == TrackKind::Audio).peekable();
    options
        .sound_place
        .as_deref()
        .filter(|place| !place.is_empty())
        .and_then(|place| found.iter().position(|(_, file)| file.place == place))
        .or_else(|| {
            if options.audio_track.is_some() || options.own_sound {
                None
            } else if own.peek().is_none() {
                first_in_language().or((!found.is_empty()).then_some(0))
            } else if own.any(in_language) {
                None
            } else {
                first_in_language()
            }
        })
}

/// The sound file being read in place of the video's own sound.
struct Outside {
    file: OutsideSound,
    source: Source,
    /// Its track number.
    track: i32,
    /// Nothing more to read from it, until the next seek.
    ended: bool,
}

impl Outside {
    fn open(file: &OutsideSound, track: i32) -> Result<Outside, String> {
        let mut source = Source::open_sound(&file.path).map_err(|e| e.to_string())?;
        source
            .select_audio(file.stream)
            .map_err(|e| e.to_string())?;
        Ok(Outside {
            file: file.clone(),
            source,
            track,
            ended: false,
        })
    }

    /// Go to `to`. A file that cannot be searched is read again from its beginning, and what
    /// comes before `to` is dropped on the way.
    fn seek(&mut self, to: f64) {
        self.ended = false;
        if self.source.seek(to).is_ok() {
            return;
        }
        match Outside::open(&self.file, self.track) {
            Ok(again) => self.source = again.source,
            Err(e) => {
                eprintln!("[warn] the sound file cannot be read from there: {e}");
                self.ended = true;
            }
        }
    }
}

/// Play the sound track `from` has selected: through the device that is open, or through one
/// opened now (the video had no sound of its own).
fn take_sound(
    sound: &mut Option<SoundPath>,
    from: &Source,
    device: Option<&str>,
    news: &Sender<FromReader>,
    shared: &Shared,
) -> Result<(), String> {
    let track = from.audio_info().ok_or("the file has no sound")?;
    // A track handed on undecoded has an output of its own kind, and so has the one after it.
    if sound
        .as_ref()
        .is_some_and(|path| !path.suits(&track, shared))
    {
        *sound = None;
    }
    match sound {
        Some(path) => {
            let format = path.output.format().clone();
            path.decoder = AudioDecoder::open(from, format.sample_rate, format.channels)
                .map_err(|e| e.to_string())?;
        }
        None => {
            let path = SoundPath::open(from, &track, device, shared)?;
            let _ = news.send(FromReader::Device(SoundSetup {
                clock: path.output.clock(),
                controls: path.output.controls(),
                sound: Sound {
                    track: track.clone(),
                    device: path.output.format().clone(),
                },
            }));
            *sound = Some(path);
        }
    }
    let _ = news.send(FromReader::Sound(track));
    Ok(())
}

/// Keep the device in sound: move on what is waiting for it, and read more of the sound
/// file next to the video when there is one. That file is read as fast as its sound is
/// played, whatever the video's packets are doing: the picture follows the sound's clock, so
/// the sound may never wait for the picture.
/// An output for a stream handed on undecoded that is lost this soon after it was opened has
/// hardly played it; when that happens [`QUICK_LOSSES`] times in a row, the stream is decoded
/// here instead, for the rest of the film.
const QUICK_LOSS: Duration = Duration::from_secs(15);
const QUICK_LOSSES: u32 = 2;
/// How long the output opened after one that took a stream undecoded was lost may wait for
/// what is connected to take the stream again, before the stream is decoded here instead.
/// The picture is still meanwhile, as it is anyway while the television changes over.
const PASS_ON_SETTLING: Duration = Duration::from_secs(5);

/// Tell the player, once for each output, that the sound's output has gone (or stopped taking
/// sound), so that it opens the sound again. Asked wherever the reading thread waits as well
/// as between reads: while the clock stands still for want of sound, the reading thread waits
/// for room for the video, and that never comes.
fn tell_if_lost(
    sound: &Option<SoundPath>,
    told: &mut bool,
    quick_losses: &mut u32,
    news: &Sender<FromReader>,
    shared: &Shared,
) {
    let Some(path) = sound.as_ref().filter(|path| !*told && path.output.lost()) else {
        // One that has played a while ends a run of quick losses, whatever replaces it later.
        if sound
            .as_ref()
            .is_some_and(|path| path.passed_on && path.opened.elapsed() >= QUICK_LOSS)
        {
            *quick_losses = 0;
        }
        return;
    };
    *told = true;
    if path.passed_on {
        if path.opened.elapsed() < QUICK_LOSS {
            *quick_losses += 1;
        } else {
            *quick_losses = 0;
        }
        if *quick_losses >= QUICK_LOSSES {
            eprintln!(
                "[warn] sound: the output keeps losing the stream handed on: decoded here instead"
            );
            shared.pass_on_refused.store(true, Ordering::Relaxed);
            shared.pass_on_retry.store(false, Ordering::Relaxed);
        } else {
            let until = shared.began.elapsed() + PASS_ON_SETTLING;
            shared
                .pass_on_settling_until
                .store(until.as_millis() as u64, Ordering::Relaxed);
        }
    }
    let _ = news.send(FromReader::DeviceLost);
}

/// How often a stream decoded because the output would not take it undecoded asks whether
/// it would now, and how many times in one film the sound is opened again on a yes: an
/// output that says yes and then will not open (or loses the stream at once) is not asked
/// for ever, each time stopping the sound.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
const ASK_AGAIN: Duration = Duration::from_secs(2);
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
const OFFERS_AGAIN: u32 = 3;

/// While the stream is decoded here only because the output said it took no such stream, ask
/// it now and then whether it does now (a receiver switched on late, HDMI that took longer
/// than [`PASS_ON_SETTLING`] to settle); on a yes, have the sound opened again to hand it on.
/// The no it said is the starting point: a yes is a change.
/// `asked`: when it was last asked; `offered`: how often the sound was opened again so.
#[cfg(target_os = "android")]
fn offer_again(
    sound: &Option<SoundPath>,
    from: &Source,
    asked: &mut Option<Instant>,
    offered: &mut u32,
    news: &Sender<FromReader>,
    shared: &Shared,
) {
    let refused = shared.pass_on_refused.load(Ordering::Relaxed)
        && shared.pass_on_retry.load(Ordering::Relaxed);
    // Not while the silence before a track that begins after the picture is still going out:
    // a stream handed on cannot be given that, and the picture would jump to where it begins.
    let decoded = sound
        .as_ref()
        .is_some_and(|path| !path.passed_on && path.silence == 0);
    if !refused || !decoded || *offered >= OFFERS_AGAIN {
        *asked = None;
        return;
    }
    // From the moment of the refusal: the output said no then.
    let Some(last) = *asked else {
        *asked = Some(Instant::now());
        return;
    };
    if last.elapsed() < ASK_AGAIN {
        return;
    }
    *asked = Some(Instant::now());
    // Would it be handed on at all, the refusal aside: the user lets it, and nothing is asked
    // of the sound that only decoding can do.
    let allowed = shared.pass_on.load(Ordering::Relaxed)
        && !shared.night.load(Ordering::Relaxed)
        && (shared.speed() - 1.0).abs() < 1e-3;
    let Some(track) = from.audio_info().filter(|_| allowed) else {
        return;
    };
    let rate = track.sample_rate;
    let Some(encoding) = passable(&track)
        .into_iter()
        .find(|&encoding| bsv_audio::android::accepts(encoding, rate, track.channels as u16))
    else {
        return;
    };
    eprintln!(
        "[info] sound: the output takes {} again: handed on from here",
        encoding.name()
    );
    *offered += 1;
    *asked = None;
    shared.pass_on_refused.store(false, Ordering::Relaxed);
    shared.pass_on_retry.store(false, Ordering::Relaxed);
    let _ = news.send(FromReader::PassOnAgain);
}

fn tend(
    sound: &mut Option<SoundPath>,
    outside: &mut Option<Outside>,
    start: f64,
    generation: u64,
    shared: &Shared,
) {
    let Some(path) = sound else {
        return;
    };
    path.settle();
    let Some(file) = outside.as_mut().filter(|file| !file.ended) else {
        return;
    };
    let began = Instant::now();
    while path.held() < SOUND_AHEAD && !shared.stale(generation) {
        // A little at a time, so the video's packets are not kept waiting; more while the
        // sound has yet to reach the place playback starts at, since nothing moves until then.
        let enough = Duration::from_millis(if path.based { 4 } else { 30 });
        if began.elapsed() > enough {
            return;
        }
        let over = match file.source.read() {
            Ok(Read::Audio(packet)) => path.feed(Some(packet), start, generation, shared).err(),
            Ok(Read::End) => {
                let _ = path.feed(None, start, generation, shared);
                Some(String::new())
            }
            Ok(_) => None,
            Err(e) => Some(e.to_string()),
        };
        if let Some(why) = over {
            if !why.is_empty() {
                eprintln!("[warn] the sound file cannot be read further: {why}");
            }
            file.ended = true;
            path.finish(start);
            return;
        }
    }
}

/// The track a subtitle file is listed as.
fn sidecar_track(number: usize, file: &Sidecar) -> Track {
    Track {
        index: SIDECAR_BASE + number as i32,
        kind: TrackKind::Subtitle,
        codec: String::new(),
        profile: String::new(),
        language: file.language.clone(),
        title: file.title.clone(),
        layout: String::new(),
        channels: 0,
        sample_rate: 0,
        is_default: false,
        forced: false,
        hearing_impaired: false,
        bitmap: false,
    }
}

/// Send the fonts that come with a subtitle file: styled subtitles are drawn with them.
fn send_fonts(subtitles: &str, video: &str, news: &Sender<FromReader>) {
    let subtitles = std::path::Path::new(subtitles);
    // Up to the video's folder for a file found below it; its own folder for any other.
    let top = std::path::Path::new(video)
        .parent()
        .filter(|folder| subtitles.starts_with(folder));
    for font in sidecars::fonts_for(subtitles, top) {
        let name = font.file_name().map(|n| n.to_string_lossy().into_owned());
        if let (Some(name), Ok(data)) = (name, std::fs::read(&font)) {
            let _ = news.send(FromReader::Font { name, data });
        }
    }
}

/// What a subtitle track was opened as: for the bottom, or (`second`) the top.
fn subtitles_news(second: bool, generation: u64, kind: Option<SubtitleKind>) -> FromReader {
    if second {
        FromReader::SecondSubtitles { generation, kind }
    } else {
        FromReader::Subtitles { generation, kind }
    }
}

fn subtitle_news(second: bool, generation: u64, event: SubtitleEvent) -> FromReader {
    if second {
        FromReader::SecondSubtitle { generation, event }
    } else {
        FromReader::Subtitle { generation, event }
    }
}

/// Read a whole subtitle file and send everything in it, for the bottom or (`second`) the
/// top. These files are small, so this is simply done again after each seek.
fn send_sidecar(path: &str, generation: u64, news: &Sender<FromReader>, second: bool) {
    let opened = Source::open_sidecar(path)
        .and_then(|source| SubtitleDecoder::open(&source).map(|d| (source, d)));
    let (mut source, mut decoder) = match opened {
        Ok(pair) => pair,
        Err(e) => {
            eprintln!("[warn] subtitles cannot be shown: {e}");
            let _ = news.send(subtitles_news(second, generation, None));
            return;
        }
    };
    let _ = news.send(subtitles_news(second, generation, Some(decoder.kind())));
    while let Ok(Read::Subtitle(packet)) = source.read() {
        if let Some(event) = decoder.decode(packet) {
            let _ = news.send(subtitle_news(second, generation, event));
        }
    }
}

/// Open a decoder for the subtitle track the source has selected, and say what it is.
fn open_subtitles(
    source: &Source,
    generation: u64,
    news: &Sender<FromReader>,
) -> Option<SubtitleDecoder> {
    let decoder = match source.subtitle_index() {
        Some(_) => SubtitleDecoder::open(source)
            .map_err(|e| eprintln!("[warn] subtitles cannot be shown: {e}"))
            .ok(),
        None => None,
    };
    let _ = news.send(FromReader::Subtitles {
        generation,
        kind: decoder.as_ref().map(SubtitleDecoder::kind),
    });
    decoder
}

/// Open a decoder for the second subtitle track the source has selected, if it has one, and
/// say what it is.
fn open_second_subtitles(
    source: &Source,
    generation: u64,
    news: &Sender<FromReader>,
) -> Option<SubtitleDecoder> {
    let decoder = SubtitleDecoder::open_second(source).ok();
    let _ = news.send(FromReader::SecondSubtitles {
        generation,
        kind: decoder.as_ref().map(SubtitleDecoder::kind),
    });
    decoder
}

/// What the reading thread is given to work with, besides the file itself.
struct Reading {
    sound_wanted: bool,
    /// Answered once: whether a sound device could be opened.
    setup: Sender<Option<SoundSetup>>,
    commands: Receiver<ReaderCommand>,
    video: Arc<PacketQueue>,
    news: Sender<FromReader>,
    shared: Arc<Shared>,
    /// The video's path: subtitle files below its folder bring their fonts from there.
    /// Empty for a stream, which has no folder.
    path: String,
    /// The output chosen to play through, by its id.
    device: Option<String>,
}

fn read_loop(mut source: Source, reading: Reading) {
    let Reading {
        sound_wanted,
        setup,
        commands,
        video,
        news,
        shared,
        path: video_path,
        mut device,
    } = reading;
    // Subtitle files next to the video, in the order of their track numbers (they are found
    // a moment after playback starts), and the one of them being shown.
    let mut sidecars: Vec<String> = Vec::new();
    let mut sidecar: Option<String> = None;
    // The same for the track shown at the top as well.
    let mut sidecar2: Option<String> = None;
    // The subtitle files whose fonts have been sent.
    let mut with_fonts: Vec<String> = Vec::new();
    // The sound tracks in files next to the video, likewise, and the one of them playing.
    let mut sounds: Vec<OutsideSound> = Vec::new();
    let mut outside: Option<Outside> = None;
    // The output device is opened here because its stream must stay on the thread that made it.
    let mut sound = None;
    if let Some(track) = source.audio_info().filter(|_| sound_wanted) {
        match SoundPath::open(&source, &track, device.as_deref(), &shared) {
            Ok(path) => {
                let _ = setup.send(Some(SoundSetup {
                    clock: path.output.clock(),
                    controls: path.output.controls(),
                    sound: Sound {
                        track,
                        device: path.output.format().clone(),
                    },
                }));
                sound = Some(path);
            }
            Err(e) => eprintln!("[warn] playing without sound: {e}"),
        }
    }
    if sound.is_none() {
        let _ = setup.send(None);
    }

    let mut generation = 0u64;
    let mut start = 0.0f64;
    let mut idle = false; // at the end of the file, or after an error: wait for a seek
    // The output's going away has been told: once for each device.
    let mut lost_told = false;
    // Outputs for a stream handed on that were lost soon after opening, one after the other.
    let mut quick_losses = 0u32;
    // Asking a refusing output again whether it takes the stream undecoded (see `offer_again`).
    #[cfg(target_os = "android")]
    let (mut pass_on_asked, mut pass_on_offered) = (None::<Instant>, 0u32);
    let mut subtitles = open_subtitles(&source, generation, &news);
    let mut subtitles2 = open_second_subtitles(&source, generation, &news);

    loop {
        if shared.quit.load(Ordering::Relaxed) {
            return;
        }
        shared.read_out.store(idle, Ordering::Relaxed);
        // Sound held back while the device was full moves on with every packet read.
        tend(&mut sound, &mut outside, start, generation, &shared);
        tell_if_lost(&sound, &mut lost_told, &mut quick_losses, &news, &shared);
        #[cfg(target_os = "android")]
        offer_again(
            &sound,
            outside.as_ref().map_or(&source, |file| &file.source),
            &mut pass_on_asked,
            &mut pass_on_offered,
            &news,
            &shared,
        );
        let command = if idle {
            // Nothing left to read of the video, but the end of the sound may still be
            // waiting, and a sound file goes on being read.
            let wait = if outside.is_some() { 10 } else { 50 };
            match commands.recv_timeout(Duration::from_millis(wait)) {
                Ok(c) => Some(c),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match commands.try_recv() {
                Ok(c) => Some(c),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => return,
            }
        };
        if let Some(ReaderCommand::Sidecars(found)) = command {
            sidecars = found;
            continue;
        }
        if let Some(ReaderCommand::Sounds(found)) = command {
            sounds = found;
            continue;
        }
        if let Some(ReaderCommand::Device(wanted)) = command {
            device = wanted;
            // Opened beside the old one before that is let go: when the new one cannot be
            // opened, the sound stays where it was.
            if sound.is_some() {
                let from = outside.as_ref().map_or(&source, |file| &file.source);
                let opened = from
                    .audio_info()
                    .ok_or_else(|| "the track has gone".to_string())
                    .and_then(|track| SoundPath::open(from, &track, device.as_deref(), &shared));
                match opened {
                    Ok(mut path) => {
                        if let Some(old) = &sound {
                            path.most_silence = old.most_silence;
                        }
                        let track = from.audio_info().expect("opened above");
                        let _ = news.send(FromReader::Device(SoundSetup {
                            clock: path.output.clock(),
                            controls: path.output.controls(),
                            sound: Sound {
                                track,
                                device: path.output.format().clone(),
                            },
                        }));
                        sound = Some(path);
                        lost_told = false;
                    }
                    Err(e) => eprintln!("[warn] the sound stays where it was: {e}"),
                }
            }
            continue;
        }
        if let Some(ReaderCommand::Seek {
            to,
            generation: g,
            audio,
            subtitle,
            second,
        }) = command
        {
            generation = g;
            shared.reading_for.store(g, Ordering::Relaxed);
            start = to;
            idle = false;
            if let Some(index) = audio.filter(|_| sound_wanted) {
                // A track of a file next to the video, or a stream inside it.
                let switched = if index >= SOUND_BASE {
                    sounds
                        .get((index - SOUND_BASE) as usize)
                        .ok_or_else(|| "there is no such sound file".to_string())
                        .and_then(|file| Outside::open(file, index))
                        .and_then(|file| {
                            take_sound(
                                &mut sound,
                                &file.source,
                                device.as_deref(),
                                &news,
                                &shared,
                            )?;
                            // The video's own sound is no longer read.
                            source.no_audio();
                            outside = Some(file);
                            Ok(())
                        })
                } else if sound.is_some() {
                    let before = source.audio_index();
                    source
                        .select_audio(index)
                        .map_err(|e| e.to_string())
                        .and_then(|()| {
                            take_sound(&mut sound, &source, device.as_deref(), &news, &shared)
                        })
                        .map(|()| outside = None)
                        .inspect_err(|_| {
                            if outside.is_some() {
                                source.no_audio();
                            } else if let Some(before) = before {
                                let _ = source.select_audio(before);
                            }
                        })
                } else {
                    Err("there is no sound device".to_string())
                };
                if let Err(e) = switched {
                    eprintln!("[warn] cannot switch the sound track: {e}");
                }
                if let Some(path) = &mut sound {
                    // A track that begins late is waited for in full when it is a file of
                    // its own: nothing in the video's packets would cut the wait short.
                    path.most_silence = if outside.is_some() {
                        f64::MAX
                    } else {
                        MAX_LEADING_SILENCE
                    };
                }
                let playing = match &outside {
                    Some(file) => Some(file.track),
                    None => source.audio_index().filter(|_| sound.is_some()),
                };
                let _ = news.send(FromReader::Playing(playing));
            }
            if let Some(choice) = subtitle {
                // A file next to the video, or a stream inside it.
                sidecar = choice
                    .filter(|&i| i >= SIDECAR_BASE)
                    .and_then(|i| sidecars.get((i - SIDECAR_BASE) as usize).cloned());
                let inside = if sidecar.is_some() { None } else { choice };
                if let Err(e) = source.select_subtitle(inside) {
                    eprintln!("[warn] {e}");
                }
                subtitles = None;
                if sidecar.is_none() {
                    subtitles = open_subtitles(&source, generation, &news);
                }
            } else if sidecar.is_none() {
                // The same track as before, said again: the renderer listens only to what is
                // said since the latest seek, and the first seek of all (to where a film is
                // picked up) comes before it has heard what the track is.
                let _ = news.send(FromReader::Subtitles {
                    generation,
                    kind: subtitles.as_ref().map(SubtitleDecoder::kind),
                });
            }
            if let Some(choice) = second {
                sidecar2 = choice
                    .filter(|&i| i >= SIDECAR_BASE)
                    .and_then(|i| sidecars.get((i - SIDECAR_BASE) as usize).cloned());
                let inside = if sidecar2.is_some() { None } else { choice };
                if let Err(e) = source.select_second_subtitle(inside) {
                    eprintln!("[warn] {e}");
                }
                subtitles2 = None;
                if sidecar2.is_none() {
                    subtitles2 = open_second_subtitles(&source, generation, &news);
                }
            } else if sidecar2.is_none() {
                let _ = news.send(FromReader::SecondSubtitles {
                    generation,
                    kind: subtitles2.as_ref().map(SubtitleDecoder::kind),
                });
            }
            for (path, second) in [(&sidecar, false), (&sidecar2, true)] {
                if let Some(path) = path {
                    if !with_fonts.contains(path) {
                        with_fonts.push(path.clone());
                        send_fonts(path, &video_path, &news);
                    }
                    send_sidecar(path, generation, &news, second);
                }
            }
            let moved = shared.timed(|| source.seek(to));
            if let Some(file) = &mut outside {
                file.seek(to);
            }
            // Sound is silenced first: once the video thread sees the flush, the device's clock
            // no longer reports the old position.
            // What is asked of the sound has changed since it was opened (another speed,
            // night sound, the setting itself): a stream handed on undecoded is decoded
            // here from now on, or the other way about, through an output opened anew.
            let from = outside.as_ref().map_or(&source, |file| &file.source);
            if let Some(track) = from.audio_info()
                && sound
                    .as_ref()
                    .is_some_and(|path| !path.suits(&track, &shared))
            {
                let most_silence = sound.as_ref().map(|path| path.most_silence);
                // The old output goes first: there is one track, and the new one needs it.
                sound = None;
                match SoundPath::open(from, &track, device.as_deref(), &shared) {
                    Ok(mut path) => {
                        path.most_silence = most_silence.unwrap_or(MAX_LEADING_SILENCE);
                        let _ = news.send(FromReader::Device(SoundSetup {
                            clock: path.output.clock(),
                            controls: path.output.controls(),
                            sound: Sound {
                                track,
                                device: path.output.format().clone(),
                            },
                        }));
                        sound = Some(path);
                    }
                    Err(e) => eprintln!("[warn] playing on without sound: {e}"),
                }
            }
            if let Some(path) = &mut sound {
                path.decoder
                    .set_clear_speech(shared.clear_speech.load(Ordering::Relaxed));
                path.flush(shared.speed(), shared.night.load(Ordering::Relaxed));
            }
            video.clear();
            video.push_control(Item::Flush { generation, to });
            // A seek called off by a newer one (see `Shared::overtaken`) has not failed: the
            // newer one is next.
            if let Err(e) = moved
                && !shared.stale(generation)
            {
                video.push_control(Item::Failed(e.to_string()));
                idle = true;
            }
            continue;
        }

        let failed = match shared.timed(|| source.read()) {
            Ok(Read::Video(packet)) => {
                video.push(packet, generation, &shared, || {
                    tend(&mut sound, &mut outside, start, generation, &shared);
                    tell_if_lost(&sound, &mut lost_told, &mut quick_losses, &news, &shared);
                });
                None
            }
            // The video's own sound, unless a file next to it is playing instead.
            Ok(Read::Audio(packet)) => match sound.as_mut().filter(|_| outside.is_none()) {
                Some(path) => path.feed(Some(packet), start, generation, &shared).err(),
                None => None,
            },
            Ok(Read::Subtitle(packet)) => {
                if let Some(event) = subtitles.as_mut().and_then(|d| d.decode(packet)) {
                    let _ = news.send(FromReader::Subtitle { generation, event });
                }
                None
            }
            Ok(Read::SecondSubtitle(packet)) => {
                if let Some(event) = subtitles2.as_mut().and_then(|d| d.decode(packet)) {
                    let _ = news.send(FromReader::SecondSubtitle { generation, event });
                }
                None
            }
            Ok(Read::End) => {
                video.push_control(Item::End);
                if let Some(path) = sound.as_mut().filter(|_| outside.is_none()) {
                    let _ = path.feed(None, start, generation, &shared);
                    path.finish(start);
                }
                idle = true;
                None
            }
            // Called off, or no longer wanted either way: what to do instead is on its way.
            Err(_) if shared.stale(generation) => None,
            Err(e) => Some(e.to_string()),
        };
        if let Some(e) = failed {
            video.push_control(Item::Failed(e));
            idle = true;
        }
    }
}

// ---- The video thread -----------------------------------------------------------------------

/// Videos at up to this many pictures a second get frames in between; faster ones have them.
const SMOOTH_UP_TO: f64 = 31.0;
/// A maker that takes more than this share of the time between two pictures is given up on.
const SMOOTH_SHARE: f64 = 0.8;
/// Where the pictures between two are drawn by the renderer, one for each refresh of the
/// display, videos at up to this many pictures a second have their movement followed.
/// (Fewer on Windows, where a neural network finds it: 15 to 24 ms on an RTX 5080 drawing at
/// 240 refreshes a second, more than there is between two pictures at 60.)
const FOLLOW_UP_TO: f64 = if cfg!(windows) { 31.0 } else { 61.0 };
/// Pairs closer together than that, one after another, for a video to count as faster.
const FOLLOW_QUICK: u32 = 8;
/// Finding the movement may take this share of the time between two pictures: no frame is
/// made here that would need the rest, the video only has to keep coming. (Measured on an
/// M4 Max whose GPU three other programs were busy on: 25 to 30 ms of a film's 42, where
/// it takes 12 with the GPU to itself.) Judged once this many have been found, so that a
/// slow start does not decide for the whole film.
const FOLLOW_SHARE: f64 = 0.9;
const FOLLOW_JUDGED_AFTER: u32 = 48;

/// Makes the frame between each picture and the one before it, while the setting asks for
/// that and this video and this machine allow it.
#[derive(Default)]
struct Smoother {
    /// The setting the rest was decided for, and the retry it was asked for at.
    asked: u8,
    retry: u32,
    /// A maker being opened on a thread of its own: the system loads its models then, most
    /// of a second, and the video goes on as it is meanwhile.
    opening: Option<Receiver<Result<Interpolator, bsv_engine::Error>>>,
    maker: Option<Interpolator>,
    state: InBetween,
    /// The picture before, kept for as long as there is a maker.
    previous: Option<Frame>,
    /// When the picture before was to be shown, where only that is kept of it: the maker
    /// that follows movement keeps the picture itself.
    before: Option<f64>,
    /// What making one takes, in milliseconds, evened out; and how many went into it.
    took: f64,
    made: u32,
    /// Pictures closer together than a video at 60 a second has them, one after another.
    quick: u32,
}

impl Smoother {
    fn settle(&mut self, state: InBetween, why: &str, shared: &Shared) {
        if !why.is_empty() {
            eprintln!("[info] no frames in between: {why}");
        }
        self.maker = None;
        self.previous = None;
        self.before = None;
        self.state = state;
        shared.in_between.store(state as u8, Ordering::Relaxed);
    }

    /// The frame that belongs before `frame`, half-way from the picture before it, if one is
    /// to be shown. Call once for every picture, in order.
    ///
    /// Where the setting is for the renderer to draw the pictures between two itself, none
    /// comes back from here: the movement from the picture before is found and left on
    /// `frame`, for the renderer to draw by.
    fn between(&mut self, frame: &mut Frame, size: (u32, u32), shared: &Shared) -> Option<Frame> {
        let asked = shared.interpolation.load(Ordering::Relaxed);
        let retry = shared.in_between_retry.load(Ordering::Relaxed);
        if asked != self.asked || retry != self.retry {
            self.asked = asked;
            self.retry = retry;
            self.took = 0.0;
            self.made = 0;
            self.quick = 0;
            self.settle(InBetween::Off, "", shared);
            let method = match asked {
                1 => Some(Interpolation::System),
                2 => Some(Interpolation::Neural),
                3 => Some(Interpolation::Motion),
                _ => None,
            };
            self.opening = method.map(|method| {
                let (opened, opening) = channel();
                let _ = thread::Builder::new()
                    .name("in-between".into())
                    .spawn(move || {
                        let _ = opened.send(Interpolator::open(method, size.0, size.1));
                    });
                opening
            });
        }
        if let Some(opening) = &self.opening {
            match opening.try_recv() {
                Ok(Ok(maker)) => {
                    self.opening = None;
                    self.maker = Some(maker);
                    self.state = InBetween::On;
                    shared
                        .in_between
                        .store(InBetween::On as u8, Ordering::Relaxed);
                }
                Ok(Err(e)) => {
                    self.opening = None;
                    // The system's maker turns down a size of picture; the neural network
                    // takes any, and fails only where the machine cannot run it. The finder
                    // of movement opens at a size of its own, before any picture is seen:
                    // only the machine can have turned it down.
                    let state = if self.asked == Interpolation::Neural as u8
                        || self.asked == Interpolation::Motion as u8
                    {
                        InBetween::Unavailable
                    } else {
                        InBetween::Unsuited
                    };
                    self.settle(state, &e.to_string(), shared);
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.opening = None,
            }
        }
        if self.asked == Interpolation::Motion as u8 {
            if self.maker.is_some() {
                match shared.not_drawn.load(Ordering::Relaxed) {
                    NOT_DRAWN_BEHIND => self.settle(
                        InBetween::TooSlow,
                        "the graphics card has no time to draw them",
                        shared,
                    ),
                    NOT_DRAWN_CANNOT => self.settle(
                        InBetween::Unavailable,
                        "the renderer cannot draw them on this machine",
                        shared,
                    ),
                    _ => {}
                }
            }
            self.follow(frame, shared);
            return None;
        }
        let maker = self.maker.as_mut()?;
        let middle = match self.previous.take() {
            Some(before) => {
                let gap = frame.pts - before.pts;
                if gap > 0.0 && gap < 1.0 / SMOOTH_UP_TO {
                    self.settle(
                        InBetween::Unsuited,
                        "the video has more than 30 pictures a second",
                        shared,
                    );
                    return None;
                }
                // A gap in the times is a gap in the pictures: nothing is made across it.
                if gap <= 0.0 || gap > 0.2 {
                    None
                } else {
                    let started = Instant::now();
                    match maker.between(&before, frame) {
                        Ok(Between::Made(middle)) => {
                            let took = started.elapsed().as_secs_f64() * 1000.0;
                            // The first ones carry the maker's warming up.
                            self.made += 1;
                            if self.made > 2 {
                                self.took = if self.made == 3 {
                                    took
                                } else {
                                    self.took * 0.9 + took * 0.1
                                };
                                shared
                                    .in_between_ms
                                    .store((self.took as f32).to_bits(), Ordering::Relaxed);
                            }
                            if self.made > 14 && self.took > gap * 1000.0 * SMOOTH_SHARE {
                                let why = format!(
                                    "one takes {:.0} ms here, and the video leaves {:.0} ms between two pictures",
                                    self.took,
                                    gap * 1000.0
                                );
                                self.settle(InBetween::TooSlow, &why, shared);
                                return Some(middle);
                            }
                            Some(middle)
                        }
                        Ok(Between::Cut) => None,
                        Ok(Between::Unsuited) => {
                            self.settle(
                                InBetween::Unsuited,
                                "this kind of picture is not taken",
                                shared,
                            );
                            return None;
                        }
                        Err(e) => {
                            self.settle(InBetween::Unsuited, &e.to_string(), shared);
                            return None;
                        }
                    }
                }
            }
            None => None,
        };
        self.previous = frame.share();
        middle
    }

    /// Find the movement from the picture before to `frame` and leave it on the frame. A
    /// picture that gets none is shown as it is, and the ones around it are no worse for it.
    fn follow(&mut self, frame: &mut Frame, shared: &Shared) {
        let Some(maker) = self.maker.as_mut() else {
            return;
        };
        let gap = self
            .before
            .replace(frame.pts)
            .map(|before| frame.pts - before);
        // A Matroska file gives its times in whole milliseconds: 60 pictures a second are
        // 16 ms apart here and 17 there, and the 16 are not a faster video.
        // One such pair in a video of changing rate (a phone's recording) is passed over;
        // pair after pair is a video that is faster.
        let quick = gap.is_some_and(|gap| gap > 0.0 && gap < 1.0 / FOLLOW_UP_TO - 0.0011);
        self.quick = if quick { self.quick + 1 } else { 0 };
        if self.quick >= FOLLOW_QUICK {
            self.settle(
                InBetween::Unsuited,
                if cfg!(windows) {
                    "the video has more than 30 pictures a second"
                } else {
                    "the video has more than 60 pictures a second"
                },
                shared,
            );
            return;
        }
        // A gap in the times is a gap in the pictures: no movement is looked for across it,
        // nor across one too short to have been judged.
        let fresh = quick || !gap.is_some_and(|gap| gap > 0.0 && gap <= 0.2);
        let started = Instant::now();
        let noted = maker.note(frame, fresh);
        match noted {
            // Movement looked for and not found (another shot) took as long as any.
            Ok(Noted::Found) | Ok(Noted::Nothing) if !fresh => {
                let took = started.elapsed().as_secs_f64() * 1000.0;
                // The time there is between two pictures, as the clock on the wall has
                // it: half the film's own when it is played twice as fast.
                let speed = f64::from_bits(shared.speed.load(Ordering::Relaxed)).max(0.1);
                let gap = gap.unwrap_or(0.0) / speed;
                self.made += 1;
                if self.made > 2 {
                    self.took = if self.made == 3 {
                        took
                    } else {
                        self.took * 0.9 + took * 0.1
                    };
                    shared
                        .in_between_ms
                        .store((self.took as f32).to_bits(), Ordering::Relaxed);
                }
                if self.made > FOLLOW_JUDGED_AFTER && self.took > gap * 1000.0 * FOLLOW_SHARE {
                    let why = format!(
                        "finding the movement takes {:.0} ms here, and the video leaves {:.0} ms between two pictures",
                        self.took,
                        gap * 1000.0
                    );
                    self.settle(InBetween::TooSlow, &why, shared);
                }
            }
            Ok(Noted::Found) | Ok(Noted::Nothing) => {}
            Ok(Noted::Unsuited) => {
                self.settle(
                    InBetween::Unsuited,
                    "this kind of picture is not taken",
                    shared,
                );
            }
            Err(e) => self.settle(InBetween::Unsuited, &e.to_string(), shared),
        }
    }
}

fn video_loop(
    mut decoder: VideoDecoder,
    packets: Arc<PacketQueue>,
    out: SyncSender<FromVideo>,
    shared: Arc<Shared>,
) {
    let mut generation = 0u64;
    let mut skip_before = 0.0f64;
    let mut info_sent = false;
    let mut on_hardware = false;
    let mut smoother = Smoother::default();

    // Hand a message over, giving up if a seek or quit makes it stale while the queue is full.
    // Returns `false` only when the renderer is gone.
    let deliver = |mut message: FromVideo, generation: u64| -> bool {
        loop {
            match out.try_send(message) {
                Ok(()) => return true,
                Err(TrySendError::Disconnected(_)) => return false,
                Err(TrySendError::Full(back)) => message = back,
            }
            if shared.stale(generation) {
                return true;
            }
            // The renderer unparks us when it consumes a message, seeks or
            // closes. A token sent between try_send and park is retained.
            thread::park_timeout(Duration::from_millis(250));
        }
    };

    loop {
        if shared.quit.load(Ordering::Relaxed) {
            return;
        }
        // A decoder that works in its own time (the device's own, on Android) may not have
        // taken in all it was sent, or may owe pictures after the last packet. It is asked
        // again before it is sent more; a seek or the end of the session cuts that short.
        let owed = decoder.waiting();
        let item = if owed > PACKETS_OWED && !shared.stale(generation) {
            None
        } else {
            packets.pop(Duration::from_millis(if owed > 0 { 2 } else { 50 }))
        };
        let Some(item) = item else {
            if owed == 0 {
                continue;
            }
            if !receive_pictures(
                &mut decoder,
                &mut smoother,
                &mut info_sent,
                &mut on_hardware,
                skip_before,
                generation,
                &shared,
                &deliver,
            ) {
                return;
            }
            continue;
        };
        let sent = match item {
            Item::Flush { generation: g, to } => {
                decoder.flush(to);
                generation = g;
                skip_before = to;
                // The picture after a jump is no neighbour of the one before it.
                smoother.previous = None;
                smoother.before = None;
                continue;
            }
            Item::Failed(e) => {
                deliver(FromVideo::Failed(e), generation);
                continue;
            }
            Item::End => decoder.send(None),
            Item::Packet(packet) => decoder.send(Some(packet)),
        };
        if let Err(e) = sent {
            deliver(FromVideo::Failed(e.to_string()), generation);
            continue;
        }
        if !receive_pictures(
            &mut decoder,
            &mut smoother,
            &mut info_sent,
            &mut on_hardware,
            skip_before,
            generation,
            &shared,
            &deliver,
        ) {
            return;
        }
    }
}

/// The most packets a decoder may be holding untaken before it is sent no more.
const PACKETS_OWED: usize = 8;

/// Take every picture the decoder has ready and hand each to the renderer. Returns `false`
/// only when the renderer is gone.
#[allow(clippy::too_many_arguments)]
fn receive_pictures(
    decoder: &mut VideoDecoder,
    smoother: &mut Smoother,
    info_sent: &mut bool,
    on_hardware: &mut bool,
    skip_before: f64,
    generation: u64,
    shared: &Arc<Shared>,
    deliver: &dyn Fn(FromVideo, u64) -> bool,
) -> bool {
    loop {
        match decoder.receive() {
            Ok(Decoded::Some(mut frame)) => {
                // Again if the hardware has since handed the stream over to software.
                if !*info_sent || decoder.is_hardware() != *on_hardware {
                    *info_sent = true;
                    *on_hardware = decoder.is_hardware();
                    deliver(FromVideo::Info(decoder.info()), generation);
                }
                // After a seek the decoder starts at a keyframe before the target.
                if frame.pts + frame.duration <= skip_before {
                    continue;
                }
                let info = decoder.info();
                if let Some(middle) =
                    smoother.between(&mut frame, (info.width, info.height), shared)
                    && !deliver(
                        FromVideo::Frame {
                            generation,
                            frame: middle,
                        },
                        generation,
                    )
                {
                    return false;
                }
                if !deliver(FromVideo::Frame { generation, frame }, generation) {
                    return false;
                }
            }
            Ok(Decoded::NeedsPacket) => return true,
            Ok(Decoded::Finished) => {
                deliver(FromVideo::End { generation }, generation);
                return true;
            }
            Err(e) => {
                deliver(FromVideo::Failed(e.to_string()), generation);
                return true;
            }
        }
    }
}

// ---- The render thread ----------------------------------------------------------------------

/// Write the renderer's compiled shaders to their file, if any were compiled since `kept`
/// was taken. The file is replaced whole, so that a run stopped half-way leaves the old one.
fn keep_compiled(gpu: &Gpu, file: Option<&std::path::Path>, kept: &mut u64) {
    let Some(file) = file else { return };
    let mark = gpu.compiled_mark();
    if mark == *kept {
        return;
    }
    *kept = mark;
    if let Some(folder) = file.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    let unfinished = file.with_extension("cache.part");
    let written = std::fs::write(&unfinished, gpu.compiled())
        .and_then(|()| std::fs::rename(&unfinished, file));
    if let Err(e) = written {
        eprintln!(
            "[warn] cannot keep the compiled shaders in {}: {e}",
            file.display()
        );
    }
}

/// Loudness as heard is far from linear in amplitude: a squared control feels even.
fn gain_for(volume: f32, muted: bool) -> f32 {
    if muted { 0.0 } else { volume * volume }
}

/// Where to go next, with the track changes to make on the way: the sound track, the
/// subtitle track, and the second subtitle track shown at the top.
type Jump = (f64, Option<i32>, Option<Option<i32>>, Option<Option<i32>>);

/// Where time is to stand so that a picture is shown at all, when the first one there is
/// after a seek belongs to a later moment than the one asked for.
///
/// After a seek time stands still until a picture is on screen, and the renderer shows no
/// picture before its time: with the first picture later than where time stands, each waits
/// for the other, and the window stays black for good. A seek is made to land where the
/// picture asked for can be decoded (see `bsv_source_seek`), so this is for the film that
/// has no such picture: one whose video begins after its sound, or that starts in the middle
/// of a stretch, or with a gap in it. Time moves up to the first picture there is, and
/// playback goes on from it. With sound, which begins at the place asked for, time stands
/// there until the sound has reached it.
///
/// A picture is asked for a little ahead of time, at `moment` while time stands at
/// `position`: those in line before it have their refreshes first. Time moves to where the
/// first picture is the one asked for, not to that picture's own time, from which the
/// second or third would be asked for and the first never seen.
fn late_first_picture(
    waiting_for_picture: bool,
    position: f64,
    moment: f64,
    first_ahead: Option<f64>,
) -> Option<f64> {
    let first = first_ahead.filter(|&first| waiting_for_picture && first > moment)?;
    Some(first - (moment - position).max(0.0))
}

// Restrict sparse presentation to cinema cadences on fast displays.
// Fractional blends (e.g. 24 on 60) need a new drawable every refresh.
#[cfg(target_os = "macos")]
fn whole_repeats(hz: f64, fps: f64) -> bool {
    let ratio = hz / fps;
    hz >= 90.0
        && fps > 0.0
        && ratio.round() >= 3.0
        && (ratio - ratio.round()).abs() <= ratio.round() * 0.005
}

fn render_loop(
    target: Target,
    size: (u32, u32),
    mut display: Display,
    options: Options,
    commands: Receiver<Command>,
    status: &Mutex<Status>,
    (gone, away): (Arc<AtomicBool>, Arc<AtomicBool>),
) -> Result<(), bsv_engine::Error> {
    let mut gpu = match target {
        // SAFETY: `Player::start`'s caller keeps the layer (or window) alive until this thread is joined.
        #[cfg(target_os = "macos")]
        Target::Surface(layer) => unsafe { Gpu::for_metal_layer(layer.0) }?,
        #[cfg(windows)]
        Target::Surface(window) => unsafe { Gpu::for_window(window.0) }?,
        #[cfg(windows)]
        Target::Composition(adopt) => {
            let (gpu, swapchain) = Gpu::for_composition(size.0, size.1)?;
            adopt(swapchain as usize);
            gpu
        }
        // SAFETY: `Player::start_in_windows`'s caller keeps both alive until this thread is joined.
        #[cfg(target_os = "android")]
        Target::Windows(video, overlay) => unsafe { Gpu::for_android_windows(video.0, overlay.0) }?,
    };
    // Shaders compiled before are not compiled again: the upscaler's take seconds on some
    // systems, and without this they would at the start of every file.
    if let Some(data) = options
        .shader_cache
        .as_ref()
        .and_then(|file| std::fs::read(file).ok())
    {
        gpu.recall_compiled(&data);
    }
    let mut compiled_kept = gpu.compiled_mark();
    gpu.set_options(options.quality, &options.renderer_options)?;
    if let Err(e) = gpu.set_upscaler(options.upscaler) {
        eprintln!("[warn] {e}");
    }
    gpu.set_dolby_vision(options.dolby_vision);
    let mut picture = options.picture;
    gpu.set_picture(picture.shape, picture.cut, picture.fill);
    let mut smoothness = options.smoothness;
    // At every which refresh of the display a picture between two is drawn anew: more than
    // 1 once the GPU has shown that it has no time for one at each.
    let mut motion_every = 1u32;
    // The time between two refreshes and the speed that was chosen at: on another display or
    // at another speed it no longer holds (every third refresh is 40 pictures a second at
    // 120 Hz, and 20, fewer than the film's own, at 60), and a picture is tried at every
    // refresh again, to be eased anew if need be.
    let mut motion_eased_for: Option<(f64, f64)> = None;
    gpu.set_motion(
        motion_drawn(options.interpolation, smoothness),
        &crate::motion::curve(smoothness),
    );
    gpu.resize(size.0, size.1);

    let shared = Arc::new(Shared::new(options.interpolation));
    // Known before the sound is opened, which decides by them whether the stream can be
    // handed on undecoded. (The commands further down still set each of them in turn.)
    shared.pass_on.store(options.pass_on, Ordering::Relaxed);
    shared.night.store(options.night, Ordering::Relaxed);
    shared
        .speed
        .store(options.speed.to_bits(), Ordering::Relaxed);
    let stream = options.opened.file().is_none();
    let mut source = match &options.opened {
        Opened::File(path) => Source::open(path)?,
        Opened::Stream(address) => {
            let shared = shared.clone();
            Source::open_stream(address, move || {
                gone.load(Ordering::Relaxed) || shared.overtaken()
            })?
        }
        Opened::Shared(address) => {
            let shared = shared.clone();
            Source::open_stream(address, move || {
                gone.load(Ordering::Relaxed) || shared.overtaken()
            })?
        }
    };
    if !source.has_video() {
        return Err(bsv_engine::Error("the file has no video".into()));
    }
    let decoder = VideoDecoder::open_for(&source, options.hardware, &gpu)?;
    let mut info = decoder.info();
    let duration = info.duration;

    let chapters = crate::chapters::tidy(source.chapters(), duration);
    status.lock().unwrap().chapters = chapters;
    let mut tracks = source.tracks();
    for (name, data) in source.fonts() {
        gpu.add_font(&name, &data);
    }
    // Subtitle and sound files next to the video are looked for on the side: listing a
    // folder can wait on the system asking the user for access to it, and the film should not
    // wait with it. The sound files are also opened there, to learn what tracks they hold.
    let (found_tx, found_sidecars) = channel();
    let (sounds_tx, found_sounds) = channel();
    if let Some(path) = options.opened.file() {
        let path = path.to_string();
        let sound = options.sound;
        thread::Builder::new()
            .name("files beside".into())
            .spawn(move || {
                let _ = found_tx.send(sidecars::find(&path));
                let mut tracks: Vec<(Track, OutsideSound)> = Vec::new();
                if sound {
                    for file in sidecars::find_sound(&path) {
                        tracks.extend(outside_tracks(&file, tracks.len()));
                    }
                }
                let _ = sounds_tx.send(tracks);
            })
            .expect("spawn the search for files beside the video");
    } else {
        // A stream is an address, not a file in a folder: there is nowhere to look.
        let _ = found_tx.send(Vec::new());
        let _ = sounds_tx.send(Vec::new());
    }
    // Sound: the track chosen for this file before; else in the language asked for, when the
    // file has it; otherwise as the file prefers.
    let has =
        |kind: TrackKind, index: i32| tracks.iter().any(|t| t.kind == kind && t.index == index);
    if let Some(index) = options.audio_track.filter(|&i| has(TrackKind::Audio, i)) {
        let _ = source.select_audio(index);
    } else if let Some(track) = tracks.iter().find(|t| {
        t.kind == TrackKind::Audio && language::same(&t.language, &options.audio_language)
    }) {
        let _ = source.select_audio(track.index);
    }
    // Subtitles on from the start, in order of preference: a full track in the language asked
    // for; forced subtitles (signs, a line in another language), which are part of the film.
    // Anything else waits to be asked for. A subtitle file next to the video can still take
    // over when the search for one comes back.
    let subtitle = |wanted: &dyn Fn(&Track) -> bool| {
        tracks
            .iter()
            .find(|t| t.kind == TrackKind::Subtitle && wanted(t))
            .map(|t| t.index)
    };
    let in_language = |t: &Track| language::same(&t.language, &options.subtitle_language);
    let by_the_rules = || {
        subtitle(&|t| in_language(t) && !t.forced && !t.hearing_impaired)
            .or_else(|| subtitle(&|t| in_language(t)))
            .or_else(|| subtitle(&|t| t.forced))
    };
    // What was chosen for this file before comes first: a track inside it, a file next to it
    // (put on when the search for those comes back), or no subtitles at all.
    let mut subtitle_track = match options.subtitles {
        Some(None) => None,
        Some(Some(index)) if index >= SIDECAR_BASE => None,
        Some(Some(index)) if has(TrackKind::Subtitle, index) => Some(index),
        _ => by_the_rules(),
    };
    let chosen_by_language =
        subtitle_track.is_some_and(|i| tracks.iter().any(|t| t.index == i && in_language(t)));
    if subtitle_track.is_some() && source.select_subtitle(subtitle_track).is_err() {
        subtitle_track = None;
    }
    // A track of text at the top as well, in the language shown there in the last file.
    let mut second_track = (!options.second_subtitle_language.is_empty())
        .then(|| {
            tracks.iter().find(|t| {
                t.kind == TrackKind::Subtitle
                    && !t.bitmap
                    && !t.forced
                    && Some(t.index) != subtitle_track
                    && language::same(&t.language, &options.second_subtitle_language)
            })
        })
        .flatten()
        .map(|t| t.index);
    if second_track.is_some() && source.select_second_subtitle(second_track).is_err() {
        second_track = None;
    }
    let mut audio_track = source.audio_index().filter(|_| options.sound);

    let packets = Arc::new(PacketQueue::new());
    let (reader_commands, reader_rx) = channel();
    let (setup_tx, setup_rx) = channel();
    let (news_tx, news) = channel();
    let (frames_tx, frames) = sync_channel(frames_ahead(
        info.width,
        info.height,
        info.fps,
        info.hardware,
    ));

    let reader_thread = {
        let (packets, shared, sound) = (packets.clone(), shared.clone(), options.sound);
        let path = options.opened.file().unwrap_or_default().to_string();
        let device = options.sound_device.clone();
        thread::Builder::new()
            .name("read".into())
            .spawn(move || {
                read_loop(
                    source,
                    Reading {
                        sound_wanted: sound,
                        setup: setup_tx,
                        commands: reader_rx,
                        video: packets,
                        news: news_tx,
                        shared,
                        path,
                        device,
                    },
                )
            })
            .expect("spawn the reading thread")
    };
    let video_thread = {
        let (packets, shared) = (packets.clone(), shared.clone());
        thread::Builder::new()
            .name("video".into())
            .spawn(move || video_loop(decoder, packets, frames_tx, shared))
            .expect("spawn the video thread")
    };

    let setup = setup_rx.recv_timeout(Duration::from_secs(5)).ok().flatten();
    let mut sound = setup.as_ref().map(|s| s.sound.clone());
    if sound.is_none() {
        audio_track = None;
    }
    let mut timeline = Timeline {
        sound: setup.map(|s| (s.clock, s.controls)),
        system: SystemClock::stopped_at(0.0, 1.0),
        held: true,
        floor: 0.0,
        audio_delay: options.audio_delay,
        speed: 1.0,
    };

    let mut mode = options.mode;
    let mut auto_hdr = options.auto_hdr;
    let mut output = plan_with(&display, &info.source(), mode, auto_hdr);
    // For SDR shown as HDR: how far each picture's highlights go, steady within a scene.
    let mut scene = Scene::new();
    let mut scene_generation = 0u64;
    // The same where a picture's levels are read only as it is drawn (Android).
    let mut scene_as_drawn = Scene::new();
    let mut generation = 0u64;
    // Paused by the user, held for the display, or both: time stands while either is so.
    let mut standing = Standing::default();
    let mut ended = false;
    // After opening or seeking, time stands still until the first picture is on screen.
    let mut waiting_for_picture = true;
    // A stream ran dry while playing: time stands still until enough of it has arrived.
    let mut ran_dry = false;
    let mut underruns_seen = 0u64;
    let mut volume = options.volume;
    let mut muted = options.muted;
    let mut stats = RenderStats::default();
    // How the GPU is keeping up: see `Status::picture_gpu_ms` and `Status::late`.
    let mut gpu_peak = (Instant::now(), 0f32, 0f32);
    let mut pictures = (0u32, 0u32);
    // Of those, the ones drawn between two of the film's: last second's, and this one's.
    let mut betweens = (0u32, 0u32);
    let mut late = 0u64;
    // A GPU that keeps missing refreshes is asked for less in steps, and one at a time:
    // first without the upscaling network, the dearest thing asked of it (`strain`); then
    // with fewer pictures drawn between two of the film's, or none (`ease_motion`); and only
    // when those are settled at a lower quality (`keeping_up`).
    //
    // Whether the GPU keeps up with the upscaling network, and the refreshes missed up to
    // the second before this one.
    let mut strain = crate::strain::Strain::default();
    // The network the user chose, whatever `strain` has done with it since.
    let mut upscaler = options.upscaler;
    // The second being counted had a pause or a wait for data in it.
    let mut held = false;
    let mut late_before = 0u64;
    // The quality pictures are drawn at, which is lower than the one asked for (`eased`)
    // once the GPU has kept missing refreshes at it.
    let mut drawn_at = options.quality;
    let mut eased: Option<Quality> = None;
    let mut keeping_up = crate::ease::KeepingUp::default();
    // While the display changes its rate (see `Player::display_changing`): since when, and
    // how many refreshes running have come one after another again.
    let mut unsettled: Option<(Instant, u32)> = None;
    let mut failures = 0u32;
    // The time the last picture was drawn for.
    let mut drawn_for = f64::MIN;
    // That time goes on by one refresh of the display at a time, steered by the clock.
    #[cfg(not(target_os = "android"))]
    let mut pacer = crate::pace::Pacer::default();
    // When the sound belonging to the last picture is over.
    let mut over_at: Option<Instant> = None;
    let mut result = Ok(());
    // Commands the loop gives itself: the starting position, a subtitle file that turned up.
    let mut pending: VecDeque<Command> = VecDeque::new();
    if options.start > 0.0 {
        pending.push_back(Command::SeekBy(options.start));
    }
    if options.speed != 1.0 {
        pending.push_back(Command::SetSpeed(options.speed));
    }
    // The file's own loudness evened out: where it is going, where it is, and since when.
    let mut level_wanted = 0.0f64;
    let mut level_now = 0.0f64;
    let mut level_moved = Instant::now();
    let mut fade = 1.0f32;
    let mut night = false;
    if options.night {
        pending.push_back(Command::SetNight(true));
    }
    let mut clear_speech = false;
    if options.clear_speech {
        pending.push_back(Command::SetClearSpeech(true));
    }
    let mut speed = 1.0;
    let mut subtitle_delay = 0.0;
    if options.subtitle_delay != 0.0 {
        pending.push_back(Command::SetSubtitleDelay(options.subtitle_delay));
    }
    // Picture subtitles are let go once they are over: shown later, they have to be read again.
    let mut picture_subtitles = false;
    let mut sidecars_known = false;
    // Every subtitle file there is a track for, and those opened by hand before the search
    // for the ones near the video came back (their tracks are numbered after the found ones).
    let mut sidecar_files: Vec<String> = Vec::new();
    let mut opened_early: Vec<String> = Vec::new();
    // The same for sound files: one entry for each of their tracks.
    let mut sounds_known = false;
    let mut sound_files: Vec<OutsideSound> = Vec::new();
    let mut sounds_opened_early: Vec<String> = Vec::new();
    // Subtitles glide out of the controls' way rather than jump.
    let mut lift_wanted = options.subtitle_lift;
    let mut lift = options.subtitle_lift;
    gpu.set_subtitle_lift(lift);
    gpu.set_subtitle_look(options.subtitle_scale, options.subtitle_nits);
    gpu.set_subtitle_style(options.subtitle_style);
    gpu.set_adjustment(options.adjustment);

    let mut resting = false;
    // Drawings in a row of a picture that was to be raised and came out plain.
    const PLAIN_DRAWS_MOST: u32 = 30;
    let mut plain_draws = 0u32;
    'playing: loop {
        #[cfg(target_os = "macos")]
        let mut redraw = false;
        // A paused surface retains its last drawable. Commands wake us
        // immediately. Periodically check the separate channels for fonts,
        // subtitles, devices and newly discovered sidecars.
        if resting && pending.is_empty() {
            match commands.recv_timeout(Duration::from_millis(150)) {
                Ok(command) => pending.push_back(command),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        loop {
            let command = match pending.pop_front() {
                Some(command) => Ok(command),
                None => commands.try_recv(),
            };
            if command.is_ok() {
                #[cfg(target_os = "macos")]
                {
                    redraw = true;
                }
                resting = false;
                plain_draws = 0;
            }
            let mut jump: Option<Jump> = None;
            match command {
                Ok(Command::Quit) | Err(TryRecvError::Disconnected) => break 'playing,
                Ok(Command::Resize(w, h)) => gpu.resize(w, h),
                #[cfg(windows)]
                Ok(Command::Scale(scale)) => gpu.set_scale(scale),
                #[cfg(not(windows))]
                Ok(Command::Scale(_)) => {}
                Ok(Command::Step(step)) => {
                    if standing.pause() == Turn::Stops {
                        timeline.hold();
                    }
                    let frame = if info.fps > 1.0 {
                        1.0 / info.fps
                    } else {
                        1.0 / 24.0
                    };
                    let limit = if duration > 0.0 {
                        (duration - 0.5).max(0.0)
                    } else {
                        f64::MAX
                    };
                    if step > 0 {
                        // The next picture is already decoded: time moves on by one of them.
                        timeline.floor = (timeline.floor + frame * step as f64).min(limit);
                    } else {
                        // The one before has gone: it is decoded again from its keyframe.
                        let to = (timeline.floor + frame * step as f64).max(0.0);
                        jump = Some((to, None, None, None));
                    }
                }
                Ok(Command::SetLevel(db)) => level_wanted = db,
                Ok(Command::SetFade(share)) => fade = share.clamp(0.0, 1.0),
                Ok(Command::SetClearSpeech(wanted)) => {
                    if wanted != clear_speech {
                        clear_speech = wanted;
                        shared.clear_speech.store(wanted, Ordering::Relaxed);
                        // The sound is made again from here with the new mix.
                        jump = Some((timeline.position(), None, None, None));
                    }
                }
                Ok(Command::SetPassOn(wanted)) => {
                    if wanted != shared.pass_on.swap(wanted, Ordering::Relaxed) {
                        // Asked for again, the output is offered the stream again.
                        shared.pass_on_refused.store(false, Ordering::Relaxed);
                        shared.pass_on_retry.store(false, Ordering::Relaxed);
                        // The sound is opened again from here, the other way.
                        jump = Some((timeline.position(), None, None, None));
                    }
                }
                Ok(Command::SetNight(wanted)) => {
                    if wanted != night {
                        night = wanted;
                        shared.night.store(night, Ordering::Relaxed);
                        // The sound is made again from here through the new filters.
                        jump = Some((timeline.position(), None, None, None));
                    }
                }
                Ok(Command::SetSoundDevice(wanted)) => {
                    // Where playback is, read before the reading thread lets go of the old
                    // output and the clock it tells.
                    let here = timeline.position();
                    let _ = reader_commands.send(ReaderCommand::Device(wanted));
                    // The sound starts again from here through the new output.
                    if sound.is_some() {
                        jump = Some((here, None, None, None));
                    }
                }
                Ok(Command::SetPicture(wanted)) => {
                    picture = wanted;
                    gpu.set_picture(picture.shape, picture.cut, picture.fill);
                }
                Ok(
                    pause @ (Command::TogglePause | Command::Pause | Command::HoldForDisplay(_)),
                ) => {
                    let turn = match pause {
                        Command::HoldForDisplay(held) => standing.hold(held),
                        Command::Pause => standing.pause(),
                        _ => standing.toggle_pause(),
                    };
                    match turn {
                        Turn::Stops => timeline.hold(),
                        Turn::Goes if !waiting_for_picture && !ended && !ran_dry => timeline.run(),
                        Turn::Goes | Turn::Same => {}
                    }
                }
                Ok(seek @ (Command::SeekBy(_) | Command::SeekTo(_))) => {
                    let limit = if duration > 0.0 {
                        (duration - 0.5).max(0.0)
                    } else {
                        f64::MAX
                    };
                    let wanted = match seek {
                        Command::SeekBy(delta) => timeline.position() + delta,
                        Command::SeekTo(position) => position,
                        _ => unreachable!(),
                    };
                    jump = Some((wanted.clamp(0.0, limit), None, None, None));
                }
                Ok(Command::SelectAudio(index)) => {
                    let known = tracks
                        .iter()
                        .any(|t| t.kind == TrackKind::Audio && t.index == index);
                    // A sound file can be put on even when the video has no sound of its
                    // own, and so no device has been opened yet.
                    let possible = options.sound && (sound.is_some() || index >= SOUND_BASE);
                    if known && possible && audio_track != Some(index) {
                        audio_track = Some(index);
                        jump = Some((timeline.position(), Some(index), None, None));
                    }
                }
                Ok(Command::SelectSubtitle(choice)) => {
                    let known = choice.is_none_or(|i| {
                        tracks
                            .iter()
                            .any(|t| t.kind == TrackKind::Subtitle && t.index == i)
                    });
                    if known && subtitle_track != choice {
                        subtitle_track = choice;
                        // The old track's lines go at once; the new track's arrive after the jump.
                        gpu.begin_subtitles(None, None, (info.width, info.height));
                        // One track is not shown twice: at the bottom, it leaves the top.
                        let second = (choice.is_some() && choice == second_track).then(|| {
                            second_track = None;
                            gpu.begin_second_subtitles(None, None, (info.width, info.height));
                            None
                        });
                        jump = Some((timeline.position(), None, Some(choice), second));
                    }
                }
                Ok(Command::SelectSecondSubtitle(choice)) => {
                    // Text only: pictures are drawn for the bottom of the frame.
                    let known = choice.is_none_or(|i| {
                        tracks
                            .iter()
                            .any(|t| t.kind == TrackKind::Subtitle && t.index == i && !t.bitmap)
                    });
                    if known
                        && second_track != choice
                        && (choice.is_none() || choice != subtitle_track)
                    {
                        second_track = choice;
                        gpu.begin_second_subtitles(None, None, (info.width, info.height));
                        jump = Some((timeline.position(), None, None, Some(choice)));
                    }
                }
                Ok(Command::Display(d)) => {
                    if (d.refresh_hz - display.refresh_hz).abs() > 0.01 {
                        // It is back, at another rate: the pace is found anew at that.
                        away.store(false, Ordering::Relaxed);
                        unsettled = Some((Instant::now(), 0));
                        #[cfg(not(target_os = "android"))]
                        pacer.reset();
                    }
                    display = *d;
                    output = plan_with(&display, &info.source(), mode, auto_hdr);
                }
                Ok(Command::CycleHdrMode) => {
                    mode = mode.next();
                    output = plan_with(&display, &info.source(), mode, auto_hdr);
                }
                Ok(Command::VolumeBy(step)) => {
                    volume = (volume + step).clamp(0.0, 1.0);
                    muted = false;
                }
                Ok(Command::SetVolume(v)) => {
                    volume = v.clamp(0.0, 1.0);
                    muted = false;
                }
                Ok(Command::ToggleMute) => muted = !muted,
                Ok(Command::SubtitleLift(pixels)) => lift_wanted = pixels,
                Ok(Command::SubtitleLook { scale, nits }) => gpu.set_subtitle_look(scale, nits),
                Ok(Command::SubtitleStyle(style)) => gpu.set_subtitle_style(style),
                Ok(Command::SetAdjustment(adjustment)) => gpu.set_adjustment(adjustment),
                Ok(Command::SetQuality(quality)) => {
                    if let Err(e) = gpu.set_options(quality, &options.renderer_options) {
                        eprintln!("[warn] {e}");
                    }
                    // Chosen by hand: that is what is drawn, until it proves too much again.
                    drawn_at = quality;
                    eased = None;
                    keeping_up.reset();
                }
                Ok(Command::SetInterpolation(method)) => {
                    shared
                        .interpolation
                        .store(method.map_or(0, |i| i as u8), Ordering::Relaxed);
                    // Asked anew: tried at every refresh again. Where the video thread had
                    // given it up (the GPU or the finding too slow, this video not taken),
                    // it tries again too; one that is at work is left to go on.
                    let given_up = shared.not_drawn.swap(0, Ordering::Relaxed) != 0
                        || shared.in_between.load(Ordering::Relaxed) != InBetween::On as u8;
                    if method.is_some() && given_up {
                        shared.in_between_retry.fetch_add(1, Ordering::Relaxed);
                    }
                    motion_every = 1;
                    motion_eased_for = None;
                    gpu.set_motion_every(1);
                    keeping_up.reset();
                    gpu.set_motion(
                        motion_drawn(method, smoothness),
                        &crate::motion::curve(smoothness),
                    );
                }
                Ok(Command::SetSmoothness(wanted)) => {
                    smoothness = wanted.clamp(0.0, 1.0);
                    let asked =
                        shared.interpolation.load(Ordering::Relaxed) == Interpolation::Motion as u8;
                    let on =
                        asked && smoothness > 0.0 && shared.not_drawn.load(Ordering::Relaxed) == 0;
                    gpu.set_motion(on, &crate::motion::curve(smoothness));
                }
                Ok(Command::SetUpscaler(chosen)) => {
                    upscaler = chosen;
                    if let Err(e) = gpu.set_upscaler(upscaler) {
                        eprintln!("[warn] {e}");
                    }
                    strain.reset();
                    late_before = late;
                    keeping_up.reset();
                }
                Ok(Command::SetAudioDelay(seconds)) => timeline.audio_delay = seconds,
                Ok(Command::SetSpeed(wanted)) => {
                    let wanted = wanted.clamp(MIN_SPEED, MAX_SPEED);
                    if (wanted - speed).abs() > 1e-3 {
                        speed = wanted;
                        shared.speed.store(speed.to_bits(), Ordering::Relaxed);
                        timeline.speed = speed;
                        // The sound is made again from here at the new speed, and the clock
                        // counts from here at it.
                        jump = Some((timeline.position(), None, None, None));
                    }
                }
                Ok(Command::SetSubtitleDelay(seconds)) => {
                    let seconds = seconds.clamp(-MAX_SUBTITLE_DELAY, MAX_SUBTITLE_DELAY);
                    let later = seconds > subtitle_delay;
                    subtitle_delay = seconds;
                    gpu.set_subtitle_delay(seconds);
                    shared
                        .read_ahead
                        .store((-seconds).max(0.0).to_bits(), Ordering::Relaxed);
                    if later && picture_subtitles {
                        jump = Some((timeline.position(), None, None, None));
                    }
                }
                Ok(Command::AddSubtitles(file)) if !sidecars_known => opened_early.push(file),
                Ok(Command::AddSubtitles(file)) => {
                    let number = match sidecar_files.iter().position(|known| *known == file) {
                        Some(number) => number,
                        None => {
                            let title = std::path::Path::new(&file)
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            let opened = Sidecar {
                                path: file.clone(),
                                title,
                                ..Sidecar::default()
                            };
                            tracks.push(sidecar_track(sidecar_files.len(), &opened));
                            sidecar_files.push(file);
                            let _ = reader_commands
                                .send(ReaderCommand::Sidecars(sidecar_files.clone()));
                            sidecar_files.len() - 1
                        }
                    };
                    pending.push_back(Command::SelectSubtitle(Some(SIDECAR_BASE + number as i32)));
                }
                Ok(Command::AddSound(file)) if !sounds_known => sounds_opened_early.push(file),
                Ok(Command::AddSound(file)) => {
                    let first = match sound_files.iter().position(|known| known.path == file) {
                        Some(number) => Some(number),
                        None => {
                            let title = std::path::Path::new(&file)
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            let opened = Sidecar {
                                path: file,
                                title,
                                ..Sidecar::default()
                            };
                            let number = sound_files.len();
                            let added = outside_tracks(&opened, number);
                            let any = !added.is_empty();
                            for (track, file) in added {
                                tracks.push(track);
                                sound_files.push(file);
                            }
                            let _ =
                                reader_commands.send(ReaderCommand::Sounds(sound_files.clone()));
                            any.then_some(number)
                        }
                    };
                    if let Some(number) = first {
                        pending.push_back(Command::SelectAudio(SOUND_BASE + number as i32));
                    }
                }
                Ok(Command::SetDolbyVision(apply)) => {
                    gpu.set_dolby_vision(apply);
                    // Frames already decoded were taken the other way: decode again from here.
                    if info
                        .dolby_vision
                        .is_some_and(|dv| dv.base_layer().is_some())
                    {
                        jump = Some((timeline.position(), None, None, None));
                    }
                }
                Ok(Command::SetHdrMode(m)) => {
                    mode = m;
                    output = plan_with(&display, &info.source(), mode, auto_hdr);
                }
                Ok(Command::SetAutoHdr(a)) => {
                    auto_hdr = a;
                    output = plan_with(&display, &info.source(), mode, auto_hdr);
                }
                Err(TryRecvError::Empty) => break,
            }
            if let Some((to, audio, subtitle, second)) = jump {
                generation += 1;
                shared.generation.store(generation, Ordering::Relaxed);
                video_thread.thread().unpark();
                let _ = reader_commands.send(ReaderCommand::Seek {
                    to,
                    generation,
                    audio,
                    subtitle,
                    second,
                });
                gpu.reset();
                gpu.clear_subtitles();
                gpu.clear_second_subtitles();
                drawn_for = f64::MIN;
                over_at = None;
                timeline.jump(to);
                waiting_for_picture = true;
                ran_dry = false;
                ended = false;
            }
        }
        if (lift - lift_wanted).abs() > 0.5 {
            lift += (lift_wanted - lift) * 0.18;
            gpu.set_subtitle_lift(lift);
        }
        // The search for subtitle files next to the video has come back.
        if !sidecars_known && let Ok(found) = found_sidecars.try_recv() {
            sidecars_known = true;
            for (n, file) in found.iter().enumerate() {
                tracks.push(sidecar_track(n, file));
                sidecar_files.push(file.path.clone());
            }
            let _ = reader_commands.send(ReaderCommand::Sidecars(sidecar_files.clone()));
            // A file someone put next to the video is shown without being asked for, unless a
            // track in the preferred language is already on and this file is not in it.
            let wanted = match options.subtitles {
                // The file chosen for this video before, if it is still there.
                Some(Some(index)) if index >= SIDECAR_BASE => {
                    Some((index - SIDECAR_BASE) as usize).filter(|&n| n < found.len())
                }
                // Any other choice made by hand stands.
                Some(_) => None,
                None => found
                    .iter()
                    .position(|f| language::same(&f.language, &options.subtitle_language))
                    .or((!chosen_by_language && !found.is_empty()).then(|| {
                        // Not the language that goes at the top, while there is another.
                        found
                            .iter()
                            .position(|f| {
                                options.second_subtitle_language.is_empty()
                                    || !language::same(
                                        &f.language,
                                        &options.second_subtitle_language,
                                    )
                            })
                            .unwrap_or(0)
                    })),
            };
            if let Some(n) = wanted {
                pending.push_back(Command::SelectSubtitle(Some(SIDECAR_BASE + n as i32)));
            }
            // At the top, a file in the language shown there in the last file, when nothing
            // inside this one was.
            if second_track.is_none() && !options.second_subtitle_language.is_empty() {
                let bottom = wanted.map(|n| SIDECAR_BASE + n as i32).or(subtitle_track);
                let top = (0..found.len()).find(|&n| {
                    Some(SIDECAR_BASE + n as i32) != bottom
                        && language::same(&found[n].language, &options.second_subtitle_language)
                });
                if let Some(n) = top {
                    pending.push_back(Command::SelectSecondSubtitle(Some(SIDECAR_BASE + n as i32)));
                }
            }
            // What was opened by hand meanwhile comes after, and so is what ends up showing.
            pending.extend(opened_early.drain(..).map(Command::AddSubtitles));
        }
        // The search for sound files next to the video has come back.
        if !sounds_known && let Ok(found) = found_sounds.try_recv() {
            sounds_known = true;
            let wanted = sound_file_wanted(&options, &tracks, &found);
            for (track, file) in found {
                tracks.push(track);
                sound_files.push(file);
            }
            let _ = reader_commands.send(ReaderCommand::Sounds(sound_files.clone()));
            if let Some(n) = wanted {
                pending.push_back(Command::SelectAudio(SOUND_BASE + n as i32));
            }
            pending.extend(sounds_opened_early.drain(..).map(Command::AddSound));
        }
        // Subtitles and track changes from the reading thread.
        while let Ok(item) = news.try_recv() {
            resting = false;
            match item {
                FromReader::Subtitles {
                    generation: g,
                    kind,
                } if g == generation => {
                    picture_subtitles = matches!(kind, Some(SubtitleKind::Pictures));
                    let track = tracks.iter().find(|t| Some(t.index) == subtitle_track);
                    gpu.begin_subtitles(kind.as_ref(), track, (info.width, info.height));
                }
                FromReader::Subtitle {
                    generation: g,
                    event,
                } if g == generation => gpu.push_subtitle(event),
                FromReader::SecondSubtitles {
                    generation: g,
                    kind,
                } if g == generation => {
                    let track = tracks.iter().find(|t| Some(t.index) == second_track);
                    gpu.begin_second_subtitles(kind.as_ref(), track, (info.width, info.height))
                }
                FromReader::SecondSubtitle {
                    generation: g,
                    event,
                } if g == generation => gpu.push_second_subtitle(event),
                // Left over from before the last seek.
                FromReader::Subtitles { .. }
                | FromReader::Subtitle { .. }
                | FromReader::SecondSubtitles { .. }
                | FromReader::SecondSubtitle { .. } => {}
                FromReader::Font { name, data } => gpu.add_font(&name, &data),
                FromReader::Sound(track) => {
                    if let Some(sound) = &mut sound {
                        sound.track = track;
                    }
                }
                FromReader::Playing(track) => audio_track = track,
                FromReader::Device(setup) => {
                    timeline.adopt(setup.clock, setup.controls);
                    sound = Some(setup.sound);
                }
                // Unplugged or switched off: on through the system's own output.
                FromReader::DeviceLost => {
                    eprintln!("[warn] the sound output went away: playing through the system's");
                    pending.push_back(Command::SetSoundDevice(None));
                }
                FromReader::PassOnAgain => pending.push_back(Command::SetSoundDevice(None)),
            }
        }
        if resting {
            continue;
        }
        // Towards the level wanted at 6 dB a second: a change heard as a turn of the knob,
        // not a jump.
        let moved = level_moved.elapsed().as_secs_f64();
        level_moved = Instant::now();
        let step = 6.0 * moved;
        level_now += (level_wanted - level_now).clamp(-step, step);
        if let Some((_, controls)) = &timeline.sound {
            let level = 10f64.powf(level_now / 20.0) as f32;
            controls.set_gain(gain_for(volume, muted) * level * fade * fade);
        }
        // A stream whose download has not reached this place: the reading thread is waiting
        // for data, and what was read before has run out. That is the sound first, as a
        // rule (while a read waits nothing feeds the device, which holds a fraction of a
        // second), or else the video left to decode. Time is held, as it is after a seek, so
        // that the picture and the sound go on together from here; left running it would
        // pass over what arrives late. It runs again once there is enough to go on with.
        let read_waiting = stream && shared.read_waiting();
        let underruns = timeline
            .sound
            .as_ref()
            .map_or(0, |(clock, _)| clock.underruns());
        let sound_out = underruns > underruns_seen;
        underruns_seen = underruns;
        if !ran_dry {
            let out = sound_out || packets.ahead() <= 0.0;
            if read_waiting && out && !waiting_for_picture && !ended {
                ran_dry = true;
                timeline.hold();
            }
        } else if !read_waiting
            && (packets.ahead() >= ENOUGH_TO_GO_ON || shared.read_out.load(Ordering::Relaxed))
        {
            ran_dry = false;
            if !standing.stands() && !ended {
                timeline.run();
            }
        }

        let vsync = if display.refresh_hz > 1.0 {
            1.0 / display.refresh_hz
        } else {
            1.0 / 60.0
        };
        let mut new_info = None;
        let mut decode_error = None;
        let sdr_film = !info.source().is_hdr();
        let mut pull = || -> Pull {
            // The queue may ask several times in one render: once told to wait, it keeps waiting.
            if new_info.is_some() {
                return Pull::Pending;
            }
            loop {
                let message = frames.try_recv();
                if message.is_ok() {
                    video_thread.thread().unpark();
                }
                match message {
                    Ok(FromVideo::Frame {
                        generation: g,
                        mut frame,
                    }) if g == generation => {
                        // How far its highlights go is settled here, from the picture itself
                        // and those before it: before it is drawn, so a cut is right from
                        // its first picture on. For every SDR picture, raised just now or
                        // not: one that stands still when raising is turned on has it then.
                        if sdr_film {
                            if scene_generation != generation {
                                // After a jump the pictures before mean nothing.
                                scene.reset();
                                scene_generation = generation;
                            }
                            if let Some(light) = frame.light() {
                                frame.expand_share = scene.share(&light, frame.duration);
                            }
                        }
                        return Pull::Frame(frame);
                    }
                    Ok(FromVideo::End { generation: g }) if g == generation => return Pull::End,
                    // Left over from before the last seek.
                    Ok(FromVideo::Frame { .. } | FromVideo::End { .. }) => continue,
                    Ok(FromVideo::Info(i)) => {
                        // Stop here: the frames that follow must be shown under a plan made
                        // with this information, which happens before the next render.
                        new_info = Some(i);
                        return Pull::Pending;
                    }
                    Ok(FromVideo::Failed(e)) => {
                        decode_error = Some(e);
                        return Pull::End;
                    }
                    Err(TryRecvError::Empty) => return Pull::Pending,
                    Err(TryRecvError::Disconnected) => return Pull::End,
                }
            }
        };

        // A picture drawn now is seen once those in line before it have had their refresh
        // each (measured on the Mac at 120 Hz: 20 to 30 ms, with three in line), so the one
        // drawn is the one that belongs to that moment: it then meets its sound. Never an
        // earlier time than the last one, which the queue of frames could not go back to.
        #[cfg(target_os = "macos")]
        let tick = Instant::now();
        #[cfg(target_os = "macos")]
        let clocked = {
            // Pictures drawn between two of the film's are a new one at every refresh:
            // nothing is repeated, so there is nothing to wait out on the display's clock,
            // and a picture a little late would lose a whole refresh to that wait. The
            // surface paces them, as it does a film whose pictures share refreshes.
            let smoothing = shared.interpolation.load(Ordering::Relaxed)
                == Interpolation::Motion as u8
                && smoothness > 0.0
                && shared.not_drawn.load(Ordering::Relaxed) == 0
                && shared.in_between.load(Ordering::Relaxed) == InBetween::On as u8;
            let eligible = !timeline.held
                && !smoothing
                && !waiting_for_picture
                && !ended
                && !display.builtin
                && !away.load(Ordering::Relaxed)
                && unsettled.is_none()
                && subtitle_track.is_none()
                && second_track.is_none()
                && !stats.interlaced
                && whole_repeats(display.refresh_hz, stats.fps * speed);
            gpu.wait_refresh(
                if eligible { display.id as u32 } else { 0 },
                display.refresh_hz,
                redraw,
            )
        };
        let ahead = gpu.frames_in_line() as f64 * vsync;
        // In the film's own time, which runs `speed` times as fast as the display's.
        let due = timeline.position() + ahead * speed;
        // The clock is read at an uneven moment of each refresh: left as read, it sends a
        // film's frame to the screen for four refreshes and the next for six. On Android
        // the system times each picture itself.
        #[cfg(not(target_os = "android"))]
        let due = if timeline.held {
            pacer.reset();
            due
        } else {
            pacer.moment(due, vsync * speed)
        };
        let moment = due.max(drawn_for);
        #[cfg(target_os = "macos")]
        let asked = if clocked { tick } else { Instant::now() };
        #[cfg(not(target_os = "macos"))]
        let asked = Instant::now();
        // There each picture is given the moment it is due at, which depends on the speed.
        #[cfg(target_os = "android")]
        gpu.set_speed(speed);
        let mut judge = |light: &bsv_engine::Light, seconds: f64, fresh: bool| -> f32 {
            let Some(expand) = output.expand else {
                return 0.0;
            };
            if fresh {
                scene_as_drawn.reset();
            }
            scene_as_drawn.next(light, seconds, expand.white_nits, output.peak_nits)
        };
        match gpu.render(moment, vsync * speed, &output, &mut pull, &mut judge) {
            Ok((RenderStatus::Shown, s)) => {
                failures = 0;
                stats = s;
                // What is to become of the upscaling network after this refresh, and whether
                // its trial was begun in it by the count kept for the quality.
                let mut verdict = Verdict::Stay;
                let mut hastened = false;
                // The call returns at the display's next refresh. One that took the time of
                // two had a picture still on the GPU when its refresh came.
                let refreshes = asked.elapsed().as_secs_f64() / vsync;
                let changing = away.load(Ordering::Relaxed);
                if let Some((eased_vsync, eased_speed)) = motion_eased_for
                    && ((vsync - eased_vsync).abs() > 0.02 * eased_vsync
                        || (speed - eased_speed).abs() > 1e-6)
                {
                    println!(
                        "Smooth:  another display or another speed: a picture between two is tried at every refresh again"
                    );
                    motion_every = 1;
                    motion_eased_for = None;
                    gpu.set_motion_every(1);
                    keeping_up.reset();
                }
                if changing && unsettled.is_none() {
                    unsettled = Some((Instant::now(), 0));
                    // Refreshes missed at the old rate say nothing of the new one: what
                    // was counted against the upscaling network is forgotten, and a trial
                    // without it that this falls into is made again there, if need be.
                    if strain.display_changed() {
                        eprintln!(
                            "[info] the display changes its rate: the upscaling network is back, to be tried again at the new one"
                        );
                        if let Err(e) = gpu.set_upscaler(upscaler) {
                            eprintln!("[warn] {e}");
                        }
                        keeping_up.reset();
                    }
                }
                if let Some((since, in_step)) = &mut unsettled {
                    // A display changing its rate goes dark for a second or more (measured
                    // on a 4K monitor: the change takes 0.8 s, and for two seconds after
                    // it pictures come evenly, then unevenly again, by turns). The
                    // refreshes that pass meanwhile are not pictures the GPU was slow
                    // with: none is counted until three seconds after word of the new
                    // rate, and until they come one after another again. Should no word
                    // come, it did not change after all.
                    *in_step = if refreshes > 1.7 { 0 } else { *in_step + 1 };
                    let waited = since.elapsed();
                    let settled = !changing && waited >= Duration::from_secs(3) && *in_step >= 30;
                    if settled || waited > Duration::from_secs(8) {
                        away.store(false, Ordering::Relaxed);
                        unsettled = None;
                    }
                } else if !standing.stands() && !waiting_for_picture {
                    let missed = if refreshes > 1.7 {
                        (refreshes - 0.7) as u64
                    } else {
                        0
                    };
                    late += missed;
                    // A GPU that misses a refresh for every picture is asked for less: a
                    // film that plays evenly at "balanced" is better watched than one that
                    // stutters at "high". For this film only, and only downwards.
                    //
                    // Not while the upscaling network is switched off to see whether that
                    // helps: what is missed then is the trial's to judge, and a quality
                    // lowered in the middle of it would be taken for the network's doing.
                    if strain.on_trial() {
                        keeping_up.reset();
                    } else if keeping_up.refresh(missed as u32, 1.0 / vsync) {
                        // Less is asked one thing at a time, and in this order:
                        // - The network, where it is at work and has not been tried
                        //   without: it costs more than all that "high" adds to "balanced",
                        //   and with pictures drawn between two it runs for every one of
                        //   them. It is also the one step that is taken back when it does
                        //   not help (`strain`).
                        // - Pictures drawn between two of the film's (smooth motion): each
                        //   costs a picture's drawing, at every refresh. Drawn less often
                        //   first, and none at all once that is not worth it.
                        // - The quality of the film's own pictures, only once none are
                        //   drawn between them.
                        let drawing_between = shared.interpolation.load(Ordering::Relaxed)
                            == Interpolation::Motion as u8
                            && shared.not_drawn.load(Ordering::Relaxed) == 0
                            && betweens.0 > 0;
                        let lower = if strain.hasten(s.upscaled && upscaler != Some(Upscaler::Rtx)) {
                            hastened = true;
                            verdict = Verdict::Off;
                            None
                        } else if drawing_between {
                            let took = f64::from(gpu_peak.1.max(gpu_peak.2));
                            // A film played twice as fast shows twice its pictures a second.
                            match crate::ease::ease_motion(
                                motion_every,
                                took,
                                1.0 / vsync,
                                stats.fps * speed,
                            ) {
                                Some(every) => {
                                    println!(
                                        "Smooth:  the GPU was missing more than one refresh in twenty: a picture between two is drawn at every {every}. refresh from here"
                                    );
                                    motion_every = every;
                                    motion_eased_for = Some((vsync, speed));
                                    gpu.set_motion_every(every);
                                }
                                None => {
                                    println!(
                                        "Smooth:  the GPU has no time to draw pictures between two: this film is shown as it is from here"
                                    );
                                    shared.not_drawn.store(NOT_DRAWN_BEHIND, Ordering::Relaxed);
                                    gpu.set_motion(false, &crate::motion::curve(smoothness));
                                }
                            }
                            None
                        } else {
                            match drawn_at {
                                Quality::High => Some(Quality::Balanced),
                                Quality::Balanced => Some(Quality::Fast),
                                Quality::Fast => None,
                            }
                        };
                        if let Some(lower) = lower {
                            match gpu.set_options(lower, &options.renderer_options) {
                                Ok(()) => {
                                    println!(
                                        "Quality: the GPU was missing more than one refresh in twenty: this film is drawn at \"{}\" from here",
                                        quality_name(lower)
                                    );
                                    drawn_at = lower;
                                    eased = Some(lower);
                                }
                                Err(e) => eprintln!("[warn] {e}"),
                            }
                        }
                    }
                }
                // A second with a pause or a wait for data in it says nothing of the GPU,
                // nor does one in which the display was changing its rate (no refresh
                // missed is counted then), nor what is left of the one the network's trial
                // began in.
                held |= standing.stands()
                    || waiting_for_picture
                    || ran_dry
                    || unsettled.is_some()
                    || hastened;
                if s.new_picture {
                    gpu_peak.2 = gpu_peak.2.max(s.gpu_ms);
                    pictures.1 += 1;
                }
                if s.between {
                    betweens.1 += 1;
                }
                if gpu_peak.0.elapsed() >= Duration::from_secs(1) {
                    gpu_peak = (Instant::now(), gpu_peak.2, 0.0);
                    pictures = (pictures.1, 0);
                    betweens = (betweens.1, 0);
                    // Asked for, and the renderer cannot (it copies its pictures, or the
                    // graphics card would not run the drawing): the finding stops too.
                    if shared.interpolation.load(Ordering::Relaxed) == Interpolation::Motion as u8
                        && shared.not_drawn.load(Ordering::Relaxed) == 0
                        && !gpu.motion_draws()
                    {
                        shared.not_drawn.store(NOT_DRAWN_CANNOT, Ordering::Relaxed);
                    }
                    // A GPU that does not keep up with the upscaling network goes on without
                    // it: the film scaled the usual way, and smooth. Unless that is no
                    // smoother, and the network gets its place back. Only whole seconds of
                    // playing say anything. NVIDIA's own network is not suspected: it takes
                    // half a millisecond, and what is missed with it (as the window is made
                    // larger, say) is something else's doing.
                    if !std::mem::take(&mut held) {
                        let ours = s.upscaled && upscaler != Some(Upscaler::Rtx);
                        verdict = strain.second(late - late_before, ours);
                    }
                    late_before = late;
                    // Not left for the end of the file: Direct3D takes twenty seconds over
                    // the upscaler's shaders, and a player closed in a hurry would take them
                    // again the next time.
                    keep_compiled(&gpu, options.shader_cache.as_deref(), &mut compiled_kept);
                }
                let change = match verdict {
                    Verdict::Stay => None,
                    Verdict::Off => {
                        eprintln!(
                            "[warn] the graphics card does not seem to keep up with the upscaling network: trying this video without it"
                        );
                        Some(None)
                    }
                    Verdict::BackOn => {
                        eprintln!(
                            "[info] refreshes are missed without the upscaling network as well: it is back"
                        );
                        Some(upscaler)
                    }
                };
                if let Some(to) = change {
                    if let Err(e) = gpu.set_upscaler(to) {
                        eprintln!("[warn] {e}");
                    }
                    // The renderer was asked for something else: the quality is judged
                    // from here.
                    keeping_up.reset();
                }
                // The renderer recognizes a still from two requests for the
                // same time. Settle any blend after a paused seek or step.
                let settled = moment == drawn_for;
                drawn_for = moment;
                over_at = None;
                if waiting_for_picture {
                    waiting_for_picture = false;
                    if !standing.stands() {
                        timeline.run();
                    }
                }
                // Its highlights were to be raised and the surface was not yet an HDR one:
                // a paused picture is drawn again until it is, for a second at most, so a
                // system that goes on refusing does not keep the GPU at it.
                let raise_awaited = output.expand.is_some() && sdr_film && !stats.expanded;
                plain_draws = if raise_awaited { plain_draws + 1 } else { 0 };
                if standing.stands() {
                    resting = cfg!(target_os = "macos")
                        && settled
                        && standing.paused()
                        && !standing.held()
                        && !ran_dry
                        && !stream
                        && new_info.is_none()
                        && unsettled.is_none()
                        && (!raise_awaited || plain_draws > PLAIN_DRAWS_MOST)
                        && (lift - lift_wanted).abs() <= 0.5
                        && (level_wanted - level_now).abs() < 0.001;
                    if resting {
                        pictures = (0, 0);
                    } else {
                        thread::sleep(Duration::from_millis(30));
                    }
                }
            }
            Ok((RenderStatus::Waiting, s)) => {
                // No refresh went by: the next time asked for is not a step from this one.
                #[cfg(not(target_os = "android"))]
                pacer.reset();
                if let Some(first) = s.first_ahead
                    && let Some(to) = late_first_picture(
                        waiting_for_picture,
                        timeline.position(),
                        moment,
                        s.first_ahead,
                    )
                {
                    eprintln!(
                        "[info] the first picture after {:.3} s is at {first:.3} s: playing from there",
                        timeline.floor
                    );
                    timeline.jump(to);
                }
                thread::sleep(Duration::from_millis(2));
            }
            Ok((RenderStatus::Ended, s)) => {
                #[cfg(not(target_os = "android"))]
                pacer.reset();
                if s.output_transfer.is_some() {
                    stats = s;
                }
                // The time asked for runs ahead of the sound: the sound has that much left.
                let over = *over_at.get_or_insert(Instant::now() + Duration::from_secs_f64(ahead));
                if !ended && Instant::now() >= over {
                    ended = true;
                    timeline.hold();
                }
                thread::sleep(Duration::from_millis(if ended { 30 } else { 2 }));
            }
            Err(e) => {
                #[cfg(not(target_os = "android"))]
                pacer.reset();
                failures += 1;
                if failures > 30 {
                    result = Err(e);
                    break 'playing;
                }
                thread::sleep(Duration::from_millis(10));
            }
        }

        if let Some(i) = new_info {
            info = i;
            output = plan_with(&display, &info.source(), mode, auto_hdr);
        }
        if let Some(e) = decode_error {
            result = Err(bsv_engine::Error(e));
            break 'playing;
        }

        let mut s = status.lock().unwrap();
        s.position = timeline.position();
        s.paused = standing.paused();
        s.held = standing.held();
        s.ended = ended;
        s.stats = stats;
        s.mode = mode;
        s.volume = volume;
        s.muted = muted;
        s.speed = speed;
        s.subtitle_delay = subtitle_delay;
        s.picture = picture;
        s.night = night;
        s.underruns = timeline
            .sound
            .as_ref()
            .map_or(0, |(clock, _)| clock.underruns());
        s.in_between = match shared.in_between.load(Ordering::Relaxed) {
            1 => InBetween::On,
            2 => InBetween::Unsuited,
            3 => InBetween::TooSlow,
            4 => InBetween::Unavailable,
            _ => InBetween::Off,
        };
        s.in_between_ms = f32::from_bits(shared.in_between_ms.load(Ordering::Relaxed));
        s.movement_followed =
            shared.interpolation.load(Ordering::Relaxed) == Interpolation::Motion as u8;
        s.movement_every = motion_every;
        s.pictures = pictures.0;
        s.picture_gpu_ms = gpu_peak.1;
        s.late = late;
        s.upscaling_slow = strain.given_up();
        s.eased = eased;
        s.waiting = ran_dry || (waiting_for_picture && read_waiting);
        if s.info.as_ref() != Some(&info) {
            s.info = Some(info.clone());
        }
        if s.output.as_ref() != Some(&output) {
            s.output = Some(output.clone());
        }
        if s.sound != sound {
            s.sound = sound.clone();
        }
        if s.tracks.len() != tracks.len() {
            s.tracks = tracks.clone();
            s.sound_places = sound_files
                .iter()
                .enumerate()
                .map(|(n, file)| (SOUND_BASE + n as i32, file.place.clone()))
                .collect();
        }
        s.audio_track = audio_track;
        s.subtitle_track = subtitle_track;
        s.second_subtitle_track = second_track;
    }

    keep_compiled(&gpu, options.shader_cache.as_deref(), &mut compiled_kept);

    shared.quit.store(true, Ordering::Relaxed);
    drop(frames);
    video_thread.thread().unpark();
    drop(reader_commands);
    let _ = reader_thread.join();
    let _ = video_thread.join();
    result
}

#[cfg(test)]
mod tests {

    /// A seek to 10.303 s whose first picture is the one of 10.417 s: time moves up to it,
    /// or the picture waits for its time and time waits for the picture. Nothing moves for
    /// a picture that is due, nor once playback is under way.
    #[test]
    fn time_moves_up_to_a_first_picture_that_lies_later() {
        let late = super::late_first_picture;
        assert_eq!(late(true, 10.303, 10.303, Some(10.417)), Some(10.417));
        assert_eq!(late(true, 10.303, 10.303, None), None);
        assert_eq!(late(true, 10.417, 10.417, Some(10.417)), None);
        assert_eq!(late(false, 10.303, 10.303, Some(10.417)), None);
        // Pictures asked for 50 ms ahead of time, as on a display with three in line at
        // 60 Hz: time goes to 50 ms before the first picture, which is then the one asked
        // for. From the picture's own time the one after it would be, at 24 a second.
        let to = late(true, 10.303, 10.353, Some(10.417)).unwrap();
        assert!((to - 10.367).abs() < 1e-9, "{to}");
        // A picture within those 50 ms is due, and shown as it is.
        assert_eq!(late(true, 10.303, 10.353, Some(10.340)), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn repeated_pictures_require_a_whole_cadence() {
        assert!(super::whole_repeats(120.0, 24000.0 / 1001.0));
        assert!(super::whole_repeats(120.0, 30.0));
        for (hz, fps) in [(60., 24.), (120., 25.), (120., 60.), (120., 0.), (0., 24.)] {
            assert!(!super::whole_repeats(hz, fps));
        }
    }

    #[test]
    fn only_large_hardware_decoded_films_get_the_short_queue() {
        let cinema = if cfg!(target_os = "macos") { 4 } else { 8 };
        assert_eq!(super::frames_ahead(3840, 2160, 23.976, true), cinema);
        assert_eq!(super::frames_ahead(3840, 2160, 60.0, true), 8);
        assert_eq!(super::frames_ahead(3840, 2160, 24.0, false), 8);
        assert_eq!(super::frames_ahead(1920, 1080, 24.0, true), 8);
        assert_eq!(super::frames_ahead(3840, 2160, 0.0, true), 8);
    }

    /// A Dolby Digital Plus frame of `blocks` blocks (1, 2, 3 or 6), `size` bytes long, of
    /// the programme itself (`kind` 0) or of channels added to it (`kind` 1).
    fn eac3_frame(kind: u8, blocks: u8, size: usize) -> Vec<u8> {
        let words = size / 2 - 1;
        let code = match blocks {
            6 => 3,
            n => n - 1,
        };
        let mut frame = vec![0u8; size];
        frame[0] = 0x0B;
        frame[1] = 0x77;
        frame[2] = kind << 6 | (words >> 8) as u8 & 7;
        frame[3] = words as u8;
        frame[4] = code << 4; // 48 kHz
        frame
    }

    #[test]
    fn the_length_of_a_dolby_packet_is_read_from_the_stream() {
        // The usual packet: one frame of six blocks.
        assert_eq!(dolby_frames("eac3", &eac3_frame(0, 6, 768)), Some(1536));
        // With Atmos: the programme's frame, then one that adds channels and no time.
        let mut packet = eac3_frame(0, 6, 768);
        packet.extend(eac3_frame(1, 6, 512));
        assert_eq!(dolby_frames("eac3", &packet), Some(1536));
        // Short frames, six to a packet.
        let short: Vec<u8> = (0..6).flat_map(|_| eac3_frame(0, 1, 128)).collect();
        assert_eq!(dolby_frames("eac3", &short), Some(1536));
        assert_eq!(dolby_frames("eac3", &eac3_frame(0, 2, 128)), Some(512));
        // Dolby Digital is always six blocks.
        assert_eq!(
            dolby_frames("ac3", &[0x0B, 0x77, 0, 0, 0, 0, 0, 0]),
            Some(1536)
        );
    }

    #[test]
    fn a_packet_that_is_not_dolby_is_not_handed_on() {
        assert_eq!(dolby_frames("eac3", &[]), None);
        assert_eq!(dolby_frames("eac3", &[0xFF; 64]), None);
        assert_eq!(dolby_frames("ac3", &[0xFF; 64]), None);
        assert_eq!(dolby_frames("aac", &eac3_frame(0, 6, 768)), None);
        // A frame that claims to be longer than the packet.
        let mut cut = eac3_frame(0, 6, 768);
        cut.truncate(100);
        assert_eq!(dolby_frames("eac3", &cut), None);
        // Nothing but frames of added channels: no time in it.
        assert_eq!(dolby_frames("eac3", &eac3_frame(1, 6, 512)), None);
    }
    use super::*;

    fn options(language: &str) -> Options {
        Options {
            opened: Opened::File(String::new()),
            hardware: false,
            mode: HdrMode::default(),
            auto_hdr: AutoHdr::default(),
            dolby_vision: true,
            quality: Quality::High,
            upscaler: None,
            shader_cache: None,
            interpolation: None,
            smoothness: 1.0,
            renderer_options: String::new(),
            start: 0.0,
            sound: true,
            audio_delay: 0.0,
            speed: 1.0,
            subtitle_delay: 0.0,
            picture: Picture::default(),
            night: false,
            clear_speech: false,
            pass_on: false,
            sound_device: None,
            volume: 1.0,
            muted: false,
            subtitle_lift: 0.0,
            subtitle_scale: 1.0,
            subtitle_nits: 203.0,
            subtitle_style: SubtitleStyle::default(),
            adjustment: Adjustment::default(),
            audio_language: language.into(),
            subtitle_language: String::new(),
            audio_track: None,
            subtitles: None,
            second_subtitle_language: String::new(),
            sound_place: None,
            own_sound: false,
        }
    }

    fn track(index: i32, language: &str) -> Track {
        Track {
            index,
            kind: TrackKind::Audio,
            codec: String::new(),
            profile: String::new(),
            language: language.into(),
            title: String::new(),
            layout: String::new(),
            channels: 2,
            sample_rate: 48000,
            is_default: false,
            forced: false,
            hearing_impaired: false,
            bitmap: false,
        }
    }

    fn beside(files: &[(&str, &str)]) -> Vec<(Track, OutsideSound)> {
        files
            .iter()
            .enumerate()
            .map(|(n, (place, language))| {
                let file = OutsideSound {
                    path: String::new(),
                    stream: 0,
                    place: place.to_string(),
                };
                (track(SOUND_BASE + n as i32, language), file)
            })
            .collect()
    }

    #[test]
    fn a_sound_file_is_put_on_for_the_language_or_for_want_of_any_sound() {
        let found = beside(&[("ENG Sound|.mka", "eng"), ("RUS Sound/A|.mka", "rus")]);
        let japanese = [track(1, "jpn")];
        // No language asked for: the video's own sound stays.
        assert_eq!(sound_file_wanted(&options(""), &japanese, &found), None);
        // Russian asked for, and the video has none of its own.
        assert_eq!(
            sound_file_wanted(&options("rus"), &japanese, &found),
            Some(1)
        );
        // The video has it: its own track is the one to play.
        let both = [track(1, "jpn"), track(2, "ru")];
        assert_eq!(sound_file_wanted(&options("rus"), &both, &found), None);
        // A language no file is in.
        assert_eq!(sound_file_wanted(&options("deu"), &japanese, &found), None);
        // A video without sound takes the file in the language, or else the first.
        assert_eq!(sound_file_wanted(&options("rus"), &[], &found), Some(1));
        assert_eq!(sound_file_wanted(&options(""), &[], &found), Some(0));
        assert_eq!(sound_file_wanted(&options(""), &[], &[]), None);
    }

    #[test]
    fn what_was_chosen_by_hand_comes_before_the_language() {
        let found = beside(&[("RUS Sound/A|.mka", "rus"), ("RUS Sound/B|.mka", "rus")]);
        let japanese = [track(1, "jpn")];
        // The dubbing chosen for the episode before.
        let chosen = Options {
            sound_place: Some("RUS Sound/B|.mka".into()),
            ..options("rus")
        };
        assert_eq!(sound_file_wanted(&chosen, &japanese, &found), Some(1));
        // This episode does not have it: back to the rule.
        let missing = Options {
            sound_place: Some("RUS Sound/C|.mka".into()),
            ..options("rus")
        };
        assert_eq!(sound_file_wanted(&missing, &japanese, &found), Some(0));
        // The video's own sound was chosen by hand, here or in the episode before.
        let own = Options {
            own_sound: true,
            ..options("rus")
        };
        assert_eq!(sound_file_wanted(&own, &japanese, &found), None);
        let this_track = Options {
            audio_track: Some(1),
            ..options("rus")
        };
        assert_eq!(sound_file_wanted(&this_track, &japanese, &found), None);
    }
}

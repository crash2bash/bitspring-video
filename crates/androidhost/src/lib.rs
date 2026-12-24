//! The player as a library for the Android TV application (`android/`, Kotlin).
//!
//! The application owns the screen and draws the controls; this library plays into two
//! windows of the application's: the one the device's own decoder draws the picture in, and a
//! see-through one above it for subtitles. The two talk the way the Mac's interface and the
//! Windows application do with the player: its state goes out as JSON, commands come in as
//! short lines of text ("toggle-pause", "seek-to 12.5", "open /storage/films/film.mkv").
//!
//! Every function here is called from the application's main thread.
#![cfg(target_os = "android")]

use std::ffi::{CString, c_char, c_void};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bitspring_video::chapters;
use bitspring_video::history::{Memory, ResumeNote};
use bitspring_video::playback::{self, Command, Opened, Options, Picture, Player};
use bitspring_video::prefs::{self, Preferences};
use bitspring_video::queue::{Arrived, Queue};
use bitspring_video::report;
use bitspring_video::sidecars;
use bitspring_video::skips::{self, Skips};
use bitspring_video::steps;
use bitspring_video::stream;
use bitspring_video::ui::{self, PictureChange, Playing, Request, State, View};
use bsv_display::policy::{self, HdrMode, SourceTransfer};
use bsv_display::{Display, HdrStatus, Luminance, LuminanceSource, OsReport};
use bsv_engine::LogLevel;
use jni_sys::{JNIEnv, jboolean, jclass, jfloat, jint, jlong, jobject, jstring};

/// Height the transport bar and its margins take at the bottom of the screen, in the
/// interface's units: subtitles stay above it while it shows.
const TRANSPORT_AND_MARGINS: f32 = 176.0;

#[link(name = "android")]
unsafe extern "C" {
    fn ANativeWindow_fromSurface(env: *mut JNIEnv, surface: jobject) -> *mut c_void;
    fn ANativeWindow_release(window: *mut c_void);
}

#[link(name = "log")]
unsafe extern "C" {
    fn __android_log_write(priority: i32, tag: *const c_char, text: *const c_char) -> i32;
}

/// A line for the system's log, where `adb logcat -s BitSpringVideo` shows it.
fn say(text: &str) {
    if let Ok(line) = CString::new(text) {
        // SAFETY: both strings are NUL-terminated and live for the call.
        unsafe { __android_log_write(4, c"BitSpringVideo".as_ptr(), line.as_ptr()) };
    }
    bsv_engine::log_line(text);
}

/// Everything the player prints for a terminal (its warnings, FFmpeg's) goes to the system's
/// log instead: a program started by the launcher has no terminal.
fn terminal_to_log() {
    let mut ends = [0i32; 2];
    // SAFETY: plain system calls on descriptors of our own.
    unsafe {
        if pipe(ends.as_mut_ptr()) != 0 {
            return;
        }
        dup2(ends[1], 2);
        close(ends[1]);
    }
    let read_end = ends[0];
    let _ = std::thread::Builder::new()
        .name("bsv-log".into())
        .spawn(move || {
            use std::io::{BufRead, BufReader};
            use std::os::fd::FromRawFd;
            // SAFETY: the descriptor is the pipe's reading end, owned by this thread alone.
            let file = unsafe { std::fs::File::from_raw_fd(read_end) };
            for line in BufReader::new(file).lines().map_while(Result::ok) {
                if let Ok(line) = CString::new(line) {
                    // SAFETY: both strings are NUL-terminated and live for the call.
                    unsafe { __android_log_write(4, c"BitSpringVideo".as_ptr(), line.as_ptr()) };
                }
            }
        });
}

unsafe extern "C" {
    fn pipe(ends: *mut i32) -> i32;
    fn dup2(from: i32, to: i32) -> i32;
    fn close(descriptor: i32) -> i32;
}

/// The application's two windows (`ANativeWindow*`), each held by a reference of ours.
struct Windows {
    video: *mut c_void,
    overlay: *mut c_void,
}

impl Windows {
    fn pointers(&self) -> (*mut c_void, *mut c_void) {
        (self.video, self.overlay)
    }
}

impl Drop for Windows {
    fn drop(&mut self) {
        // SAFETY: both were taken with a reference in `set_windows`.
        unsafe {
            ANativeWindow_release(self.video);
            if !self.overlay.is_null() {
                ANativeWindow_release(self.overlay);
            }
        }
    }
}

/// How many files played lately the empty window lists.
const RECENT_SHOWN: usize = 8;

struct Session {
    player: Player,
    file_name: String,
    /// The whole path of the file.
    path: String,
    logged_media: String,
    logged_signal: String,
    logged_sound: String,
    /// It is read from the person's computer over the network, not from a file here.
    shared: bool,
    /// Shown for a while when the file was picked up where it was left.
    resume_note: Option<ResumeNote>,
    /// Its opening and credits, and what is done about them.
    skips: Skips,
    /// How loud it is, to even it out with other files.
    leveller: bitspring_video::levels::Leveller,
}

pub struct Host {
    session: Option<Session>,
    /// Where each file was stopped, and the tracks chosen for it.
    memory: Memory,
    /// What plays after what: the folder of the file that was opened, or a playlist.
    queue: Queue,
    /// Subtitle files opened together with a video: shown once the video starts.
    subtitles_to_add: Vec<String>,
    /// Sound files opened along with a video, to be played with it.
    sounds_to_add: Vec<String>,
    /// The display as the application reports it from the system, and whether it can be
    /// sent Dolby Vision.
    display: Display,
    dolby_vision_shown: bool,
    /// The film that is open had its decoder opened for SDR to be raised: see `reroute`.
    raising: bool,
    /// A film being opened again where it was: its place, seconds, and whether it was paused.
    pick_up: Option<(f64, bool)>,
    /// The display takes HDR10, which is what raised SDR is sent as (Dolby Vision alone
    /// would not do).
    takes_hdr10: bool,
    /// Subtitle and sound files given to the film that is open, to be given again when it
    /// is opened again where it was.
    attached_subtitles: Vec<String>,
    attached_sounds: Vec<String>,
    error: Option<String>,
    saved: Preferences,
    prefs: Preferences,
    preferences_path: PathBuf,
    volume: f32,
    muted: bool,
    /// How fast files play: kept from one to the next until the player is closed.
    speed: f64,
    /// The language of the subtitles shown at the top as well: the next file gets them too.
    second_language: String,
    /// How the picture is placed: kept the same way.
    picture: Picture,
    /// The sleep timer, and the share of the volume it last asked for.
    sleep: bitspring_video::sleep::Sleep,
    sent_fade: f32,
    /// Files played lately, read from the history when nothing is open; forgotten when a
    /// file opens, as that changes them.
    recent: Option<Vec<bitspring_video::history::Recent>>,
    /// The sound outputs there are and the system's own, looked at again when the settings
    /// are opened.
    devices: Option<(Vec<bitspring_video::SoundDevice>, Option<String>)>,
    /// False to play silently, for trying things out.
    sound: bool,
    mode: HdrMode,
    /// The subtitle window's size in pixels, and how many pixels one of the interface's
    /// units is.
    size: (u32, u32),
    scale: f32,
    controls_visible: bool,
    /// The windows the picture and the subtitles go into, while the application has them.
    windows: Option<Windows>,
    /// A file asked for while there was no window to show it in, or the one that was playing
    /// when the window went away: played once there is a window.
    waiting: Option<String>,
    /// Where the film that waits was when its windows went, seconds, and whether it was
    /// paused: it comes back as it went.
    waiting_at: Option<(f64, bool)>,
    /// Since when the film that waits has had no windows.
    waiting_since: Option<Instant>,
    state: String,
}

/// What is assumed of the display until the application has said what the system reports.
/// Whether a film whose screen went away stands paused when the screen is back.
/// `was_paused`: it stood when the screen went. `away`: how long the screen was gone, which
/// is a moment when the display changes its mode or the person looks at the system's own
/// screen, and hours when the television was switched off over a film that was playing.
fn comes_back_paused(was_paused: bool, away: Duration) -> bool {
    // TODO: the rule is yours to set. As it stands, a film comes back as it went, however
    // long the screen was away: one left playing plays on by itself when the screen returns.
    let _ = away;
    was_paused
}

fn unknown_display() -> Display {
    Display {
        id: 0,
        name: "Television".into(),
        builtin: false,
        connection: None,
        width: 0,
        height: 0,
        refresh_hz: 60.0,
        wide_gamut: false,
        hdr: HdrStatus::Unsupported,
        luminance: Luminance {
            peak_nits: 203.0,
            min_nits: None,
            max_frame_avg_nits: None,
            source: LuminanceSource::Assumed,
        },
        edid: None,
        os: OsReport::Unknown,
    }
}

impl Host {
    fn new(preferences_path: PathBuf, sound: bool) -> Host {
        let saved = Preferences::load(&preferences_path);
        let display = unknown_display();
        Host {
            session: None,
            memory: Memory::beside(&preferences_path),
            queue: Queue::default(),
            subtitles_to_add: Vec::new(),
            sounds_to_add: Vec::new(),
            display,
            dolby_vision_shown: false,
            raising: false,
            pick_up: None,
            takes_hdr10: false,
            attached_subtitles: Vec::new(),
            attached_sounds: Vec::new(),
            error: None,
            volume: saved.volume,
            muted: false,
            speed: 1.0,
            second_language: String::new(),
            picture: Picture::default(),
            sleep: Default::default(),
            sent_fade: 1.0,
            recent: None,
            devices: None,
            sound,
            mode: saved.mode(),
            prefs: saved.clone(),
            saved,
            preferences_path,
            size: (1920, 1080),
            scale: 1.0,
            // The application says when its controls come up.
            controls_visible: false,
            windows: None,
            waiting: None,
            waiting_at: None,
            waiting_since: None,
            state: String::new(),
        }
    }

    /// The display as the player should treat it: with the user's own peak, when one is set.
    fn shown_display(&self) -> Display {
        let mut display = self.display.clone();
        if let Some(peak) = self.prefs.display_peak {
            display.luminance.peak_nits = peak;
            display.luminance.source = LuminanceSource::User;
        }
        display
    }

    fn subtitle_lift(&self) -> f32 {
        if self.controls_visible {
            TRANSPORT_AND_MARGINS * self.scale
        } else {
            0.0
        }
    }

    fn send(&mut self, command: Command) {
        match command {
            // A track chosen by hand is remembered for this file.
            Command::SelectAudio(track) => {
                // A sound file next to the video is remembered by where it is, so that the
                // next episode's file from the same place can be put on with it.
                let place = self.session.as_ref().and_then(|session| {
                    let places = session.player.status().sound_places;
                    places.into_iter().find(|(index, _)| *index == track)
                });
                self.memory
                    .chose_audio(track, place.as_ref().map(|(_, place)| place.as_str()));
            }
            Command::SelectSubtitle(track) => self.memory.chose_subtitles(track),
            Command::SelectSecondSubtitle(track) => {
                let tracks = self
                    .session
                    .as_ref()
                    .map(|s| s.player.status().tracks)
                    .unwrap_or_default();
                self.second_language = track
                    .and_then(|i| tracks.iter().find(|t| t.index == i))
                    .map(|t| t.language.clone())
                    .unwrap_or_default();
            }
            // Kept for the files after this one, until the player is closed.
            Command::SetSpeed(speed) => {
                self.speed = speed.clamp(playback::MIN_SPEED, playback::MAX_SPEED);
            }
            // Subtitles moved to meet the speech stay moved for this file.
            Command::SetSubtitleDelay(seconds) => self.memory.moved_subtitles(seconds),
            // Going anywhere else answers the note about where the file was picked up.
            Command::SeekTo(_) | Command::SeekBy(_) => {
                if let Some(session) = &mut self.session {
                    session.resume_note = None;
                }
            }
            _ => {}
        }
        if let Some(session) = &self.session {
            session.player.send(command);
        }
    }

    fn save(&self) {
        if let Err(e) = self.saved.save(&self.preferences_path) {
            say(&format!("[warn] cannot save settings: {e}"));
        }
    }

    fn close(&mut self) {
        // Dropping the player stops its threads and lets go of the device's decoder.
        self.session = None;
        self.memory.closed();
    }

    /// Something was opened: a video is played and its folder becomes the list around it; a
    /// folder, a playlist or several files become the list, played once it has been read.
    /// Subtitle and sound files go with the video: the one opened with them, or the one playing.
    fn open(&mut self, paths: Vec<String>) {
        let (subtitles, others): (Vec<String>, Vec<String>) = paths
            .into_iter()
            .partition(|path| sidecars::is_subtitle_file(path));
        let (sounds, others): (Vec<String>, Vec<String>) = others
            .into_iter()
            .partition(|path| sidecars::is_sound_file(path));
        if others.is_empty() {
            if self.session.is_some() {
                for file in subtitles {
                    self.attached_subtitles.push(file.clone());
                    self.send(Command::AddSubtitles(file));
                }
                for file in sounds {
                    self.attached_sounds.push(file.clone());
                    self.send(Command::AddSound(file));
                }
            } else if !subtitles.is_empty() {
                self.error = Some("Subtitles go with a video: open the video first.".into());
            } else if !sounds.is_empty() {
                self.error = Some("A sound file goes with a video: open the video first.".into());
            }
            return;
        }
        self.subtitles_to_add = subtitles;
        self.sounds_to_add = sounds;
        // A film on the person's computer is played by itself: there is no folder here to
        // gather its neighbours from (the application asks the computer for them).
        if let Some(film) = others
            .first()
            .filter(|text| stream::recognise_shared(text).is_some())
        {
            self.queue = Queue::default();
            let film = film.clone();
            self.play(&film);
            return;
        }
        let others = others.into_iter().map(PathBuf::from).collect();
        if let Some(file) = self.queue.open(others) {
            self.play(&file.to_string_lossy());
        }
    }

    /// Play the file at this place in the list.
    fn go(&mut self, index: Option<usize>) {
        if let Some(file) = index.and_then(|index| self.queue.go(index)) {
            self.play(&file.to_string_lossy());
        }
    }

    /// To the next chapter or the previous one. `files`: past the last chapter (or the first),
    /// on to the next file (or the previous), as a track key does.
    fn chapter(&mut self, step: i32, files: bool) {
        let Some(status) = self.session.as_ref().map(|s| s.player.status()) else {
            return;
        };
        match chapters::skip(&status.chapters, status.position, step) {
            chapters::Skip::Seek(at) => self.send(Command::SeekTo(at)),
            chapters::Skip::File if files => {
                let index = if step > 0 {
                    self.queue.next()
                } else {
                    self.queue.previous()
                };
                self.go(index);
            }
            chapters::Skip::File => {}
        }
    }

    /// Do what skipping the opening or the credits came to.
    fn skip(&mut self, action: Option<skips::Action>) {
        match action {
            Some(skips::Action::Seek(at)) => self.send(Command::SeekTo(at)),
            Some(skips::Action::Next) => self.go(self.queue.next()),
            None => {}
        }
    }

    fn play(&mut self, path: &str) {
        let pick_up = self.pick_up.take();
        // Without a window there is nowhere for the decoder to draw: the file waits for one.
        let Some((video, overlay)) = self.windows.as_ref().map(Windows::pointers) else {
            self.close();
            self.waiting = Some(path.to_string());
            self.waiting_at = None;
            return;
        };
        self.waiting = None;
        self.sleep.opened();
        self.close();
        // Said before the film's decoder is opened: SDR that is to be raised is decoded into
        // a texture of ours, everything else straight to the screen.
        self.raising = self.wants_raise();
        bsv_engine::set_raise(self.raising);
        if pick_up.is_none() {
            self.attached_subtitles.clear();
            self.attached_sounds.clear();
        }
        self.recent = None;
        self.error = None;
        // A film on the person's computer, served to this television (see `share` in the
        // player), or a file here.
        let shared = stream::recognise_shared(path);
        let (file_name, recalled) = match &shared {
            Some(film) => {
                // The address is left unsaid: the key in it is what lets this television in.
                say(&format!(
                    "Shared:  {}, from the computer at {}",
                    film.name,
                    film.address.host()
                ));
                let recalled = self
                    .memory
                    .opened_shared(&film.remembered_as, &film.name, path);
                (film.name.clone(), recalled)
            }
            None => {
                let file_name = Path::new(path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.to_string());
                say(&format!("File:    {path}"));
                let recalled = self.memory.opened(path);
                // A folder opened whole, or a playlist, is picked up on this file the next time.
                if let Some(list) = self.queue.remembered_as() {
                    self.memory.list_at(list, Path::new(path));
                }
                (file_name, recalled)
            }
        };
        // Opened again where it was, it is not a film come back to: nothing is said of it.
        let resumed = recalled.start.filter(|_| pick_up.is_none());
        if let Some(from) = resumed {
            say(&format!("Resume:  from {}", report::clock(from)));
        }
        let options = Options {
            opened: match &shared {
                Some(film) => Opened::Shared(film.address.clone()),
                None => Opened::File(path.to_string()),
            },
            // The device's decoder is the only way to the screen here.
            hardware: true,
            mode: self.mode,
            auto_hdr: self.prefs.auto_hdr(),
            dolby_vision: self.prefs.dolby_vision,
            quality: self.prefs.render_quality(),
            upscaler: self.prefs.upscaler(),
            shader_cache: Some(Preferences::shader_cache(&self.preferences_path)),
            interpolation: self.prefs.interpolation(),
            smoothness: self.prefs.smoothness as f64,
            renderer_options: String::new(),
            start: pick_up.map(|(at, _)| at).or(recalled.start).unwrap_or(0.0),
            sound: self.sound,
            audio_delay: self.prefs.audio_delay_ms as f64 / 1000.0,
            speed: self.speed,
            subtitle_delay: recalled.subtitle_delay,
            picture: self.picture,
            night: self.prefs.night_mode,
            clear_speech: self.prefs.clear_speech,
            pass_on: self.prefs.sound_pass_on,
            sound_device: self.prefs.sound_output(),
            volume: self.volume,
            muted: self.muted,
            subtitle_lift: self.subtitle_lift(),
            subtitle_scale: self.prefs.subtitle_scale,
            subtitle_nits: self.prefs.subtitle_nits,
            subtitle_style: self.prefs.subtitle_style(),
            adjustment: self.prefs.adjustment(),
            audio_language: self.prefs.audio_language.clone(),
            subtitle_language: self.prefs.subtitle_language.clone(),
            audio_track: recalled.audio_track,
            subtitles: recalled.subtitles,
            second_subtitle_language: self.second_language.clone(),
            sound_place: recalled.sound_place,
            own_sound: recalled.own_sound,
        };
        // SAFETY: the windows are held by `self.windows`, which `set_windows` only lets go of
        // after the session, and so the player, has been closed.
        let player = unsafe {
            Player::start_in_windows(video, overlay, self.size, self.shown_display(), options)
        };
        if pick_up.is_some_and(|(_, paused)| paused) {
            player.send(Command::TogglePause);
        }
        for file in self.subtitles_to_add.drain(..) {
            self.attached_subtitles.push(file.clone());
            player.send(Command::AddSubtitles(file));
        }
        for file in self.sounds_to_add.drain(..) {
            self.attached_sounds.push(file.clone());
            player.send(Command::AddSound(file));
        }
        self.session = Some(Session {
            player,
            file_name,
            path: path.to_string(),
            logged_media: String::new(),
            logged_signal: String::new(),
            logged_sound: String::new(),
            resume_note: resumed.map(ResumeNote::new),
            // What is read over the network is played and no more: it is not listened to
            // beforehand for its openings or its loudness, which would mean reading it twice.
            skips: Skips::new(
                if shared.is_some() { "" } else { path },
                Preferences::print_cache(&self.preferences_path),
            ),
            leveller: bitspring_video::levels::Leveller::new(
                if shared.is_some() { "" } else { path },
                Preferences::print_cache(&self.preferences_path),
                self.prefs.level_loudness && shared.is_none(),
            ),
            shared: shared.is_some(),
        });
    }

    fn set_preference(&mut self, key: &str, value: &str) {
        self.saved.set(key, value);
        if !self.prefs.set(key, value) {
            return;
        }
        if key == "soundDevice" {
            let devices = &self
                .devices
                .get_or_insert_with(bitspring_video::sound_devices)
                .0;
            self.saved.name_device(devices);
            self.prefs.name_device(devices);
        }
        self.save();
        match key {
            "displayPeak" => self.send(Command::Display(Box::new(self.shown_display()))),
            "quality" => self.send(Command::SetQuality(self.prefs.render_quality())),
            "upscaling" => self.send(Command::SetUpscaler(self.prefs.upscaler())),
            "interpolation" => {
                self.send(Command::SetInterpolation(self.prefs.interpolation()));
            }
            "smoothness" => {
                // None of the way is the same as off, and back again.
                self.send(Command::SetInterpolation(self.prefs.interpolation()));
                self.send(Command::SetSmoothness(self.prefs.smoothness as f64));
            }
            "dolbyVision" => self.send(Command::SetDolbyVision(self.prefs.dolby_vision)),
            // How far is taken up by the film as it plays; whether at all, by `reroute`.
            "autoHdr" => self.send(Command::SetAutoHdr(self.prefs.auto_hdr())),
            "nightMode" => self.send(Command::SetNight(self.prefs.night_mode)),
            "clearSpeech" => self.send(Command::SetClearSpeech(self.prefs.clear_speech)),
            "soundPassOn" => self.send(Command::SetPassOn(self.prefs.sound_pass_on)),
            "levelLoudness" => {
                let on = self.prefs.level_loudness;
                let cache = Preferences::print_cache(&self.preferences_path);
                let db = self.session.as_mut().and_then(|session| {
                    if on && !session.shared {
                        session.leveller.start(&session.path, cache);
                    }
                    session.leveller.gain_db()
                });
                self.send(Command::SetLevel(if on { db.unwrap_or(0.0) } else { 0.0 }));
            }
            "soundDevice" => self.send(Command::SetSoundDevice(self.prefs.sound_output())),
            "subtitleScale" | "subtitleNits" => self.send(Command::SubtitleLook {
                scale: self.prefs.subtitle_scale,
                nits: self.prefs.subtitle_nits,
            }),
            "pictureBrightness" | "pictureContrast" | "pictureSaturation" | "pictureAdjustment" => {
                self.send(Command::SetAdjustment(self.prefs.adjustment()))
            }
            "subtitleColor" | "subtitleBackground" | "subtitleHeight" | "subtitleInBars" => {
                self.send(Command::SubtitleStyle(self.prefs.subtitle_style()))
            }
            "audioDelay" => self.send(Command::SetAudioDelay(
                self.prefs.audio_delay_ms as f64 / 1000.0,
            )),
            _ => {}
        }
    }

    fn command(&mut self, text: &str) {
        match ui::parse(text) {
            Some(Request::Player(Command::SetHdrMode(mode))) => {
                self.mode = mode;
                self.saved.set_mode(mode);
                self.prefs.set_mode(mode);
                self.save();
                self.send(Command::SetHdrMode(mode));
            }
            Some(Request::Player(command)) => self.send(command),
            Some(Request::Set(key, value)) => self.set_preference(&key, &value),
            Some(Request::Open(paths)) => self.open(paths),
            Some(Request::Add(paths)) => self
                .queue
                .add(paths.into_iter().map(PathBuf::from).collect()),
            Some(Request::Next) => self.go(self.queue.next()),
            Some(Request::Previous) => self.go(self.queue.previous()),
            Some(Request::Chapter(step)) => self.chapter(step, false),
            Some(Request::Thumbnail(at)) => {
                if let Some(session) = &self.session {
                    session.player.thumbnail(at);
                }
            }
            Some(Request::SoundDevices) => self.devices = None,
            Some(Request::Sleep(asked)) => self.sleep.ask(asked),
            Some(Request::SkipSegment) => {
                let next = self.queue.next().is_some();
                let action = self.session.as_mut().and_then(|session| {
                    let status = session.player.status();
                    session.skips.press(&status, next)
                });
                self.skip(action);
            }
            Some(Request::SkipBack) => {
                let back = self.session.as_mut().and_then(|s| s.skips.back());
                if let Some(at) = back {
                    self.send(Command::SeekTo(at));
                }
            }
            Some(Request::SaveFrame) => {
                if let Some(session) = &self.session {
                    let at = session.player.status().position;
                    session
                        .player
                        .save_frame(prefs::frame_file(&session.file_name, at));
                }
            }
            Some(Request::Picture(change)) => {
                match change {
                    PictureChange::Shape(shape) => self.picture.shape = shape,
                    PictureChange::Cut(cut) => self.picture.cut = cut,
                    PictureChange::Fill(fill) => self.picture.fill = fill,
                }
                self.send(Command::SetPicture(self.picture));
            }
            Some(Request::SpeedBy(step)) => {
                let speed =
                    steps::speed(self.speed, step, playback::MIN_SPEED, playback::MAX_SPEED);
                self.send(Command::SetSpeed(speed));
            }
            Some(Request::SubtitleDelayBy(step)) => {
                if let Some(now) = self
                    .session
                    .as_ref()
                    .map(|s| s.player.status().subtitle_delay)
                {
                    let delay = steps::subtitle_delay(now, step, playback::MAX_SUBTITLE_DELAY);
                    self.send(Command::SetSubtitleDelay(delay));
                }
            }
            Some(Request::Skip(step)) => self.chapter(step, true),
            Some(Request::Play(index)) => self.go(Some(index)),
            Some(Request::Remove(index)) => self.queue.remove(index),
            Some(Request::Move(from, to)) => self.queue.move_item(from, to),
            Some(Request::Save(file)) => {
                if let Err(e) = self.queue.save(Path::new(&file)) {
                    say(&format!("[warn] cannot save the playlist: {e}"));
                }
            }
            Some(Request::ControlsVisible(visible)) => {
                self.controls_visible = visible;
                self.send(Command::SubtitleLift(self.subtitle_lift()));
            }
            // The application owns the window, which is the whole screen: never asked for.
            Some(Request::Close) => {
                self.close();
                self.waiting = None;
                self.waiting_at = None;
                self.recent = None;
            }
            // Not this interface's: a television has no window, and shares nothing itself.
            Some(
                Request::ToggleFullscreen
                | Request::ExitFullscreen
                | Request::ShareAnswer(_)
                | Request::ShareForget(_),
            )
            | None => {}
        }
    }

    /// What the system says of the display now.
    fn set_display(&mut self, display: Display, dolby_vision: bool) {
        if display == self.display && dolby_vision == self.dolby_vision_shown {
            return;
        }
        self.display = display;
        self.dolby_vision_shown = dolby_vision;
        let shown = self.shown_display();
        say(&format!(
            "Display: {}{}",
            report::display(&shown).trim_end(),
            if dolby_vision {
                "\n         takes Dolby Vision"
            } else {
                ""
            }
        ));
        // Holds for the next video opened: the one playing keeps the decoder it has.
        bsv_engine::set_display_dolby_vision(dolby_vision);
        self.send(Command::Display(Box::new(shown)));
    }

    /// The application's windows have come, changed or (`None`) gone. A film playing when
    /// they go is stopped where it is, and picked up there when there are windows again.
    fn set_windows(&mut self, windows: Option<Windows>, size: (u32, u32)) {
        if let Some(session) = &self.session {
            let status = session.player.status();
            if status.ended {
                // A film that is over has nothing to come back to: opened again it would
                // begin anew by itself.
                self.waiting = None;
                self.waiting_at = None;
            } else {
                self.waiting = Some(session.path.clone());
                self.waiting_since = Some(Instant::now());
                // It comes back as it went, at its very place and paused if it was (a
                // television put to sleep over a pause, the sleep timer's own among them, is
                // not set playing by the screen's return). Before its first picture its
                // place is not known yet, and it is opened as any film is.
                self.waiting_at = status
                    .stats
                    .output_transfer
                    .is_some()
                    .then_some((status.position, status.paused));
            }
        }
        self.close();
        self.windows = windows;
        if self.windows.is_some() {
            self.size = size;
            if let Some(path) = self.waiting.take() {
                let away = self
                    .waiting_since
                    .take()
                    .map_or(Duration::ZERO, |since| since.elapsed());
                if let Some((at, was_paused)) = self.waiting_at.take() {
                    self.pick_up = Some((at, comes_back_paused(was_paused, away)));
                    // What was given to it goes with it.
                    self.subtitles_to_add = std::mem::take(&mut self.attached_subtitles);
                    self.sounds_to_add = std::mem::take(&mut self.attached_sounds);
                }
                self.play(&path);
            }
        }
    }

    /// Which way a film's pictures go, straight to the screen or through a texture of ours to
    /// have SDR's highlights raised, was settled when its decoder was opened. Where a setting
    /// or the display has since changed the answer, the film is opened again: at the very
    /// place it was, and paused if it was.
    fn reroute(&mut self) {
        let raise = self.wants_raise();
        if raise == self.raising {
            return;
        }
        let Some(session) = &self.session else {
            return;
        };
        let status = session.player.status();
        // What it is is not known until it is open; asked again then.
        let Some(info) = &status.info else {
            return;
        };
        // HDR goes to the screen either way.
        if info.dolby_vision.is_some()
            || matches!(info.transfer, SourceTransfer::Pq | SourceTransfer::Hlg)
        {
            self.raising = raise;
            return;
        }
        // A film that is over is left as it lies: should it be gone back into, this is
        // asked again.
        if status.ended {
            return;
        }
        let path = session.path.clone();
        self.pick_up = Some((status.position, status.paused));
        // What was given to it goes with it.
        self.subtitles_to_add = std::mem::take(&mut self.attached_subtitles);
        self.sounds_to_add = std::mem::take(&mut self.attached_sounds);
        self.play(&path);
    }

    /// Whether an SDR film is to have its highlights raised now: the settings and the display
    /// say so, the display takes HDR10, and this device can draw it.
    fn wants_raise(&self) -> bool {
        self.takes_hdr10
            && policy::raises_sdr(&self.shown_display(), self.mode, self.prefs.auto_hdr())
            && bsv_engine::can_raise()
    }

    /// Bring everything up to date and describe it for the interface.
    fn refresh(&mut self) {
        self.reroute();
        // A folder or a playlist that was opened has been read.
        match self.queue.poll(|list| self.memory.list_left_at(list)) {
            Arrived::Play(file) => self.play(&file.to_string_lossy()),
            Arrived::Failed(e) => {
                say(&format!("[error] {e}"));
                if self.session.is_none() {
                    self.error = Some(e);
                }
            }
            Arrived::Nothing => {}
        }
        // An episode has ended and the next one is there: go on to it.
        if self.prefs.auto_next
            && !self.sleep.holds_next()
            && self
                .session
                .as_ref()
                .is_some_and(|s| s.player.status().ended)
            && let Some(next) = self.queue.after_end()
        {
            say("Next:    the file has ended, going on to the one after it");
            self.go(Some(next));
        }
        let mut queue = self.session.is_some().then(|| self.queue.state().clone());
        // With how far each file of it has been watched.
        if let Some(queue) = &mut queue {
            let progress = self.memory.progress(self.queue.paths());
            for (item, progress) in queue.items.iter_mut().zip(progress) {
                item.progress = progress;
            }
        }
        let shown = self.shown_display();
        let mut failed = None;
        let mut json = None;
        // The episodes beside this one, to find its opening and credits by.
        let neighbours = self.queue.neighbours();
        let has_next = self.queue.next().is_some();
        let skip_mode = skips::Mode::parse(&self.prefs.skip_segments);
        let mut skip_action = None;
        if let Some(session) = &mut self.session {
            let status = session.player.status();
            if let Some(e) = &status.error {
                failed = Some(format!("{}: {e}", session.file_name));
            }
            self.volume = status.volume;
            self.muted = status.muted;
            self.mode = status.mode;
            // Once a picture is on screen the position is a real one, worth remembering.
            if status.stats.output_transfer.is_some() {
                let duration = status.info.as_ref().map_or(0.0, |i| i.duration);
                self.memory
                    .note(status.position, duration, status.ended, status.paused);
            }
            if let Some(info) = &status.info {
                let media = report::media(info);
                if media != session.logged_media {
                    say(&format!("Video:   {media}"));
                    session.logged_media = media;
                }
                if let Some(output) = &status.output
                    && status.stats.output_transfer.is_some()
                {
                    // Nothing is mapped here: the device's decoder has the picture from end
                    // to end, and what is worth saying is as what it took it. But for SDR
                    // with its highlights raised, which is drawn here and sent as HDR.
                    let raised = format!(
                        "SDR sent as HDR10, highlights raised to {:.0} cd/m² at most",
                        output.peak_nits
                    );
                    let how = if status.stats.expanded {
                        raised.as_str()
                    } else if status.stats.dolby_vision {
                        "decoded by the device as Dolby Vision"
                    } else if info.dolby_vision.is_some() {
                        "the layer under Dolby Vision, handed to the display as it is"
                    } else {
                        "handed to the display as it is"
                    };
                    let by = if info.hardware {
                        "the chip's decoder"
                    } else {
                        "decoded in software"
                    };
                    let signal = format!("{how}; {by}");
                    if signal != session.logged_signal {
                        say(&format!("Signal:  {signal}"));
                        session.logged_signal = signal;
                    }
                }
            }
            // Which way the sound goes is the thing to know on a television: decoded here, or
            // handed on for it to decode.
            if let Some(sound) = &status.sound {
                let path = report::sound_path(&sound.track, &sound.device);
                if path != session.logged_sound {
                    say(&format!("Sound:   {path}"));
                    session.logged_sound = path;
                }
            }
            // Going on to the next file by itself is for when files go on by themselves.
            skip_action = session.skips.tick(
                &status,
                &neighbours,
                has_next && self.prefs.auto_next && !self.sleep.holds_next(),
                skip_mode,
            );
            for line in session.skips.news() {
                say(&line);
            }
            if session.leveller.poll()
                && self.prefs.level_loudness
                && let Some(db) = session.leveller.gain_db()
            {
                session.player.send(Command::SetLevel(db));
            }
            // The sleep timer: the sound fading out, then a pause.
            let length = status.info.as_ref().map_or(0.0, |i| i.duration);
            let sleep = self
                .sleep
                .tick(true, status.position, length, status.ended, status.paused);
            if (sleep.fade - self.sent_fade).abs() > 0.01 {
                session.player.send(Command::SetFade(sleep.fade));
                self.sent_fade = sleep.fade;
            }
            if sleep.pause {
                // Not the key that pauses and plays: if the user has just paused, and that
                // is not known here yet, a second press would set the film playing.
                session.player.send(Command::Pause);
                let line = "Sleep:   the time is up: paused".to_string();
                say(&line);
            }
            for line in session.leveller.news() {
                say(&line);
            }
            let state = State::new(View {
                playing: Some(Playing {
                    file_name: &session.file_name,
                    path: Some(&session.path),
                    status: &status,
                    resumed_from: session
                        .resume_note
                        .as_mut()
                        .and_then(|note| note.showing(status.stats.output_transfer.is_some())),
                    skip: session.skips.state(&status, has_next, skip_mode),
                    skipped: session.skips.undone(),
                    level_gain: session
                        .leveller
                        .gain_db()
                        .filter(|_| self.prefs.level_loudness),
                    level_measuring: self.prefs.level_loudness && session.leveller.measuring(),
                    sleep: self.sleep.state(status.position, length),
                    // The display's rate is not changed for a film here.
                }),
                display: &shown,
                reported_peak: self.display.luminance.peak_nits,
                fullscreen: true,
                error: None,
                volume: status.volume,
                muted: status.muted,
                mode: status.mode,
                prefs: &self.prefs,
                queue,
                recent: &[],
                devices: self
                    .devices
                    .get_or_insert_with(bitspring_video::sound_devices),
                // A television is what is shared with, not what shares.
                sharing: None,
            });
            json = serde_json::to_string(&state).ok();
        }
        self.skip(skip_action);
        if let Some(error) = failed {
            say(&format!("[error] {error}"));
            self.close();
            self.error = Some(error);
        }
        if self.session.is_none() {
            // With no film open the sleep timer has nothing to pause: one set for the film
            // that was left, or whose time runs out meanwhile, is not kept for the next.
            // (A film that only waits for its windows is still the film it was set for.)
            if self.waiting.is_none() {
                self.sleep.tick(false, 0.0, 0.0, false, false);
            }
            let state = State::new(View {
                playing: None,
                display: &shown,
                reported_peak: self.display.luminance.peak_nits,
                fullscreen: true,
                error: self.error.as_deref(),
                volume: self.volume,
                muted: self.muted,
                mode: self.mode,
                prefs: &self.prefs,
                queue: None,
                recent: self
                    .recent
                    .get_or_insert_with(|| self.memory.recent(RECENT_SHOWN)),
                devices: self
                    .devices
                    .get_or_insert_with(bitspring_video::sound_devices),
                // A television is what is shared with, not what shares.
                sharing: None,
            });
            json = serde_json::to_string(&state).ok();
        }
        self.state = json.unwrap_or_default();
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.session = None;
        self.memory.closed();
        if (self.saved.volume - self.volume).abs() > 0.001 {
            self.saved.volume = self.volume;
            self.save();
        }
    }
}

// ---- What the application calls (`Core.kt`) -------------------------------------------------

/// A Java string as one of ours. Read as UTF-16, which is what Java keeps: its "UTF-8" is a
/// dialect that mangles the characters beyond the first 65 536 (a file named with an emoji).
///
/// # Safety
/// `env` must be the calling thread's, `string` a live `java.lang.String` or null.
unsafe fn text(env: *mut JNIEnv, string: jstring) -> Option<String> {
    if string.is_null() {
        return None;
    }
    // SAFETY: upheld by the caller; the characters are released before returning.
    unsafe {
        let functions = &**env;
        let length = (functions.GetStringLength?)(env, string);
        let characters = (functions.GetStringChars?)(env, string, std::ptr::null_mut());
        if characters.is_null() {
            return None;
        }
        let text =
            String::from_utf16_lossy(std::slice::from_raw_parts(characters, length as usize));
        (functions.ReleaseStringChars?)(env, string, characters);
        Some(text)
    }
}

/// # Safety
/// `env` must be the calling thread's.
unsafe fn java_string(env: *mut JNIEnv, text: &str) -> jstring {
    let characters: Vec<u16> = text.encode_utf16().collect();
    // SAFETY: upheld by the caller; the buffer outlives the call.
    unsafe {
        match (**env).NewString {
            Some(new) => new(env, characters.as_ptr(), characters.len() as jint),
            None => std::ptr::null_mut(),
        }
    }
}

/// # Safety
/// `host` must be an address `create` returned and `destroy` has not yet been given.
unsafe fn host<'a>(host: jlong) -> &'a mut Host {
    // SAFETY: upheld by the caller.
    unsafe { &mut *(host as *mut Host) }
}

/// Create the player. `settings`: the file preferences are kept in. `cache`: a folder for
/// what can be made again. `sound`: false to play silently.
///
/// # Safety
/// Called by the Java runtime with a live environment and arguments of the declared types.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_app_bitspring_video_Core_create(
    env: *mut JNIEnv,
    _class: jclass,
    settings: jstring,
    cache: jstring,
    sound: jboolean,
) -> jlong {
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: upheld by the caller.
    let (settings, cache) = unsafe { (text(env, settings), text(env, cache)) };
    ONCE.call_once(|| {
        terminal_to_log();
        bsv_engine::log_to_stderr_up_to(LogLevel::Info);
        // Sound goes out through the application's `SoundOut`, which holds the system's
        // AudioTrack: found here, on a thread of the application's, where its classes are
        // known by name.
        // SAFETY: `env` is live; the class reference is turned into a lasting one inside.
        unsafe {
            let functions = &**env;
            if let Some(find) = functions.FindClass {
                let class = find(env, c"app/bitspring/video/SoundOut".as_ptr());
                if class.is_null() {
                    if let Some(clear) = functions.ExceptionClear {
                        clear(env);
                    }
                    say("[error] the application has no sound output: playing without sound");
                } else if let Err(e) = bsv_audio::android::connect(env.cast(), class.cast()) {
                    say(&format!("[error] {e}: playing without sound"));
                }
            }
            // Where the small pictures over the seek bar and the like are put.
            if let Some(cache) = &cache {
                std::env::set_var("TMPDIR", cache);
            }
        }
    });
    let path = settings
        .map(PathBuf::from)
        .unwrap_or_else(Preferences::default_path);
    Box::into_raw(Box::new(Host::new(path, sound != 0))) as jlong
}

/// # Safety
/// `host` must come from `create` and not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_app_bitspring_video_Core_destroy(
    _env: *mut JNIEnv,
    _class: jclass,
    host: jlong,
) {
    if host != 0 {
        // SAFETY: upheld by the caller.
        drop(unsafe { Box::from_raw(host as *mut Host) });
    }
}

/// The application's windows: `video` for the picture, `overlay`, above it and see-through,
/// for subtitles, `width` by `height` pixels. Both `android.view.Surface`; a null `video`
/// says the windows are gone, and must be said before they are destroyed.
///
/// # Safety
/// `host` must be live; the surfaces live or null.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_app_bitspring_video_Core_setWindows(
    env: *mut JNIEnv,
    _class: jclass,
    host_address: jlong,
    video: jobject,
    overlay: jobject,
    width: jint,
    height: jint,
) {
    // SAFETY: upheld by the caller.
    let host = unsafe { host(host_address) };
    let windows = if video.is_null() {
        None
    } else {
        // SAFETY: both are live surfaces; each call returns a window with a reference of ours.
        unsafe {
            Some(Windows {
                video: ANativeWindow_fromSurface(env, video),
                overlay: if overlay.is_null() {
                    std::ptr::null_mut()
                } else {
                    ANativeWindow_fromSurface(env, overlay)
                },
            })
        }
    };
    host.set_windows(windows, (width.max(8) as u32, height.max(8) as u32));
}

/// What the system says of the display. `hdr`: bits for the kinds of HDR it takes
/// (1 Dolby Vision, 2 HDR10, 4 HLG, 8 HDR10+). Luminances in cd/m², 0 when not known.
/// `scale`: how many pixels one of the interface's units is.
///
/// # Safety
/// `host` must be live; `name` a string or null.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_app_bitspring_video_Core_setDisplay(
    env: *mut JNIEnv,
    _class: jclass,
    host_address: jlong,
    name: jstring,
    width: jint,
    height: jint,
    refresh_hz: jfloat,
    hdr: jint,
    peak_nits: jfloat,
    average_nits: jfloat,
    min_nits: jfloat,
    scale: jfloat,
) {
    // SAFETY: upheld by the caller.
    let (host, name) = unsafe { (host(host_address), text(env, name)) };
    let known = peak_nits > 0.0;
    let display = Display {
        id: 0,
        name: name
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Television".into()),
        builtin: false,
        connection: None,
        width: width.max(0) as u32,
        height: height.max(0) as u32,
        refresh_hz: if refresh_hz > 1.0 {
            refresh_hz as f64
        } else {
            60.0
        },
        wide_gamut: hdr != 0,
        // A television is switched to HDR by the system when an HDR picture arrives, and
        // back afterwards: one that takes it is as good as showing it.
        hdr: if hdr & (1 | 2 | 8) != 0 {
            HdrStatus::Active
        } else {
            HdrStatus::Unsupported
        },
        luminance: Luminance {
            peak_nits: if known { peak_nits } else { 203.0 },
            min_nits: (min_nits > 0.0).then_some(min_nits),
            max_frame_avg_nits: (average_nits > 0.0).then_some(average_nits),
            source: if known {
                LuminanceSource::Os
            } else {
                LuminanceSource::Assumed
            },
        },
        edid: None,
        os: OsReport::Unknown,
    };
    if scale > 0.0 && (scale - host.scale).abs() > 0.001 {
        host.scale = scale;
        host.send(Command::SubtitleLift(host.subtitle_lift()));
    }
    host.takes_hdr10 = hdr & (2 | 8) != 0;
    host.set_display(display, hdr & 1 != 0);
}

/// One command, as the interface writes them.
///
/// # Safety
/// `host` must be live; `command` a string.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_app_bitspring_video_Core_command(
    env: *mut JNIEnv,
    _class: jclass,
    host_address: jlong,
    command: jstring,
) {
    // SAFETY: upheld by the caller.
    let (host, command) = unsafe { (host(host_address), text(env, command)) };
    if let Some(command) = command {
        host.command(&command);
    }
}

/// The player's state as JSON, brought up to date first.
///
/// # Safety
/// `host` must be live.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_app_bitspring_video_Core_state(
    env: *mut JNIEnv,
    _class: jclass,
    host_address: jlong,
) -> jstring {
    // SAFETY: upheld by the caller.
    let host = unsafe { host(host_address) };
    host.refresh();
    // SAFETY: `env` is the calling thread's.
    unsafe { java_string(env, &host.state) }
}

/// A look at a film apart from playing it, for the screen where films are chosen: the frame
/// at `at` seconds (negative: where one is usually taken) written to `picture` as a PNG
/// `width` pixels wide, and what the film is, as JSON (see `glance`); null when the file is
/// no film that can be read. It takes as long as decoding one picture does: call it from a
/// thread that may wait.
///
/// # Safety
/// `path` and `picture` must be strings.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_app_bitspring_video_Core_glance(
    env: *mut JNIEnv,
    _class: jclass,
    path: jstring,
    at: f64,
    width: i32,
    picture: jstring,
) -> jstring {
    // SAFETY: upheld by the caller.
    let (path, picture) = unsafe { (text(env, path), text(env, picture)) };
    let (Some(path), Some(picture)) = (path, picture) else {
        return std::ptr::null_mut();
    };
    let at = (at >= 0.0).then_some(at);
    let width = width.clamp(64, 1920) as u32;
    match bitspring_video::glance::look(&path, at, width, std::path::Path::new(&picture)) {
        Ok(glance) => match serde_json::to_string(&glance) {
            // SAFETY: `env` is the calling thread's.
            Ok(json) => unsafe { java_string(env, &json) },
            Err(_) => std::ptr::null_mut(),
        },
        Err(_) => std::ptr::null_mut(),
    }
}

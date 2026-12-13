//! Android's sound output: the system's `AudioTrack`.
//!
//! It takes two kinds of sound. Decoded sound goes in as 32-bit float samples, as everywhere
//! else. And a stream can go in undecoded, exactly as it lies in the file, for the television
//! or the receiver behind it to decode: the only way Dolby Atmos survives, since nobody but a
//! licensed decoder can unpack its objects.
//!
//! `AudioTrack` is a Java class. The application's `SoundOut` (Kotlin) holds the one track
//! there is and exposes it as a handful of static functions over plain numbers; this module
//! calls those, from the thread that reads the file (writes) and from a thread of its own
//! that starts and stops the track and asks it where playback is.
//!
//! Time is told by the track's timestamps: "frame N was heard at moment T". Between two of
//! them the position is carried forward by the system's clock, so the picture is not timed by
//! how often we ask.

use std::ffi::{CStr, c_void};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use jni_sys::{JNIEnv, JavaVM, jclass, jint, jmethodID, jobject, jvalue};

use crate::stall::StallWatch;
use crate::{Anchor, Clock, Controls, Device, Error, Format, Shared};

/// How a stream is handed on undecoded. The numbers are `android.media.AudioFormat`'s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    /// Dolby Digital.
    Ac3 = 5,
    /// Dolby Digital Plus.
    Eac3 = 6,
    /// Dolby Digital Plus carrying Dolby Atmos (its objects are "joint object coding").
    Eac3Atmos = 18,
}

impl Encoding {
    /// What it is called where the sound's path is shown.
    pub fn name(self) -> &'static str {
        match self {
            Encoding::Ac3 => "Dolby Digital",
            Encoding::Eac3 => "Dolby Digital Plus",
            Encoding::Eac3Atmos => "Dolby Digital Plus with Dolby Atmos",
        }
    }
}

/// 32-bit float samples, in `AudioFormat`'s numbering.
const PLAIN: jint = 4;
/// The most bytes handed over in one go, and so the largest unit of a stream taken.
const BUFFER: usize = 1 << 18;

// ---- The application's side ------------------------------------------------------------------

struct Bridge {
    machine: *mut JavaVM,
    class: jclass,
    plain_channels: jmethodID,
    accepts: jmethodID,
    open: jmethodID,
    write: jmethodID,
    play: jmethodID,
    pause: jmethodID,
    flush: jmethodID,
    release: jmethodID,
    volume: jmethodID,
    position: jmethodID,
    name: jmethodID,
}

// SAFETY: a JavaVM, a global class reference and method ids are valid on every thread.
unsafe impl Send for Bridge {}
unsafe impl Sync for Bridge {}

static BRIDGE: OnceLock<Bridge> = OnceLock::new();

/// Tell this crate where the application's `SoundOut` is. Called once, by the library the
/// application loads, before any sound is opened.
///
/// # Safety
/// `env` must be the calling thread's `JNIEnv*`, and `class` a reference to the class with
/// the static functions this module calls (see `SoundOut.kt`).
pub unsafe fn connect(env: *mut c_void, class: *mut c_void) -> Result<(), Error> {
    let env = env as *mut JNIEnv;
    // SAFETY: upheld by the caller; every function used is part of JNI 1.6.
    unsafe {
        let functions = &**env;
        let missing = || Error("this Java runtime lacks a JNI function".into());
        let mut machine = std::ptr::null_mut();
        if (functions.GetJavaVM.ok_or_else(missing)?)(env, &mut machine) != 0 {
            return Err(Error("the Java virtual machine cannot be reached".into()));
        }
        let class = (functions.NewGlobalRef.ok_or_else(missing)?)(env, class as jobject) as jclass;
        let find = functions.GetStaticMethodID.ok_or_else(missing)?;
        let clear = functions.ExceptionClear.ok_or_else(missing)?;
        let method = |name: &CStr, signature: &CStr| -> Result<jmethodID, Error> {
            let id = find(env, class, name.as_ptr(), signature.as_ptr());
            if id.is_null() {
                clear(env);
                return Err(Error(format!(
                    "the application has no sound function {}",
                    name.to_string_lossy()
                )));
            }
            Ok(id)
        };
        let bridge = Bridge {
            machine,
            class,
            plain_channels: method(c"plainChannels", c"()I")?,
            accepts: method(c"accepts", c"(III)Z")?,
            open: method(c"open", c"(IIIZ)I")?,
            write: method(c"write", c"(ILjava/nio/ByteBuffer;II)I")?,
            play: method(c"play", c"(I)V")?,
            pause: method(c"pause", c"(I)V")?,
            flush: method(c"flush", c"(I)V")?,
            release: method(c"release", c"(I)V")?,
            volume: method(c"volume", c"(IF)V")?,
            position: method(c"position", c"(I[J)Z")?,
            name: method(c"name", c"(I)Ljava/lang/String;")?,
        };
        let _ = BRIDGE.set(bridge);
    }
    Ok(())
}

/// This thread's way into Java, made on first use and given up when the thread ends: a
/// thread that ends still attached brings the whole program down.
struct Attached(*mut JNIEnv);

impl Drop for Attached {
    fn drop(&mut self) {
        if let Some(bridge) = BRIDGE.get() {
            // SAFETY: this thread attached itself in `env`.
            unsafe {
                if let Some(detach) = (**bridge.machine).DetachCurrentThread {
                    detach(bridge.machine);
                }
            }
        }
    }
}

thread_local! {
    static ATTACHED: std::cell::OnceCell<Option<Attached>> = const { std::cell::OnceCell::new() };
}

/// The bridge and this thread's environment, or `None` when the application never connected.
fn java() -> Option<(&'static Bridge, *mut JNIEnv)> {
    let bridge = BRIDGE.get()?;
    let env = ATTACHED.with(|cell| {
        cell.get_or_init(|| {
            let mut env: *mut c_void = std::ptr::null_mut();
            // SAFETY: the machine is live for the life of the process.
            let attached = unsafe {
                let attach = (**bridge.machine).AttachCurrentThread?;
                attach(bridge.machine, &mut env, std::ptr::null_mut()) == 0
            };
            (attached && !env.is_null()).then(|| Attached(env as *mut JNIEnv))
        })
        .as_ref()
        .map(|a| a.0)
    })?;
    Some((bridge, env))
}

/// Whatever went wrong in Java is not ours to carry: the functions called report failure in
/// what they return.
///
/// # Safety
/// `env` must be this thread's.
unsafe fn forget_exception(env: *mut JNIEnv) {
    // SAFETY: upheld by the caller.
    unsafe {
        let functions = &**env;
        if let (Some(check), Some(clear)) = (functions.ExceptionCheck, functions.ExceptionClear)
            && check(env) != 0
        {
            clear(env);
        }
    }
}

fn call_void(method: impl Fn(&Bridge) -> jmethodID, arguments: &[jvalue]) {
    let Some((bridge, env)) = java() else { return };
    // SAFETY: the method takes exactly these arguments and returns nothing.
    unsafe {
        if let Some(call) = (**env).CallStaticVoidMethodA {
            call(env, bridge.class, method(bridge), arguments.as_ptr());
        }
        forget_exception(env);
    }
}

fn call_int(method: impl Fn(&Bridge) -> jmethodID, arguments: &[jvalue]) -> jint {
    let Some((bridge, env)) = java() else {
        return 0;
    };
    // SAFETY: the method takes exactly these arguments and returns an int.
    unsafe {
        let result = match (**env).CallStaticIntMethodA {
            Some(call) => call(env, bridge.class, method(bridge), arguments.as_ptr()),
            None => 0,
        };
        forget_exception(env);
        result
    }
}

/// A Java object kept alive across threads by a global reference.
struct Kept(jobject);

// SAFETY: a global reference may be used from any thread.
unsafe impl Send for Kept {}
unsafe impl Sync for Kept {}

impl Kept {
    /// # Safety
    /// `local` must be a live local reference of `env`'s thread; it is given up here.
    unsafe fn from_local(env: *mut JNIEnv, local: jobject) -> Option<Kept> {
        if local.is_null() {
            return None;
        }
        // SAFETY: upheld by the caller.
        unsafe {
            let functions = &**env;
            let global = (functions.NewGlobalRef?)(env, local);
            (functions.DeleteLocalRef?)(env, local);
            (!global.is_null()).then_some(Kept(global))
        }
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        if let Some((_, env)) = java() {
            // SAFETY: the reference is ours.
            unsafe {
                if let Some(delete) = (**env).DeleteGlobalRef {
                    delete(env, self.0);
                }
            }
        }
    }
}

/// The name of the output the track plays through, as the system gives it.
fn output_name(id: jint) -> String {
    let unknown = || "the system's output".to_string();
    let Some((bridge, env)) = java() else {
        return unknown();
    };
    // SAFETY: `name` takes nothing and returns a string, whose characters are released
    // before the reference is.
    unsafe {
        let functions = &**env;
        let (Some(call), Some(length), Some(get), Some(release), Some(delete)) = (
            functions.CallStaticObjectMethodA,
            functions.GetStringLength,
            functions.GetStringChars,
            functions.ReleaseStringChars,
            functions.DeleteLocalRef,
        ) else {
            return unknown();
        };
        let string = call(env, bridge.class, bridge.name, [jvalue { i: id }].as_ptr());
        forget_exception(env);
        if string.is_null() {
            return unknown();
        }
        let characters = get(env, string, std::ptr::null_mut());
        let name = if characters.is_null() {
            unknown()
        } else {
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(
                characters,
                length(env, string) as usize,
            ));
            release(env, string, characters);
            text
        };
        delete(env, string);
        if name.is_empty() { unknown() } else { name }
    }
}

unsafe extern "C" {
    fn __system_property_get(name: *const std::ffi::c_char, value: *mut std::ffi::c_char) -> i32;
}

/// For finding out what a device does with a stream it does not say it takes:
/// `adb shell setprop debug.bsv.passthrough force` has the stream offered all the same.
pub fn forced() -> bool {
    let mut value = [0 as std::ffi::c_char; 92];
    // SAFETY: the buffer is as long as a property's value can be.
    unsafe {
        __system_property_get(c"debug.bsv.passthrough".as_ptr(), value.as_mut_ptr());
        CStr::from_ptr(value.as_ptr()).to_bytes() == b"force"
    }
}

/// Whether what is connected says now that it takes `encoding` undecoded. Opens nothing, so
/// it may be asked every few seconds: how a stream decoded because the output would not
/// have it learns that it would now (a receiver switched on, HDMI renegotiated at last).
pub fn accepts(encoding: Encoding, rate: u32, channels: u16) -> bool {
    let Some((bridge, env)) = java() else {
        return false;
    };
    let arguments = [
        jvalue {
            i: encoding as jint,
        },
        jvalue { i: rate as jint },
        jvalue {
            i: channels as jint,
        },
    ];
    // SAFETY: `accepts` takes three ints and returns a boolean.
    unsafe {
        let Some(call) = (**env).CallStaticBooleanMethodA else {
            return false;
        };
        let answer = call(env, bridge.class, bridge.accepts, arguments.as_ptr());
        forget_exception(env);
        answer != 0
    }
}

/// Android offers no choice of output: sound goes where the system sends it.
pub fn devices() -> (Vec<Device>, Option<String>) {
    (Vec::new(), None)
}

// ---- The output ------------------------------------------------------------------------------

/// What the writing side and the keeper of time share besides [`Shared`].
struct Track {
    /// Frames handed to the track since the last flush.
    written: AtomicU64,
    /// The last write left sound the track did not take: it is full, or takes nothing.
    refused: AtomicBool,
    /// Goes up at each flush: what the keeper knew of the track's position is then void, and
    /// the track is paused.
    flushes: AtomicU64,
    stop: AtomicBool,
    /// The volume last set on the track, as `f32` bits.
    volume: AtomicU32,
    /// The application's number for the track: what is asked of it is asked by this number,
    /// and passed over once another track has taken its place.
    id: jint,
}

pub struct AudioOutput {
    shared: Arc<Shared>,
    track: Arc<Track>,
    keeper: Option<JoinHandle<()>>,
    format: Format,
    /// What is handed to Java: a `ByteBuffer` over `memory`.
    buffer: Kept,
    memory: Box<[u8]>,
    /// Bytes of one frame of plain sound; 0 for a stream handed on undecoded.
    frame_bytes: usize,
    /// A unit of the stream the track took only part of: the bytes of `memory` still to go,
    /// and the frames it stands for.
    pending: std::ops::Range<usize>,
    pending_frames: u64,
}

impl AudioOutput {
    /// Open the output for decoded sound, at `preferred_rate`, with as many of the track's
    /// channels as what is connected takes (a television's own speakers: two).
    pub fn open(
        preferred_rate: u32,
        track_channels: u16,
        _chosen: Option<&str>,
    ) -> Result<AudioOutput, Error> {
        let most = call_int(|b| b.plain_channels, &[]).max(2) as u16;
        let channels = match track_channels.min(most) {
            0 | 2 => 2,
            1 => 1,
            3..=6 if most >= 6 => 6,
            7.. if most >= 8 => 8,
            7.. if most >= 6 => 6,
            _ => 2,
        };
        AudioOutput::open_as(PLAIN, preferred_rate, channels, None, false)
    }

    /// Open the output for a stream handed on as it is, if what is connected says it takes
    /// one. `force`: try even though nothing says so.
    pub fn open_encoded(
        encoding: Encoding,
        rate: u32,
        channels: u16,
        force: bool,
    ) -> Result<AudioOutput, Error> {
        AudioOutput::open_as(encoding as jint, rate, channels, Some(encoding), force)
    }

    fn open_as(
        encoding: jint,
        rate: u32,
        channels: u16,
        passed_on: Option<Encoding>,
        force: bool,
    ) -> Result<AudioOutput, Error> {
        let Some((_, env)) = java() else {
            return Err(Error(
                "the application's sound output is not connected".into(),
            ));
        };
        let opened = call_int(
            |b| b.open,
            &[
                jvalue { i: encoding },
                jvalue { i: rate as jint },
                jvalue {
                    i: channels as jint,
                },
                jvalue { z: force as u8 },
            ],
        );
        // The track's number and how many channels it was given, in one figure.
        let (id, opened) = (opened >> 8, opened & 0xFF);
        if opened <= 0 {
            return Err(Error(match passed_on {
                Some(encoding) => format!("the output does not take {}", encoding.name()),
                None => format!("the system gave no output for {channels} channels at {rate} Hz"),
            }));
        }
        let mut memory = vec![0u8; BUFFER].into_boxed_slice();
        // SAFETY: the buffer covers `memory`, which lives in a box of its own for as long as
        // this output does, and the output outlives every call that uses the buffer.
        let buffer = unsafe {
            let make = (**env)
                .NewDirectByteBuffer
                .ok_or(Error("no direct buffers".into()))?;
            let local = make(env, memory.as_mut_ptr().cast(), BUFFER as i64);
            forget_exception(env);
            Kept::from_local(env, local)
        };
        let Some(buffer) = buffer else {
            call_void(|b| b.release, &[jvalue { i: id }]);
            return Err(Error(
                "the system gave no buffer to hand sound over in".into(),
            ));
        };

        let shared = Arc::new(Shared::new(rate));
        let track = Arc::new(Track {
            written: AtomicU64::new(0),
            refused: AtomicBool::new(false),
            flushes: AtomicU64::new(0),
            stop: AtomicBool::new(false),
            volume: AtomicU32::new(1.0f32.to_bits()),
            id,
        });
        let keeper = std::thread::Builder::new()
            .name("bsv-sound-clock".into())
            .spawn({
                let (shared, track) = (shared.clone(), track.clone());
                let plain = passed_on.is_none();
                move || keep_time(&shared, &track, plain)
            })
            .map_err(|e| Error(e.to_string()))?;
        let plain = passed_on.is_none();
        Ok(AudioOutput {
            shared,
            track,
            keeper: Some(keeper),
            format: Format {
                device: output_name(id),
                sample_rate: rate,
                channels: opened as u16,
                passed_on: passed_on.map(|e| e.name().to_string()),
            },
            buffer,
            memory,
            frame_bytes: if plain { opened as usize * 4 } else { 0 },
            pending: 0..0,
            pending_frames: 0,
        })
    }

    pub fn format(&self) -> &Format {
        &self.format
    }

    /// The track has gone (what it played through was taken away), or has stopped taking
    /// sound while meant to be playing: sound has to be opened again.
    pub fn lost(&self) -> bool {
        self.shared.lost.load(Ordering::Acquire)
    }

    pub fn clock(&self) -> Clock {
        Clock {
            shared: self.shared.clone(),
        }
    }

    pub fn controls(&self) -> Controls {
        Controls {
            shared: self.shared.clone(),
        }
    }

    /// Hand `memory[range]` to the track; returns how many bytes it took.
    fn hand_over(&mut self, range: std::ops::Range<usize>) -> usize {
        let taken = call_int(
            |b| b.write,
            &[
                jvalue { i: self.track.id },
                jvalue { l: self.buffer.0 },
                jvalue {
                    i: range.start as jint,
                },
                jvalue {
                    i: range.len() as jint,
                },
            ],
        );
        if taken < 0 {
            // The track is dead: the player opens the sound again.
            self.shared.lost.store(true, Ordering::Release);
            return 0;
        }
        let taken = (taken as usize).min(range.len());
        self.track
            .refused
            .store(taken < range.len(), Ordering::Release);
        taken
    }

    /// Queue interleaved samples; returns how many were taken. Fewer than given means the
    /// track is full: try again shortly with the rest.
    pub fn write(&mut self, samples: &[f32]) -> usize {
        if self.frame_bytes == 0 {
            return samples.len(); // not this output's kind of sound: nothing to do with it
        }
        let frames = (samples.len() * 4).min(BUFFER) / self.frame_bytes;
        let bytes = frames * self.frame_bytes;
        if bytes == 0 {
            return 0;
        }
        for (to, sample) in self.memory[..bytes].chunks_exact_mut(4).zip(samples) {
            to.copy_from_slice(&sample.to_ne_bytes());
        }
        let taken = self.hand_over(0..bytes) / self.frame_bytes;
        self.track.written.fetch_add(taken as u64, Ordering::AcqRel);
        taken * self.frame_bytes / 4
    }

    /// Queue one unit of a stream handed on as it is (a packet of the file), which holds
    /// `frames` frames of sound. Returns whether it was taken: `false` means the track is
    /// full, and the same unit is to be offered again shortly.
    pub fn write_encoded(&mut self, unit: &[u8], frames: u32) -> bool {
        if self.frame_bytes != 0 {
            return true;
        }
        // The rest of the unit before first: a unit is never handed over out of order.
        if !self.finish_pending() {
            return false;
        }
        if unit.is_empty() || unit.len() > BUFFER {
            return true; // nothing in it, or nothing a track could take: passed over
        }
        self.memory[..unit.len()].copy_from_slice(unit);
        self.pending = 0..unit.len();
        self.pending_frames = frames as u64;
        self.finish_pending();
        true
    }

    /// Hand over what is left of the last unit. Returns whether all of it has gone.
    fn finish_pending(&mut self) -> bool {
        if self.pending.is_empty() {
            return true;
        }
        let taken = self.hand_over(self.pending.clone());
        self.pending.start += taken;
        if self.pending.is_empty() {
            self.track
                .written
                .fetch_add(self.pending_frames, Ordering::AcqRel);
            return true;
        }
        false
    }

    /// Throw away everything queued and forget the time base: the step before sound from a
    /// new position is written.
    pub fn flush(&mut self) {
        let s = &self.shared;
        s.has_base.store(false, Ordering::Release);
        s.ended.store(false, Ordering::Release);
        // The keeper starts the track again once it has seen the flush.
        call_void(|b| b.pause, &[jvalue { i: self.track.id }]);
        call_void(|b| b.flush, &[jvalue { i: self.track.id }]);
        self.pending = 0..0;
        self.track.written.store(0, Ordering::Release);
        self.track.refused.store(false, Ordering::Release);
        self.track.flushes.fetch_add(1, Ordering::AcqRel);
        s.publish(Anchor::default());
    }

    /// Declare the media time of the next sample written after a [`flush`](Self::flush), and
    /// how many seconds of media each second of the sound from there on holds.
    pub fn set_base(&mut self, seconds: f64, speed: f64) {
        self.shared.speed.store(speed.to_bits(), Ordering::Release);
        self.shared.base.store(seconds.to_bits(), Ordering::Release);
        self.shared.has_base.store(true, Ordering::Release);
    }

    /// No more sound will come for this track.
    pub fn set_ended(&mut self) {
        self.shared.ended.store(true, Ordering::Release);
    }
}

impl Drop for AudioOutput {
    fn drop(&mut self) {
        // A clock left over from this output tells no time once it is gone.
        self.shared.has_base.store(false, Ordering::Release);
        self.track.stop.store(true, Ordering::Release);
        if let Some(keeper) = self.keeper.take() {
            let _ = keeper.join();
        }
        call_void(|b| b.release, &[jvalue { i: self.track.id }]);
    }
}

/// Where the track says playback is.
struct Position {
    /// A frame, and how long ago it was heard, in nanoseconds. `None` while the track has no
    /// timestamp to give (just after starting).
    heard: Option<(u64, u64)>,
    /// Frames the track has taken out of its buffer: ahead of what is heard.
    taken: u64,
    underruns: u64,
}

fn ask_position(id: jint, array: &Kept) -> Option<Position> {
    let (bridge, env) = java()?;
    let mut values = [0i64; 4];
    // SAFETY: `position` takes a long array of at least four and returns a boolean.
    unsafe {
        let functions = &**env;
        let ok = (functions.CallStaticBooleanMethodA?)(
            env,
            bridge.class,
            bridge.position,
            [jvalue { i: id }, jvalue { l: array.0 }].as_ptr(),
        );
        forget_exception(env);
        if ok == 0 {
            return None;
        }
        (functions.GetLongArrayRegion?)(env, array.0, 0, 4, values.as_mut_ptr());
        forget_exception(env);
    }
    Some(Position {
        heard: (values[0] >= 0 && values[1] >= 0).then_some((values[0] as u64, values[1] as u64)),
        taken: values[2].max(0) as u64,
        underruns: values[3].max(0) as u64,
    })
}

/// Start and stop the track as the player says, set its volume, and keep the clock: what the
/// device's callback does elsewhere. Runs until the output is dropped.
fn keep_time(shared: &Shared, track: &Track, plain: bool) {
    const TICK: Duration = Duration::from_millis(10);
    // A timestamp is asked for often until there is one, then seldom: on some devices the
    // question is dear, and the answer changes nothing while the track plays steadily.
    const ASK_SOON: Duration = Duration::from_millis(10);
    const ASK_LATER: Duration = Duration::from_millis(500);

    let Some((_, env)) = java() else { return };
    // SAFETY: a new long array of four, kept by a global reference.
    let array = unsafe {
        let Some(make) = (**env).NewLongArray else {
            return;
        };
        let local = make(env, 4);
        forget_exception(env);
        Kept::from_local(env, local)
    };
    let Some(array) = array else { return };

    let rate = shared.rate as f64;
    let mut playing = false;
    let mut seen_flush = track.flushes.load(Ordering::Acquire);
    // The last timestamp: a frame, and when on our clock it was heard.
    let mut stamp: Option<(u64, u64)> = None;
    // How far what is heard lags what the track has taken, for the moments without a stamp.
    let mut lag = 0u64;
    let mut ask_at = Instant::now();
    // When the track was last started or emptied, on our clock: a stamp from before that
    // describes a run of the track that is over.
    let mut since = 0u64;
    // The frame being heard, as last worked out.
    let mut heard = 0u64;
    let mut ended_at: Option<(u64, u64)> = None;
    // Said once, when the track has played a while and has told no time.
    let mut unstamped_since: Option<Instant> = None;
    let mut said_unstamped = false;
    // What the track had taken when last asked, since it was last started or emptied, and
    // whether that stands still although there is sound in it to play.
    let mut last_taken: Option<u64> = None;
    let mut stall = StallWatch::default();
    // The track would not play the end of the sound: the clock runs on from where it stopped.
    let mut gave_up_on_end = false;

    while !track.stop.load(Ordering::Acquire) {
        let flushes = track.flushes.load(Ordering::Acquire);
        if flushes != seen_flush {
            seen_flush = flushes;
            playing = false; // the flush paused the track
            stamp = None;
            last_taken = None;
            stall = StallWatch::default();
            heard = 0;
            ended_at = None;
            gave_up_on_end = false;
            ask_at = Instant::now();
            since = shared.epoch.elapsed().as_nanos() as u64;
        }
        let wanted = shared.playing.load(Ordering::Acquire);
        if wanted != playing {
            call_void(
                |b| if wanted { b.play } else { b.pause },
                &[jvalue { i: track.id }],
            );
            playing = wanted;
            // The track's timestamps start anew when it does.
            stamp = None;
            last_taken = None;
            stall = StallWatch::default();
            ask_at = Instant::now();
            since = shared.epoch.elapsed().as_nanos() as u64;
        }
        let mut gain = f32::from_bits(shared.gain.load(Ordering::Relaxed)).clamp(0.0, 1.0);
        if !plain {
            // A stream handed on undecoded is not ours to make quieter: its loudness is set
            // where it is decoded. It is only ever silenced, for mute.
            gain = if gain < 0.001 { 0.0 } else { 1.0 };
        }
        if gain.to_bits() != track.volume.load(Ordering::Relaxed) {
            track.volume.store(gain.to_bits(), Ordering::Relaxed);
            call_void(|b| b.volume, &[jvalue { i: track.id }, jvalue { f: gain }]);
        }

        let now = shared.epoch.elapsed().as_nanos() as u64;
        let written = track.written.load(Ordering::Acquire);
        let mut taken = None;
        if playing && Instant::now() >= ask_at {
            match ask_position(track.id, &array) {
                Some(position) => {
                    shared
                        .underruns
                        .store(position.underruns, Ordering::Relaxed);
                    taken = Some(position.taken);
                    last_taken = Some(position.taken);
                    // Only a stamp taken since the track was last started counts, and only one
                    // that names a frame written since it was last emptied.
                    let fresh = position.heard.filter(|(frame, ago)| {
                        *frame <= written && now.saturating_sub(*ago) >= since
                    });
                    if let Some((frame, ago)) = fresh {
                        stamp = Some((frame, now.saturating_sub(ago)));
                        lag = position.taken.saturating_sub(frame);
                    }
                    ask_at = Instant::now() + if fresh.is_some() { ASK_LATER } else { ASK_SOON };
                }
                None => ask_at = Instant::now() + ASK_SOON,
            }
        }

        // A track that is meant to play and has sound it has not taken (or refused some),
        // yet takes none of it, is as good as gone: rebuilt by the system behind our back
        // after the television renegotiated HDMI, it may wait for ever, and time with it.
        // Opened again, it plays.
        let over = shared.ended.load(Ordering::Acquire);
        let refused = track.refused.load(Ordering::Acquire);
        let waiting = last_taken.filter(|taken| playing && (*taken < written || refused));
        if let Some(still) = stall.look(waiting, Instant::now()) {
            if over {
                // All the sound is in, and the track will not play the last of it (one that
                // has not started waits for a fuller buffer than the end of a film may give):
                // time goes on without it, so that the picture reaches the end.
                if !gave_up_on_end {
                    gave_up_on_end = true;
                    eprintln!(
                        "[warn] sound: the output will not play the last {:.1} s: time goes on \
                         without it",
                        written.saturating_sub(heard) as f64 / rate,
                    );
                }
            } else if !shared.lost.swap(true, Ordering::AcqRel) {
                eprintln!(
                    "[warn] sound: the output has taken nothing for {:.1} s ({} of {written} \
                     frames handed over): opening it again",
                    still.as_secs_f64(),
                    last_taken.unwrap_or(0),
                );
            }
        }

        if playing && stamp.is_none() && written > 0 {
            let since = *unstamped_since.get_or_insert_with(Instant::now);
            if !said_unstamped && since.elapsed() > Duration::from_secs(3) {
                said_unstamped = true;
                eprintln!(
                    "[warn] sound: the output says nothing of when sound is heard: time is told by \
                     what it has taken, and the picture may lead the sound by the output's delay"
                );
            }
        } else {
            unstamped_since = None;
        }
        if playing {
            let ended = shared.ended.load(Ordering::Acquire);
            let mut frame = match (stamp, taken) {
                (Some((frame, at)), _) => {
                    frame + (now.saturating_sub(at) as f64 / 1e9 * rate) as u64
                }
                (None, Some(taken)) => taken.saturating_sub(lag),
                (None, None) => heard,
            };
            if frame >= written || gave_up_on_end {
                if ended {
                    // Once the track is over, time keeps moving at the clock's pace: from the
                    // end of the sound, or from where it stopped when it would not play that.
                    let start = if gave_up_on_end { heard } else { written };
                    let (from, at) = *ended_at.get_or_insert((start, now));
                    frame = from + (now.saturating_sub(at) as f64 / 1e9 * rate) as u64;
                } else {
                    frame = written;
                }
            }
            // Never backwards: a stamp that corrects an estimate holds time still instead.
            heard = heard.max(frame);
        }
        // `before` at `heard_at` and running: the clock carries on from there by itself, up
        // to `total`. Standing still, it reads `total` less `latency`: where `heard` is.
        let total = written.max(heard);
        let behind = ((total - heard) as f64 / rate * 1e9) as u64;
        shared.publish(Anchor {
            before: heard,
            total,
            heard_at: now,
            latency: if playing { 0 } else { behind },
            running: playing && (total > heard || shared.ended.load(Ordering::Acquire)),
        });
        std::thread::sleep(TICK);
    }
}

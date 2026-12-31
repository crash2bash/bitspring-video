//! The video engine: FFmpeg decodes, libplacebo renders, this crate keeps the two apart.
//!
//! A [`Source`] reads the file, a [`VideoDecoder`] and an [`AudioDecoder`] turn its packets into
//! pictures and sound, and a [`Gpu`] shows the pictures. Each belongs to one thread; [`Packet`]
//! and [`Frame`] values travel between them over whatever channel the caller likes. The engine
//! itself holds no locks.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr::NonNull;

pub use bsv_display::expand::Light;
use bsv_display::policy::{self, Output, Primaries, Signal, SourceTransfer};

mod charset;
mod ffi;
mod fonts;
mod home;
mod loopback;

pub use home::Home;
pub use loopback::Loopback;

/// An address the engine may connect to: one of the two kinds that have been checked, and
/// nothing else can be made into one.
pub trait Served: served::Checked {
    /// The whole address.
    fn address(&self) -> &str;
}

mod served {
    /// Only the engine's own address types are checked.
    pub trait Checked {}
    impl Checked for super::Loopback {}
    impl Checked for super::Home {}
}

impl Served for Loopback {
    fn address(&self) -> &str {
        self.as_str()
    }
}

impl Served for Home {
    fn address(&self) -> &str {
        self.as_str()
    }
}

#[derive(Debug)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// What a subtitle file says, in UTF-8 whatever it is written in. A file that cannot be read
/// here is left to FFmpeg, which says what is wrong with it.
fn subtitle_text(path: &str) -> Option<String> {
    use std::io::Read;
    // As FFmpeg takes it.
    let path = path.strip_prefix("file:").unwrap_or(path);
    // Looked at before it is opened: a pipe would keep the opening waiting.
    let about = std::fs::metadata(path).ok()?;
    if !about.is_file() || about.len() > charset::LARGEST {
        return None;
    }
    // The file may be growing still: no more is read than would be taken.
    let mut bytes = Vec::with_capacity(about.len() as usize);
    let mut file = std::fs::File::open(path).ok()?.take(charset::LARGEST + 1);
    file.read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > charset::LARGEST {
        return None;
    }
    let (text, charset) = charset::to_utf8(bytes);
    if let Some(charset) = charset {
        eprintln!("[info] subtitles: a file that is not UTF-8 throughout, read as {charset}");
    }
    Some(text)
}

fn text(buf: &[c_char]) -> String {
    // SAFETY: the C side always NUL-terminates these fixed buffers.
    unsafe { CStr::from_ptr(buf.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

// ---- Logging --------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    Error = 1,
    Warning = 2,
    Info = 3,
    Debug = 4,
}

extern "C" fn log_to_stderr(_user: *mut c_void, level: c_int, message: *const c_char) {
    // SAFETY: the C side passes a NUL-terminated string valid for this call.
    let message = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    let tag = match level {
        1 => "error",
        2 => "warn",
        3 => "info",
        _ => "debug",
    };
    eprintln!("[{tag}] {}", message.trim_end());
}

static LOG_FILE: std::sync::Mutex<Option<std::fs::File>> = std::sync::Mutex::new(None);

extern "C" fn log_to_file(_user: *mut c_void, level: c_int, message: *const c_char) {
    use std::io::Write;
    // SAFETY: the C side passes a NUL-terminated string valid for this call.
    let message = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    let tag = match level {
        1 => "error",
        2 => "warn",
        3 => "info",
        _ => "debug",
    };
    if let Ok(mut file) = LOG_FILE.lock()
        && let Some(file) = file.as_mut()
    {
        let _ = writeln!(file, "[{tag}] {}", message.trim_end());
    }
}

/// Send FFmpeg's and libplacebo's messages to a file, up to `level`: for a program with no
/// console to print to. The file is started afresh.
pub fn log_to_file_up_to(path: &std::path::Path, level: LogLevel) -> std::io::Result<()> {
    *LOG_FILE.lock().unwrap() = Some(std::fs::File::create(path)?);
    // SAFETY: the callback is a plain function that lives for the whole program.
    unsafe { ffi::bsv_set_log(Some(log_to_file), std::ptr::null_mut(), level as c_int) };
    Ok(())
}

/// Add a line of the caller's own to the log file, if there is one.
pub fn log_line(text: &str) {
    use std::io::Write;
    if let Ok(mut file) = LOG_FILE.lock()
        && let Some(file) = file.as_mut()
    {
        let _ = writeln!(file, "{text}");
    }
}

/// Send FFmpeg's and libplacebo's messages to stderr, up to `level`.
pub fn log_to_stderr_up_to(level: LogLevel) {
    // SAFETY: the callback is a plain function that lives for the whole program.
    unsafe { ffi::bsv_set_log(Some(log_to_stderr), std::ptr::null_mut(), level as c_int) };
}

// ---- Media ----------------------------------------------------------------------------------

/// Dolby Vision as declared by the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DolbyVision {
    pub profile: u8,
    pub level: u8,
    /// 1: HDR10-compatible base layer, 2: SDR, 4: HLG, 0: none (profile 5).
    pub base_layer_compatibility: u8,
    /// A second video layer exists (profile 7). Only the base layer and the RPU are used.
    pub enhancement_layer: bool,
}

impl DolbyVision {
    /// What the base layer is when shown without the RPU: "HDR10", "HLG" or "SDR". `None`
    /// when it cannot stand alone (profile 5, whose base layer is in Dolby's own colours).
    pub fn base_layer(&self) -> Option<&'static str> {
        match self.base_layer_compatibility {
            1 | 6 => Some("HDR10"),
            2 => Some("SDR"),
            4 => Some("HLG"),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MediaInfo {
    pub width: u32,
    pub height: u32,
    /// How wide one pixel is shown against its height: 1 for square pixels.
    pub pixel_aspect: f64,
    /// How far the picture is to be turned, clockwise, to stand upright: 0, 90, 180 or 270.
    pub rotation: u32,
    pub bit_depth: u32,
    pub fps: f64,
    /// Seconds, 0 when the container does not say.
    pub duration: f64,
    pub codec: String,
    pub pixel_format: String,
    /// The platform's video decoder is in use.
    pub hardware: bool,
    pub primaries: Primaries,
    pub transfer: SourceTransfer,
    /// HDR10 mastering display range, cd/m².
    pub mastering_nits: Option<(f32, f32)>,
    pub max_cll: Option<f32>,
    pub max_fall: Option<f32>,
    pub dolby_vision: Option<DolbyVision>,
}

impl MediaInfo {
    fn from_c(c: &ffi::bsv_media_info) -> MediaInfo {
        let dolby_vision = (c.dv_profile > 0).then_some(DolbyVision {
            profile: c.dv_profile as u8,
            level: c.dv_level as u8,
            base_layer_compatibility: c.dv_bl_compatibility as u8,
            enhancement_layer: c.dv_el_present != 0,
        });
        // FFmpeg's AVColorPrimaries / AVColorTransferCharacteristic, which follow ITU-T H.273.
        let mut primaries = match c.primaries {
            9 => Primaries::Bt2020,
            11 | 12 => Primaries::DisplayP3,
            _ => Primaries::Bt709,
        };
        let mut transfer = match c.transfer {
            16 => SourceTransfer::Pq,
            18 => SourceTransfer::Hlg,
            _ => SourceTransfer::Sdr,
        };
        if dolby_vision.is_some() {
            // Whatever the base layer is tagged as, applying the RPU yields BT.2020 PQ.
            primaries = Primaries::Bt2020;
            transfer = SourceTransfer::Pq;
        }
        MediaInfo {
            width: c.width.max(0) as u32,
            height: c.height.max(0) as u32,
            pixel_aspect: if c.pixel_aspect > 0.0 {
                c.pixel_aspect
            } else {
                1.0
            },
            rotation: c.rotation.rem_euclid(360) as u32,
            bit_depth: c.bit_depth.max(0) as u32,
            fps: c.fps,
            duration: c.duration,
            codec: text(&c.codec),
            pixel_format: text(&c.pixel_format),
            hardware: c.hardware != 0,
            primaries,
            transfer,
            mastering_nits: (c.mastering_max > 0.0).then_some((c.mastering_min, c.mastering_max)),
            max_cll: (c.max_cll > 0.0).then_some(c.max_cll),
            max_fall: (c.max_fall > 0.0).then_some(c.max_fall),
            dolby_vision,
        }
    }

    /// The video as the output policy sees it.
    pub fn source(&self) -> policy::Source {
        policy::Source {
            primaries: self.primaries,
            transfer: self.transfer,
            peak_nits: self.max_cll.or(self.mastering_nits.map(|(_, max)| max)),
            dolby_vision: self.dolby_vision.is_some(),
        }
    }
}

/// One decoded picture, in system memory, with all its metadata.
pub struct Frame {
    ptr: NonNull<c_void>,
    /// Seconds from the start of the file.
    pub pts: f64,
    pub duration: f64,
    /// For an SDR picture shown as HDR: how far its white goes of the way from where it is
    /// to the most the display is given, 0.0 (left as it is) to 1.0. A share and not a peak,
    /// so that a picture already handed over follows a setting changed after it. Set by
    /// whoever hands the frame to [`Gpu::render`].
    pub expand_share: f32,
}

// SAFETY: an AVFrame is plain reference-counted data with no thread affinity.
unsafe impl Send for Frame {}

impl Frame {
    /// The same picture a second time: both are valid until dropped, neither is copied.
    pub fn share(&self) -> Option<Frame> {
        // SAFETY: the frame is alive; the copy is a new reference to the same buffers.
        let ptr = unsafe { ffi::bsv_frame_share(self.ptr.as_ptr()) };
        NonNull::new(ptr).map(|ptr| Frame {
            ptr,
            pts: self.pts,
            duration: self.duration,
            expand_share: self.expand_share,
        })
    }

    /// What the picture's light is like, from a sparse look at it: a few thousand of its
    /// points, so it costs nothing to ask of every frame. `None` for a picture whose levels
    /// cannot be read here (one still in a decoder's own memory).
    pub fn light(&self) -> Option<Light> {
        let mut out = ffi::bsv_light::default();
        // SAFETY: the frame is alive and only read; `out` is a valid out-pointer.
        let read = unsafe { ffi::bsv_frame_light(self.ptr.as_ptr(), &mut out) };
        (read == 1).then_some(Light {
            mean: out.mean,
            bright: out.bright,
            top: out.top,
        })
    }
}

/// The renderer's curve for SDR shown as HDR, in cd/m²: `nits` of a picture whose white is
/// `white`, with what lies above the signal level `knee` raised so that white becomes `peak`.
pub fn expand_nits(nits: f32, white: f32, knee: f32, peak: f32) -> f32 {
    // SAFETY: plain arithmetic.
    unsafe { ffi::bsv_expand_nits(nits, white, knee, peak) }
}

/// A way of making the frame that belongs between two neighbouring ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interpolation {
    /// The system's own (VideoToolbox on the Mac): quick, 8-bit pictures up to 1920x1080.
    System = 1,
    /// RIFE, a neural network run on the GPU.
    Neural = 2,
    /// No frames are made. The movement from each picture to the next is found (by the
    /// system on the Mac, by RIFE on Windows) and left with the picture, and the renderer draws from it the
    /// picture of whatever moment each refresh of the display falls on: see
    /// [`Interpolator::note`] and [`Gpu::set_motion`]. Pictures of any size and depth.
    Motion = 3,
}

impl Interpolation {
    /// Whether this program was built with the method at all.
    pub fn built(self) -> bool {
        // SAFETY: a plain question with no state behind it.
        unsafe { ffi::bsv_between_built(self as c_int) != 0 }
    }
}

/// The neural network's model, built into the program where the method is (see `rife/`).
#[cfg(bsv_rife)]
const RIFE: (&[u8], &[u8]) = (
    concat!(include_str!("../rife/rife-v4.6/flownet.param"), "\0").as_bytes(),
    include_bytes!("../rife/rife-v4.6/flownet.bin"),
);
#[cfg(not(bsv_rife))]
const RIFE: (&[u8], &[u8]) = (&[], &[]);

/// What came of asking for the frame between two others.
pub enum Between {
    Made(Frame),
    /// The two are of different shots: nothing belongs between them.
    Cut,
    /// Not a kind of picture this maker takes.
    Unsuited,
}

/// What came of showing a picture to the finder of movement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Noted {
    /// The movement from the picture before was found, and travels with this picture.
    Found,
    /// There is none to find: a first picture, another shot, or movement beyond following.
    Nothing,
    /// Not a kind of picture this maker reads.
    Unsuited,
}

/// Makes frames in between, for one size of picture. See `c/bsv.h`.
pub struct Interpolator {
    ptr: NonNull<ffi::bsv_between>,
}

// SAFETY: the maker is only ever used from the one thread that owns it.
unsafe impl Send for Interpolator {}

impl Interpolator {
    pub fn open(method: Interpolation, width: u32, height: u32) -> Result<Interpolator, Error> {
        let mut error = [0 as c_char; 256];
        let (param, model) = match method {
            Interpolation::Neural | Interpolation::Motion if !RIFE.1.is_empty() => {
                (RIFE.0.as_ptr() as *const c_char, RIFE.1)
            }
            _ => (std::ptr::null(), &[][..]),
        };
        // SAFETY: the error buffer outlives the call, and the model is there for good.
        let ptr = unsafe {
            ffi::bsv_between_open(
                method as c_int,
                width as c_int,
                height as c_int,
                param,
                model.as_ptr() as *const c_void,
                model.len(),
                error.as_mut_ptr(),
                error.len() as c_int,
            )
        };
        NonNull::new(ptr)
            .map(|ptr| Interpolator { ptr })
            .ok_or_else(|| Error(text(&error)))
    }

    /// The frame for the moment half-way from `a` to `b`, which follows it.
    pub fn between(&mut self, a: &Frame, b: &Frame) -> Result<Between, Error> {
        let mut made = std::ptr::null_mut();
        let (mut moved, mut relit) = (0.0, 0.0);
        // SAFETY: both frames are alive for the call, which only reads them.
        let result = unsafe {
            ffi::bsv_between_make(
                self.ptr.as_ptr(),
                a.ptr.as_ptr(),
                b.ptr.as_ptr(),
                &mut made,
                &mut moved,
                &mut relit,
            )
        };
        match (result, NonNull::new(made)) {
            (1, Some(ptr)) => Ok(Between::Made(Frame {
                ptr,
                pts: (a.pts + b.pts) / 2.0,
                duration: (b.pts - a.pts) / 2.0,
                expand_share: 0.0,
            })),
            (0, _) => Ok(Between::Cut),
            (-2, _) => Ok(Between::Unsuited),
            _ => Err(Error("the frame in between could not be made".into())),
        }
    }
}

impl Interpolator {
    /// For [`Interpolation::Motion`]: take the next picture of the video, in order and
    /// before it goes to a [`Gpu`]. `fresh` says it does not follow the picture given
    /// before (the first, or the one after a seek or a gap).
    pub fn note(&mut self, frame: &mut Frame, fresh: bool) -> Result<Noted, Error> {
        let mut astray = 0.0;
        // SAFETY: the frame is alive and ours alone for the call, which leaves a note on it.
        let result = unsafe {
            ffi::bsv_between_note(
                self.ptr.as_ptr(),
                frame.ptr.as_ptr(),
                fresh as c_int,
                &mut astray,
            )
        };
        match result {
            1 => Ok(Noted::Found),
            0 => Ok(Noted::Nothing),
            -2 => Ok(Noted::Unsuited),
            _ => Err(Error(
                "the movement between two pictures could not be found".into(),
            )),
        }
    }
}

impl Drop for Interpolator {
    fn drop(&mut self) {
        // SAFETY: we own the maker.
        unsafe { ffi::bsv_between_close(self.ptr.as_ptr()) };
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // SAFETY: we own the AVFrame until it is handed to a Gpu, which forgets the Frame.
        unsafe { ffi::bsv_frame_free(self.ptr.as_ptr()) };
    }
}

/// The sound track as declared by the file.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioInfo {
    pub codec: String,
    /// "DTS-HD MA", "Dolby TrueHD + Dolby Atmos"; empty for a plain codec.
    pub profile: String,
    /// "stereo", "5.1(side)".
    pub layout: String,
    pub language: String,
    pub sample_rate: u32,
    pub channels: u32,
}

/// A compressed packet on its way from the file to a decoder.
pub struct Packet {
    ptr: NonNull<c_void>,
    /// Seconds of content inside.
    pub duration: f64,
    /// Where it belongs, in seconds from the start of the file, when the file says.
    pub pts: Option<f64>,
}

// SAFETY: an AVPacket is plain reference-counted data with no thread affinity.
unsafe impl Send for Packet {}

impl Packet {
    /// The contents as they lie in the file: what a device that decodes the sound itself is
    /// handed.
    pub fn data(&self) -> &[u8] {
        let mut size: c_int = 0;
        // SAFETY: we own the packet; the bytes live as long as it does, which the borrow holds.
        unsafe {
            let data = ffi::bsv_packet_data(self.ptr.as_ptr(), &mut size);
            if data.is_null() || size <= 0 {
                &[]
            } else {
                std::slice::from_raw_parts(data, size as usize)
            }
        }
    }

    fn into_raw(self) -> *mut c_void {
        let ptr = self.ptr.as_ptr();
        std::mem::forget(self);
        ptr
    }
}

impl Drop for Packet {
    fn drop(&mut self) {
        // SAFETY: we own the AVPacket until it is handed to a decoder.
        unsafe { ffi::bsv_packet_free(self.ptr.as_ptr()) };
    }
}

/// What [`Source::read`] found next in the file.
pub enum Read {
    Video(Packet),
    Audio(Packet),
    Subtitle(Packet),
    /// Of the second subtitle track, shown at the same time.
    SecondSubtitle(Packet),
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    Audio,
    Subtitle,
}

/// A sound or subtitle stream the user can choose.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    /// The stream's number in the file: what the select methods take.
    pub index: i32,
    pub kind: TrackKind,
    pub codec: String,
    pub profile: String,
    pub language: String,
    pub title: String,
    /// Sound only: "stereo", "5.1(side)".
    pub layout: String,
    pub channels: u32,
    pub sample_rate: u32,
    pub is_default: bool,
    pub forced: bool,
    pub hearing_impaired: bool,
    /// Subtitles made of pictures (Blu-ray, DVD) rather than text.
    pub bitmap: bool,
}

/// A chapter of the file, in seconds on the player's timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct Chapter {
    pub start: f64,
    /// `None` when the file does not say where the chapter ends.
    pub end: Option<f64>,
    /// Empty when the chapter has no title.
    pub title: String,
}

/// The open file: hands out packets in the order they are stored.
pub struct Source {
    ptr: NonNull<ffi::bsv_source>,
    /// For a stream: what its reads ask while they wait. The C side keeps a pointer to it
    /// for as long as the source is open.
    _stop: Option<Box<Stop>>,
}

/// Answers whether a read that is waiting for the network should give up.
type Stop = Box<dyn Fn() -> bool + Send + Sync>;

extern "C" fn stop_trampoline(user: *mut c_void) -> c_int {
    // SAFETY: `user` is the `Stop` that `Source::open_stream` boxed, alive while the source is.
    let stop = unsafe { &*(user as *const Stop) };
    stop() as c_int
}

// SAFETY: the source is only ever used from the one thread that owns it.
unsafe impl Send for Source {}

impl Source {
    pub fn open(path: &str) -> Result<Source, Error> {
        let c_path =
            CString::new(path).map_err(|_| Error("the path contains a NUL byte".into()))?;
        let mut error = [0 as c_char; 256];
        // SAFETY: both buffers outlive the call.
        let ptr = unsafe {
            ffi::bsv_source_open(c_path.as_ptr(), error.as_mut_ptr(), error.len() as c_int)
        };
        NonNull::new(ptr)
            .map(|ptr| Source { ptr, _stop: None })
            .ok_or_else(|| Error(text(&error)))
    }

    /// Open a video that another program on this machine is still downloading, at the address
    /// it serves it from. This is the only way the engine makes a connection, and it takes
    /// nothing but an address already known to name this machine.
    ///
    /// A read of such a source waits for as long as the data takes to arrive. `stop` is asked
    /// meanwhile, from whichever thread is reading: once it answers `true`, opening, reading
    /// and seeking fail at once instead of waiting. When it answers `false` again the source
    /// can be used as before, beginning with a seek.
    pub fn open_stream(
        address: &impl Served,
        stop: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Result<Source, Error> {
        let c_url = CString::new(address.address())
            .map_err(|_| Error("the address contains a NUL byte".into()))?;
        let stop: Box<Stop> = Box::new(Box::new(stop));
        let mut error = [0 as c_char; 256];
        // SAFETY: the buffers outlive the call, and `stop` lives in the source it is given to
        // (or, when nothing is opened, to the end of this function, past the last call of it).
        let ptr = unsafe {
            ffi::bsv_source_open_stream(
                c_url.as_ptr(),
                Some(stop_trampoline),
                &*stop as *const Stop as *mut c_void,
                error.as_mut_ptr(),
                error.len() as c_int,
            )
        };
        NonNull::new(ptr)
            .map(|ptr| Source {
                ptr,
                _stop: Some(stop),
            })
            .ok_or_else(|| Error(text(&error)))
    }

    /// Open a subtitle file kept next to the video. Only its subtitles are read. One in a
    /// character set older than UTF-8 is read as what its letters show it to be in.
    pub fn open_sidecar(path: &str) -> Result<Source, Error> {
        let c_path =
            CString::new(path).map_err(|_| Error("the path contains a NUL byte".into()))?;
        let said = subtitle_text(path);
        let mut error = [0 as c_char; 256];
        // SAFETY: the buffers outlive the call, and the text is read during it only.
        let ptr = unsafe {
            ffi::bsv_source_open_sidecar(
                c_path.as_ptr(),
                said.as_ref()
                    .map_or(std::ptr::null(), |t| t.as_ptr().cast()),
                said.as_ref().map_or(0, |t| t.len() as c_int),
                error.as_mut_ptr(),
                error.len() as c_int,
            )
        };
        NonNull::new(ptr)
            .map(|ptr| Source { ptr, _stop: None })
            .ok_or_else(|| Error(text(&error)))
    }

    /// Open a sound file kept next to the video. Only its sound is read, and its times are
    /// taken as counting from the video's start.
    pub fn open_sound(path: &str) -> Result<Source, Error> {
        let c_path =
            CString::new(path).map_err(|_| Error("the path contains a NUL byte".into()))?;
        let mut error = [0 as c_char; 256];
        // SAFETY: both buffers outlive the call.
        let ptr = unsafe {
            ffi::bsv_source_open_sound(c_path.as_ptr(), error.as_mut_ptr(), error.len() as c_int)
        };
        NonNull::new(ptr)
            .map(|ptr| Source { ptr, _stop: None })
            .ok_or_else(|| Error(text(&error)))
    }

    /// A video's sound alone, to listen to beside playback: neither its picture nor its
    /// subtitles are read. Times are on the player's timeline. Also says how long the file is,
    /// in seconds (0 when it does not say).
    pub fn open_listening(path: &str) -> Result<(Source, f64), Error> {
        let c_path =
            CString::new(path).map_err(|_| Error("the path contains a NUL byte".into()))?;
        let mut error = [0 as c_char; 256];
        let mut duration = 0.0;
        // SAFETY: the buffers and the out-pointer outlive the call.
        let ptr = unsafe {
            ffi::bsv_source_open_listening(
                c_path.as_ptr(),
                &mut duration,
                error.as_mut_ptr(),
                error.len() as c_int,
            )
        };
        NonNull::new(ptr)
            .map(|ptr| (Source { ptr, _stop: None }, duration))
            .ok_or_else(|| Error(text(&error)))
    }

    pub fn has_video(&self) -> bool {
        // SAFETY: plain call on an owned source.
        unsafe { ffi::bsv_source_has_video(self.ptr.as_ptr()) != 0 }
    }

    /// The sound track that will be played, if the file has one this build can decode.
    pub fn audio_info(&self) -> Option<AudioInfo> {
        let mut c = ffi::bsv_audio_info::default();
        // SAFETY: `c` is a valid out-pointer.
        if unsafe { ffi::bsv_source_audio_info(self.ptr.as_ptr(), &mut c) } == 0 {
            return None;
        }
        Some(AudioInfo {
            codec: text(&c.codec),
            profile: text(&c.profile),
            layout: text(&c.layout),
            language: text(&c.language),
            sample_rate: c.sample_rate.max(0) as u32,
            channels: c.channels.max(0) as u32,
        })
    }

    /// Every sound and subtitle track this build can decode, in file order.
    pub fn tracks(&self) -> Vec<Track> {
        // SAFETY: plain calls on an owned source; `c` is a valid out-pointer.
        let count = unsafe { ffi::bsv_source_track_count(self.ptr.as_ptr()) };
        (0..count)
            .filter_map(|n| {
                let mut c: ffi::bsv_track = unsafe { std::mem::zeroed() };
                if unsafe { ffi::bsv_source_track(self.ptr.as_ptr(), n, &mut c) } == 0 {
                    return None;
                }
                Some(Track {
                    index: c.index,
                    kind: if c.kind == 2 {
                        TrackKind::Audio
                    } else {
                        TrackKind::Subtitle
                    },
                    codec: text(&c.codec),
                    profile: text(&c.profile),
                    language: text(&c.language),
                    title: text(&c.title),
                    layout: text(&c.layout),
                    channels: c.channels.max(0) as u32,
                    sample_rate: c.sample_rate.max(0) as u32,
                    is_default: c.is_default != 0,
                    forced: c.forced != 0,
                    hearing_impaired: c.hearing_impaired != 0,
                    bitmap: c.bitmap != 0,
                })
            })
            .collect()
    }

    /// The chapters as the file lists them, in its order.
    pub fn chapters(&self) -> Vec<Chapter> {
        // SAFETY: plain calls on an owned source; `c` is a valid out-pointer.
        let count = unsafe { ffi::bsv_source_chapter_count(self.ptr.as_ptr()) };
        (0..count)
            .filter_map(|n| {
                let mut c: ffi::bsv_chapter = unsafe { std::mem::zeroed() };
                if unsafe { ffi::bsv_source_chapter(self.ptr.as_ptr(), n, &mut c) } == 0 {
                    return None;
                }
                Some(Chapter {
                    start: c.start,
                    end: (c.end > c.start).then_some(c.end),
                    title: text(&c.title),
                })
            })
            .collect()
    }

    /// The sound track being read, if any.
    pub fn audio_index(&self) -> Option<i32> {
        // SAFETY: plain call on an owned source.
        let index = unsafe { ffi::bsv_source_audio_index(self.ptr.as_ptr()) };
        (index >= 0).then_some(index)
    }

    /// The subtitle track being read, if any.
    pub fn subtitle_index(&self) -> Option<i32> {
        // SAFETY: plain call on an owned source.
        let index = unsafe { ffi::bsv_source_subtitle_index(self.ptr.as_ptr()) };
        (index >= 0).then_some(index)
    }

    /// Read another sound track from now on. The sound decoder must be opened again.
    pub fn select_audio(&mut self, index: i32) -> Result<(), Error> {
        // SAFETY: plain call on an owned source.
        match unsafe { ffi::bsv_source_select_audio(self.ptr.as_ptr(), index) } {
            0 => Ok(()),
            _ => Err(Error(format!("stream {index} is not a sound track"))),
        }
    }

    /// Read no sound from this file from now on: the sound comes from a file beside it.
    pub fn no_audio(&mut self) {
        // SAFETY: plain call on an owned source.
        unsafe { ffi::bsv_source_select_audio(self.ptr.as_ptr(), -1) };
    }

    /// Read this subtitle track from now on, or none.
    pub fn select_subtitle(&mut self, index: Option<i32>) -> Result<(), Error> {
        // SAFETY: plain call on an owned source.
        match unsafe { ffi::bsv_source_select_subtitle(self.ptr.as_ptr(), index.unwrap_or(-1)) } {
            0 => Ok(()),
            _ => Err(Error("that stream is not a subtitle track".into())),
        }
    }

    /// Read this subtitle track as well, to be shown at the same time as the first; or none.
    pub fn select_second_subtitle(&mut self, index: Option<i32>) -> Result<(), Error> {
        // SAFETY: plain call on an owned source.
        match unsafe { ffi::bsv_source_select_subtitle2(self.ptr.as_ptr(), index.unwrap_or(-1)) } {
            0 => Ok(()),
            _ => Err(Error("that stream is not a subtitle track".into())),
        }
    }

    /// Fonts shipped inside the file, as (file name, contents).
    pub fn fonts(&self) -> Vec<(String, Vec<u8>)> {
        let mut fonts = Vec::new();
        loop {
            let mut name: *const c_char = std::ptr::null();
            let mut data: *const c_void = std::ptr::null();
            let mut len: c_int = 0;
            // SAFETY: all three are valid out-pointers; what they receive stays valid while
            // the source is open, and is copied before returning.
            let found = unsafe {
                ffi::bsv_source_font(
                    self.ptr.as_ptr(),
                    fonts.len() as c_int,
                    &mut name,
                    &mut data,
                    &mut len,
                )
            };
            if found == 0 || data.is_null() || len <= 0 {
                return fonts;
            }
            let name = unsafe { CStr::from_ptr(name) }
                .to_string_lossy()
                .into_owned();
            let bytes =
                unsafe { std::slice::from_raw_parts(data as *const u8, len as usize) }.to_vec();
            fonts.push((name, bytes));
        }
    }

    pub fn read(&mut self) -> Result<Read, Error> {
        let mut out = ffi::bsv_packet {
            avpacket: std::ptr::null_mut(),
            kind: 0,
            duration: 0.0,
            pts: f64::NAN,
        };
        // SAFETY: `out` is a valid out-pointer.
        match unsafe { ffi::bsv_source_read(self.ptr.as_ptr(), &mut out) } {
            1 => {
                let ptr = NonNull::new(out.avpacket)
                    .ok_or_else(|| Error("the file returned no packet".into()))?;
                let packet = Packet {
                    ptr,
                    duration: out.duration,
                    pts: (!out.pts.is_nan()).then_some(out.pts),
                };
                Ok(match out.kind {
                    1 => Read::Video(packet),
                    2 => Read::Audio(packet),
                    4 => Read::SecondSubtitle(packet),
                    _ => Read::Subtitle(packet),
                })
            }
            0 => Ok(Read::End),
            code => Err(Error(format!(
                "reading the file failed (FFmpeg error {code})"
            ))),
        }
    }

    /// Jump to the keyframe at or before `seconds`. Both decoders must be flushed afterwards.
    pub fn seek(&mut self, seconds: f64) -> Result<(), Error> {
        // SAFETY: plain call on an owned source.
        match unsafe { ffi::bsv_source_seek(self.ptr.as_ptr(), seconds) } {
            code if code >= 0 => Ok(()),
            code => Err(Error(format!("seeking failed (FFmpeg error {code})"))),
        }
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        // SAFETY: we own the source.
        unsafe { ffi::bsv_source_close(self.ptr.as_ptr()) };
    }
}

pub struct VideoDecoder {
    ptr: NonNull<ffi::bsv_video>,
}

// SAFETY: the decoder is only ever used from the one thread that owns it.
unsafe impl Send for VideoDecoder {}

impl VideoDecoder {
    /// A decoder for the source's video. It keeps no reference to the source.
    pub fn open(source: &Source, hardware: bool) -> Result<VideoDecoder, Error> {
        Self::open_with(source, hardware, std::ptr::null())
    }

    /// The same for pictures that `gpu` is to show. On Windows they are then decoded on the
    /// renderer's own graphics device and stay in its memory; elsewhere it is all the same.
    /// Neither keeps a reference to the other.
    pub fn open_for(source: &Source, hardware: bool, gpu: &Gpu) -> Result<VideoDecoder, Error> {
        Self::open_with(source, hardware, gpu.ptr.as_ptr())
    }

    fn open_with(
        source: &Source,
        hardware: bool,
        shown_by: *const ffi::bsv_gpu,
    ) -> Result<VideoDecoder, Error> {
        let mut error = [0 as c_char; 256];
        // SAFETY: the source and the gpu, if any, are alive for the call; the error buffer
        // outlives it.
        let ptr = unsafe {
            ffi::bsv_video_open(
                source.ptr.as_ptr(),
                hardware as c_int,
                shown_by,
                error.as_mut_ptr(),
                error.len() as c_int,
            )
        };
        NonNull::new(ptr)
            .map(|ptr| VideoDecoder { ptr })
            .ok_or_else(|| Error(text(&error)))
    }

    /// Stream properties. HDR metadata and `hardware` settle once the first frame is decoded.
    pub fn info(&self) -> MediaInfo {
        let mut c = ffi::bsv_media_info::default();
        // SAFETY: `c` is a valid out-pointer.
        unsafe { ffi::bsv_video_info(self.ptr.as_ptr(), &mut c) };
        MediaInfo::from_c(&c)
    }

    /// Whether the platform's video decoder is doing the decoding now. It can refuse a stretch
    /// of the stream part-way through a film; software then takes over without a break.
    pub fn is_hardware(&self) -> bool {
        // SAFETY: plain call on an owned decoder.
        unsafe { ffi::bsv_video_is_hardware(self.ptr.as_ptr()) != 0 }
    }

    /// How many packets the decoder has been sent and has not taken in yet, the end of the
    /// file counting as one. Above zero only where the decoder works in its own time (the
    /// device's own, on Android): it is then to be sent no more for now, and asked again with
    /// [`receive`](Self::receive) although that said it needed a packet.
    pub fn waiting(&self) -> usize {
        // SAFETY: plain call on an owned decoder.
        unsafe { ffi::bsv_video_waiting(self.ptr.as_ptr()).max(0) as usize }
    }

    /// Feed one packet, or `None` at the end of the file; then call [`receive`](Self::receive)
    /// until it stops returning frames.
    pub fn send(&mut self, packet: Option<Packet>) -> Result<(), Error> {
        let raw = packet.map_or(std::ptr::null_mut(), Packet::into_raw);
        // SAFETY: ownership of the packet moves to the decoder.
        match unsafe { ffi::bsv_video_send(self.ptr.as_ptr(), raw) } {
            code if code >= 0 => Ok(()),
            code => Err(Error(format!(
                "video decoding failed (FFmpeg error {code})"
            ))),
        }
    }

    /// The next frame in presentation order, if one is ready.
    pub fn receive(&mut self) -> Result<Decoded<Frame>, Error> {
        let mut out = ffi::bsv_frame::default();
        // SAFETY: `out` is a valid out-pointer.
        match unsafe { ffi::bsv_video_receive(self.ptr.as_ptr(), &mut out) } {
            1 => {
                let ptr = NonNull::new(out.avframe)
                    .ok_or_else(|| Error("decoder returned no frame".into()))?;
                Ok(Decoded::Some(Frame {
                    ptr,
                    pts: out.pts,
                    duration: out.duration,
                    expand_share: 0.0,
                }))
            }
            0 => Ok(Decoded::NeedsPacket),
            2 => Ok(Decoded::Finished),
            code => Err(Error(format!(
                "video decoding failed (FFmpeg error {code})"
            ))),
        }
    }

    /// After a seek to `seconds`: forget everything in flight.
    pub fn flush(&mut self, seconds: f64) {
        // SAFETY: plain call on an owned decoder.
        unsafe { ffi::bsv_video_flush(self.ptr.as_ptr(), seconds) };
    }
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        // SAFETY: we own the decoder.
        unsafe { ffi::bsv_video_close(self.ptr.as_ptr()) };
    }
}

/// What a decoder has after being fed.
pub enum Decoded<T> {
    Some(T),
    /// Nothing more until another packet is sent.
    NeedsPacket,
    /// The end of the file was sent and everything has come out.
    Finished,
}

/// A run of decoded sound, borrowed from the decoder until its next call.
pub struct Samples<'a> {
    /// Interleaved 32-bit float, in the rate and channel count the decoder was opened with.
    pub data: &'a [f32],
    /// Media time of the first sample, in seconds.
    pub pts: f64,
}

pub struct AudioDecoder {
    ptr: NonNull<ffi::bsv_audio>,
    channels: usize,
}

// SAFETY: the decoder is only ever used from the one thread that owns it.
unsafe impl Send for AudioDecoder {}

impl AudioDecoder {
    /// A decoder for the source's sound, converting to `rate` Hz and `channels` channels.
    pub fn open(source: &Source, rate: u32, channels: u16) -> Result<AudioDecoder, Error> {
        let mut error = [0 as c_char; 256];
        // SAFETY: the source is alive for the call; the error buffer outlives it.
        let ptr = unsafe {
            ffi::bsv_audio_open(
                source.ptr.as_ptr(),
                rate as c_int,
                channels as c_int,
                error.as_mut_ptr(),
                error.len() as c_int,
            )
        };
        NonNull::new(ptr)
            .map(|ptr| AudioDecoder {
                ptr,
                channels: channels as usize,
            })
            .ok_or_else(|| Error(text(&error)))
    }

    pub fn send(&mut self, packet: Option<Packet>) -> Result<(), Error> {
        let raw = packet.map_or(std::ptr::null_mut(), Packet::into_raw);
        // SAFETY: ownership of the packet moves to the decoder.
        match unsafe { ffi::bsv_audio_send(self.ptr.as_ptr(), raw) } {
            code if code >= 0 => Ok(()),
            code => Err(Error(format!(
                "sound decoding failed (FFmpeg error {code})"
            ))),
        }
    }

    pub fn receive(&mut self) -> Result<Decoded<Samples<'_>>, Error> {
        let mut samples: *const f32 = std::ptr::null();
        let mut frames: c_int = 0;
        let mut pts = 0.0;
        // SAFETY: all three are valid out-pointers.
        match unsafe {
            ffi::bsv_audio_receive(self.ptr.as_ptr(), &mut samples, &mut frames, &mut pts)
        } {
            1 => {
                let len = frames.max(0) as usize * self.channels;
                // SAFETY: the decoder owns `len` samples at this address until it is called
                // again, which the returned borrow of `self` prevents.
                let data = if len == 0 {
                    &[][..]
                } else {
                    unsafe { std::slice::from_raw_parts(samples, len) }
                };
                Ok(Decoded::Some(Samples { data, pts }))
            }
            0 => Ok(Decoded::NeedsPacket),
            2 => Ok(Decoded::Finished),
            code => Err(Error(format!(
                "sound decoding failed (FFmpeg error {code})"
            ))),
        }
    }

    /// After a seek: forget everything in flight.
    pub fn flush(&mut self) {
        // SAFETY: plain call on an owned decoder.
        unsafe { ffi::bsv_audio_flush(self.ptr.as_ptr()) };
    }

    /// Where channels are folded down (5.1 to stereo), put the centre, which carries the
    /// voices, in louder and the rest quieter. From the next sound decoded.
    pub fn set_clear_speech(&mut self, on: bool) {
        // SAFETY: plain call on an owned decoder.
        unsafe { ffi::bsv_audio_set_clear_speech(self.ptr.as_ptr(), on as c_int) };
    }
}

impl Drop for AudioDecoder {
    fn drop(&mut self) {
        // SAFETY: we own the decoder.
        unsafe { ffi::bsv_audio_close(self.ptr.as_ptr()) };
    }
}

// ---- Still pictures -------------------------------------------------------------------------

/// Pictures of a video taken apart from playback, with a reader of their own: the small ones
/// over the seek bar, and a frame saved whole. HDR comes out as SDR.
pub struct Still {
    ptr: NonNull<ffi::bsv_still>,
}

// SAFETY: used only by the thread that owns it.
unsafe impl Send for Still {}

impl Still {
    pub fn open(path: &str) -> Result<Still, Error> {
        let c_path =
            CString::new(path).map_err(|_| Error("the path contains a NUL byte".into()))?;
        let mut error = [0 as c_char; 256];
        // SAFETY: both buffers outlive the call.
        let ptr = unsafe {
            ffi::bsv_still_open(c_path.as_ptr(), error.as_mut_ptr(), error.len() as c_int)
        };
        NonNull::new(ptr)
            .map(|ptr| Still { ptr })
            .ok_or_else(|| Error(text(&error)))
    }

    /// What the file says of its picture, before any of it is decoded: its size and length,
    /// its colour, whether it is Dolby Vision.
    pub fn info(&self) -> MediaInfo {
        let mut c = ffi::bsv_media_info::default();
        // SAFETY: `c` is a valid out-pointer, and the reader is ours.
        unsafe { ffi::bsv_still_info(self.ptr.as_ptr(), &mut c) };
        MediaInfo::from_c(&c)
    }

    /// Write the picture at `seconds` to `path` as a PNG, `width` pixels wide (`None`: as large
    /// as it is shown). `exact`: the very picture on screen then; otherwise the keyframe
    /// before it, which is much quicker.
    pub fn save(
        &mut self,
        seconds: f64,
        width: Option<u32>,
        exact: bool,
        path: &std::path::Path,
    ) -> Result<(), Error> {
        let c_path = CString::new(path.to_string_lossy().as_bytes())
            .map_err(|_| Error("the path contains a NUL byte".into()))?;
        let mut error = [0 as c_char; 256];
        // SAFETY: both buffers outlive the call.
        let code = unsafe {
            ffi::bsv_still_save(
                self.ptr.as_ptr(),
                seconds,
                width.unwrap_or(0) as c_int,
                exact as c_int,
                c_path.as_ptr(),
                error.as_mut_ptr(),
                error.len() as c_int,
            )
        };
        if code == 0 {
            Ok(())
        } else {
            Err(Error(text(&error)))
        }
    }
}

impl Drop for Still {
    fn drop(&mut self) {
        // SAFETY: we own it.
        unsafe { ffi::bsv_still_close(self.ptr.as_ptr()) };
    }
}

// ---- Sound at another speed --------------------------------------------------------------

/// Makes sound faster or slower without changing its pitch, and at night evens out its loud
/// passages: interleaved samples in, the same kind out, `speed` times as fast. What comes out
/// lags what goes in by a few tens of milliseconds; [`Tempo::finish`] has the rest come out.
pub struct Tempo {
    ptr: NonNull<ffi::bsv_tempo>,
    channels: usize,
}

// SAFETY: used only by the thread that owns it.
unsafe impl Send for Tempo {}

impl Tempo {
    pub fn open(rate: u32, channels: u16, speed: f64, night: bool) -> Result<Tempo, Error> {
        let mut error = [0 as c_char; 256];
        // SAFETY: the error buffer outlives the call.
        let ptr = unsafe {
            ffi::bsv_tempo_open(
                rate as c_int,
                channels as c_int,
                speed,
                night as c_int,
                error.as_mut_ptr(),
                error.len() as c_int,
            )
        };
        NonNull::new(ptr)
            .map(|ptr| Tempo {
                ptr,
                channels: channels.max(1) as usize,
            })
            .ok_or_else(|| Error(text(&error)))
    }

    /// Put sound in. Whole frames only: the length is a multiple of the channel count.
    pub fn send(&mut self, samples: &[f32]) -> Result<(), Error> {
        let frames = (samples.len() / self.channels) as c_int;
        if frames == 0 {
            return Ok(());
        }
        // SAFETY: `samples` holds `frames` whole frames and outlives the call; they are copied.
        match unsafe { ffi::bsv_tempo_send(self.ptr.as_ptr(), samples.as_ptr(), frames) } {
            code if code >= 0 => Ok(()),
            code => Err(Error(format!(
                "the change of speed failed (FFmpeg error {code})"
            ))),
        }
    }

    /// No more sound will be put in: what is still inside comes out.
    pub fn finish(&mut self) {
        // SAFETY: zero frames says the end; the pointer is not read.
        unsafe { ffi::bsv_tempo_send(self.ptr.as_ptr(), std::ptr::null(), 0) };
    }

    /// The next piece of sound that is ready, if any.
    pub fn receive(&mut self) -> Option<&[f32]> {
        let mut samples: *const f32 = std::ptr::null();
        let mut frames: c_int = 0;
        // SAFETY: both are valid out-pointers.
        match unsafe { ffi::bsv_tempo_receive(self.ptr.as_ptr(), &mut samples, &mut frames) } {
            1 if frames > 0 && !samples.is_null() => {
                // SAFETY: the filter holds these samples until it is called again, which the
                // returned borrow of `self` prevents.
                Some(unsafe {
                    std::slice::from_raw_parts(samples, frames as usize * self.channels)
                })
            }
            _ => None,
        }
    }
}

impl Drop for Tempo {
    fn drop(&mut self) {
        // SAFETY: we own the filter.
        unsafe { ffi::bsv_tempo_close(self.ptr.as_ptr()) };
    }
}

// ---- Subtitles ------------------------------------------------------------------------------

/// What a subtitle track is made of, which decides how it is drawn.
#[derive(Clone, Debug, PartialEq)]
pub enum SubtitleKind {
    /// Text. `header` is the stream's own ASS styling; `None` for plain text formats, which
    /// get the renderer's built-in style.
    Text { header: Option<Vec<u8>> },
    /// Ready-made pictures (Blu-ray, DVD).
    Pictures,
}

/// The picture made brighter, more contrasted or more colourful, as the user chose: each
/// from -1 to 1, 0 as made.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Adjustment {
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
}

/// How subtitles are shown, as the user chose.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SubtitleStyle {
    /// Plain text (without styling of its own) in yellow rather than white...
    pub yellow: bool,
    /// ...and on a dark box rather than outlined.
    pub boxed: bool,
    /// How far above the bottom, as a share of the picture's height (0 to 0.5).
    pub height: f32,
    /// Text in the black bars below a picture narrower than the window's shape.
    pub in_bars: bool,
}

/// One decoded subtitle: lines of text or a set of pictures, with when to show them.
pub struct SubtitleEvent {
    ptr: NonNull<ffi::bsv_sub_event>,
}

// SAFETY: an event is plain owned data with no thread affinity.
unsafe impl Send for SubtitleEvent {}

#[cfg(test)]
impl SubtitleEvent {
    /// What the lines say, without the fields of an ASS event before the text.
    fn texts(&self) -> Vec<String> {
        // SAFETY: the event is alive for the calls, and each line is copied out of it.
        (0..)
            .map(|n| unsafe { ffi::bsv_sub_event_text(self.ptr.as_ptr(), n) })
            .take_while(|line| !line.is_null())
            .map(|line| unsafe { std::ffi::CStr::from_ptr(line) }.to_str().unwrap())
            .map(|line| line.splitn(9, ',').last().unwrap().to_owned())
            .collect()
    }
}

impl Drop for SubtitleEvent {
    fn drop(&mut self) {
        // SAFETY: we own the event until it is handed to a Gpu, which forgets this wrapper.
        unsafe { ffi::bsv_sub_event_free(self.ptr.as_ptr()) };
    }
}

pub struct SubtitleDecoder {
    ptr: NonNull<ffi::bsv_subdec>,
}

// SAFETY: the decoder is only ever used from the one thread that owns it.
unsafe impl Send for SubtitleDecoder {}

impl SubtitleDecoder {
    /// A decoder for the subtitle track the source has selected.
    pub fn open(source: &Source) -> Result<SubtitleDecoder, Error> {
        let mut error = [0 as c_char; 256];
        // SAFETY: the source is alive for the call; the error buffer outlives it.
        let ptr = unsafe {
            ffi::bsv_subdec_open(
                source.ptr.as_ptr(),
                error.as_mut_ptr(),
                error.len() as c_int,
            )
        };
        NonNull::new(ptr)
            .map(|ptr| SubtitleDecoder { ptr })
            .ok_or_else(|| Error(text(&error)))
    }

    /// A decoder for the source's second subtitle track.
    pub fn open_second(source: &Source) -> Result<SubtitleDecoder, Error> {
        let mut error = [0 as c_char; 256];
        // SAFETY: the source is alive for the call; the error buffer outlives it.
        let ptr = unsafe {
            ffi::bsv_subdec_open2(
                source.ptr.as_ptr(),
                error.as_mut_ptr(),
                error.len() as c_int,
            )
        };
        NonNull::new(ptr)
            .map(|ptr| SubtitleDecoder { ptr })
            .ok_or_else(|| Error(text(&error)))
    }

    pub fn kind(&self) -> SubtitleKind {
        // SAFETY: plain calls on an owned decoder; the header is copied before returning.
        unsafe {
            if ffi::bsv_subdec_is_bitmap(self.ptr.as_ptr()) != 0 {
                return SubtitleKind::Pictures;
            }
            let mut len: c_int = 0;
            let header = ffi::bsv_subdec_header(self.ptr.as_ptr(), &mut len);
            let header = (!header.is_null() && len > 0)
                .then(|| std::slice::from_raw_parts(header as *const u8, len as usize).to_vec());
            SubtitleKind::Text { header }
        }
    }

    /// Decode one packet. Many packets hold no event of their own.
    pub fn decode(&mut self, packet: Packet) -> Option<SubtitleEvent> {
        // SAFETY: ownership of the packet moves to the decoder.
        let event = unsafe { ffi::bsv_subdec_decode(self.ptr.as_ptr(), packet.into_raw()) };
        NonNull::new(event).map(|ptr| SubtitleEvent { ptr })
    }
}

impl Drop for SubtitleDecoder {
    fn drop(&mut self) {
        // SAFETY: we own the decoder.
        unsafe { ffi::bsv_subdec_close(self.ptr.as_ptr()) };
    }
}

// ---- Rendering ------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    Fast = 0,
    Balanced = 1,
    High = 2,
}

/// A neural network that doubles a picture smaller than the window before the renderer fits
/// it there, as shaders the renderer runs on the GPU (see `shaders/film`).
///
/// The network has the size and shape of ArtCNN's small one (C4F16), whose own weights the
/// player used until 2026-12-11 (`shaders/artcnn`); these weights are ours, trained on film
/// where ArtCNN's are trained on drawings (`scripts/upscale-train`). The large one (C4F32)
/// was tried on 2026-11-25: on an M4 Max it took four seconds to compile at every start and
/// three to four times as long for each picture, too long for 60 pictures a second at 1080p,
/// and the two could not be told apart on the pictures compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Upscaler {
    /// Trained on film frames made smaller by one scaler or another: as near to the master
    /// as it can tell.
    Faithful,
    /// Trained on the same frames after x264, x265 and SVT-AV1 went over them: also takes
    /// what an encoder left away.
    Restoring,
    /// NVIDIA's own network, in the driver of its cards (RTX Video Super Resolution): made for
    /// compressed video, and enlarges a picture to the window's size, not to twice its own.
    /// Not a shader of the renderer's. See [`rtx_offered`].
    Rtx,
}

/// What the driver did to the picture on screen of what it was asked to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Rtx {
    /// Not asked for, or nothing there for it to do.
    #[default]
    Idle,
    Done,
    /// The driver takes the request and leaves the picture as it was: another program's video
    /// has it, or it is switched off in NVIDIA's own settings. The player's own way is used.
    Refused,
}

impl Rtx {
    fn from_c(v: c_int) -> Rtx {
        match v {
            1 => Rtx::Done,
            2 => Rtx::Refused,
            _ => Rtx::Idle,
        }
    }
}

/// Which parts of RTX Video the graphics card and its driver have.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RtxOffered {
    pub super_resolution: bool,
    pub hdr: bool,
}

/// See [`RtxOffered`]. Finding out takes a graphics device of its own, so it is done once, away
/// from the caller: until it is known, a moment after the first call, the answer is "none".
pub fn rtx_offered() -> RtxOffered {
    #[cfg(windows)]
    {
        static FOUND: std::sync::OnceLock<RtxOffered> = std::sync::OnceLock::new();
        static ASKED: std::sync::Once = std::sync::Once::new();
        ASKED.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("rtx".into())
                .spawn(|| {
                    // SAFETY: a call of its own, that leaves nothing behind.
                    let has = unsafe { ffi::bsv_rtx_offered() };
                    let _ = FOUND.set(RtxOffered {
                        super_resolution: has & 1 != 0,
                        hdr: has & 2 != 0,
                    });
                });
        });
        FOUND.get().copied().unwrap_or_default()
    }
    #[cfg(not(windows))]
    RtxOffered::default()
}

/// Shaders given in place of the two built in ([`Upscaler::replace`]), and whether the
/// renderer has refused one of them.
static OWN_UPSCALERS: [std::sync::OnceLock<String>; 2] =
    [std::sync::OnceLock::new(), std::sync::OnceLock::new()];
static OWN_REFUSED: [std::sync::atomic::AtomicBool; 2] = [
    std::sync::atomic::AtomicBool::new(false),
    std::sync::atomic::AtomicBool::new(false),
];

impl Upscaler {
    /// The name a shader of one's own is kept under (`scripts/upscale-train` writes them);
    /// empty for the one that is no shader.
    pub const fn file(self) -> &'static str {
        match self {
            Upscaler::Faithful => "Film_C4F16.glsl",
            Upscaler::Restoring => "Film_C4F16_Restoring.glsl",
            Upscaler::Rtx => "",
        }
    }

    /// Use this shader in place of the one built in, for the rest of the program: weights
    /// somebody trained on films of their own, which cannot go into the repository. To be
    /// called before a renderer is made. `false`, and nothing changed, if one was given
    /// before or this is not such a shader's text.
    pub fn replace(self, shader: String) -> bool {
        if self == Upscaler::Rtx || shader.contains('\0') || !shader.contains("//!HOOK LUMA") {
            return false;
        }
        // Kept for the whole program, as the renderer is told its text is; with a zero after
        // it, as the built-in ones have.
        OWN_UPSCALERS[self as usize].set(shader + "\0").is_ok()
    }

    /// The shader given in place of the built-in one, unless the renderer refused it.
    fn own(self) -> Option<&'static str> {
        if self == Upscaler::Rtx {
            return None;
        }
        let refused = OWN_REFUSED[self as usize].load(std::sync::atomic::Ordering::Relaxed);
        OWN_UPSCALERS[self as usize]
            .get()
            .map(String::as_str)
            .filter(|_| !refused)
    }

    fn built_in(self) -> Option<&'static str> {
        Some(match self {
            Upscaler::Rtx => return None,
            // A zero after each: with messages at their fullest the renderer prints the text it
            // was given as far as the next zero, which without this lay well past its end.
            Upscaler::Faithful => {
                concat!(include_str!("../shaders/film/Film_C4F16.glsl"), "\0")
            }
            Upscaler::Restoring => {
                concat!(
                    include_str!("../shaders/film/Film_C4F16_Restoring.glsl"),
                    "\0"
                )
            }
        })
    }
}

/// What the frame queue gets when it asks for another frame.
pub enum Pull {
    Frame(Frame),
    /// Nothing decoded yet; ask again on the next render.
    Pending,
    /// The file has ended.
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderStatus {
    /// A frame was shown.
    Shown,
    /// Nothing to show yet.
    Waiting,
    /// The last frame of the file has been shown.
    Ended,
}

/// How light is encoded on a surface or in a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transfer {
    Sdr,
    Pq,
    Hlg,
}

/// What one render call saw and produced.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RenderStats {
    pub source_primaries: Option<Primaries>,
    pub source_transfer: Option<Transfer>,
    /// Mastering range of the frame, cd/m².
    pub source_nits: (f32, f32),
    pub source_max_cll: f32,
    /// Brightness of the current scene from dynamic metadata, 0 when there is none.
    pub scene_nits: f32,
    pub dolby_vision: bool,
    pub hdr10_plus: bool,
    /// A subtitle was drawn over this frame.
    pub subtitle_shown: bool,
    /// The frame is SDR shown as HDR, its white raised to this many cd/m² (0.0 for a frame
    /// that was left as it is).
    pub expanded: bool,
    pub expand_nits: f32,
    /// The picture on screen was enlarged by the upscaler: it was on, and the picture is
    /// enough smaller than the window for it to have something to do.
    pub upscaled: bool,
    /// What NVIDIA's driver made of the picture on screen: larger, and HDR.
    pub rtx_upscaled: Rtx,
    pub rtx_hdr: Rtx,
    /// The picture is made of two fields, and was made whole before it was shown.
    pub interlaced: bool,
    /// This call drew a picture, rather than showing again one drawn before.
    pub new_picture: bool,
    /// The picture drawn is of a moment between two of the video's own.
    pub between: bool,
    /// What this call's work took on the GPU, in milliseconds, as the GPU last timed it.
    pub gpu_ms: f32,
    /// The surface the system actually gave us.
    pub output_primaries: Option<Primaries>,
    pub output_transfer: Option<Transfer>,
    pub output_nits: (f32, f32),
    pub output_bits: u32,
    pub fps: f64,
    /// Nothing was shown because the first picture there is belongs to a later moment than
    /// the one asked for: that picture's time, in seconds.
    pub first_ahead: Option<f64>,
}

fn primaries_from_c(v: c_int) -> Option<Primaries> {
    match v {
        1 => Some(Primaries::Bt709),
        2 => Some(Primaries::DisplayP3),
        3 => Some(Primaries::Bt2020),
        _ => None,
    }
}

fn transfer_from_c(v: c_int) -> Option<Transfer> {
    match v {
        1 | 4 => Some(Transfer::Sdr),
        2 => Some(Transfer::Pq),
        3 => Some(Transfer::Hlg),
        _ => None,
    }
}

fn target_to_c(output: &Output) -> ffi::bsv_target {
    let primaries = |p: Primaries| match p {
        Primaries::Bt709 => 1,
        Primaries::DisplayP3 => 2,
        Primaries::Bt2020 => 3,
    };
    match output.signal {
        Signal::Sdr(p) => ffi::bsv_target {
            primaries: primaries(p),
            transfer: 1,
            max_nits: 0.0,
            min_nits: output.min_nits.unwrap_or(0.0),
            passthrough: 0,
            expand_knee: 0.0,
            expand_white: 0.0,
            expand_judge: None,
            expand_judge_user: std::ptr::null_mut(),
            rtx_nits: 0.0,
        },
        Signal::Hdr10 => ffi::bsv_target {
            primaries: 3,
            transfer: 2,
            max_nits: output.peak_nits,
            min_nits: output.min_nits.unwrap_or(0.0),
            passthrough: output.passthrough as c_int,
            expand_knee: output.expand.map_or(0.0, |e| e.knee),
            expand_white: output.expand.map_or(0.0, |e| e.white_nits),
            expand_judge: None,
            expand_judge_user: std::ptr::null_mut(),
            rtx_nits: output.rtx_nits.unwrap_or(0.0),
        },
    }
}

/// What [`Gpu::render`] asks of its caller where a picture's levels are only read as it is
/// drawn: the peak, cd/m², for a picture like this one, shown for so many seconds, the first
/// since a start or a seek or not.
pub type Judge<'a> = &'a mut dyn FnMut(&Light, f64, bool) -> f32;

extern "C" fn judge_trampoline(
    user: *mut c_void,
    light: *const ffi::bsv_light,
    seconds: f64,
    fresh: c_int,
) -> f32 {
    // SAFETY: `user` is the `&mut Judge` that `Gpu::render` passed for this call only, and
    // `light` is valid for the call.
    let (judge, light) = unsafe { (&mut *(user as *mut Judge), &*light) };
    let light = Light {
        mean: light.mean,
        bright: light.bright,
        top: light.top,
    };
    judge(&light, seconds, fresh != 0)
}

extern "C" fn pull_trampoline(user: *mut c_void, out: *mut ffi::bsv_frame) -> c_int {
    // SAFETY: `user` is the `&mut &mut dyn FnMut` that `Gpu::render` passed for this call only.
    let pull = unsafe { &mut *(user as *mut &mut dyn FnMut() -> Pull) };
    match pull() {
        Pull::Frame(frame) => {
            // SAFETY: `out` is valid; ownership of the AVFrame moves to the queue.
            unsafe {
                (*out).avframe = frame.ptr.as_ptr();
                (*out).pts = frame.pts;
                (*out).duration = frame.duration;
                (*out).expand_share = frame.expand_share;
            }
            std::mem::forget(frame);
            1
        }
        Pull::End => 0,
        Pull::Pending => 2,
    }
}

pub struct Gpu {
    ptr: NonNull<ffi::bsv_gpu>,
}

// SAFETY: the gpu is only ever used from the one thread that owns it.
unsafe impl Send for Gpu {}

impl Gpu {
    /// Render into a window by its handle (`HWND`), through Direct3D 11.
    ///
    /// # Safety
    /// `hwnd` must be a live window that outlives the returned `Gpu`.
    #[cfg(windows)]
    pub unsafe fn for_window(hwnd: *mut c_void) -> Result<Gpu, Error> {
        let mut error = [0 as c_char; 256];
        // SAFETY: upheld by the caller; the error buffer outlives the call.
        let ptr =
            unsafe { ffi::bsv_gpu_create_win32(hwnd, error.as_mut_ptr(), error.len() as c_int) };
        NonNull::new(ptr)
            .map(|ptr| Gpu { ptr })
            .ok_or_else(|| Error(text(&error)))
    }

    /// Render into a swapchain that belongs to no window, for an application that composes
    /// its own (WinUI). Returns the gpu and the swapchain (an `IDXGISwapChain1*`) for the
    /// application to put into one of its panels; the gpu owns it.
    #[cfg(windows)]
    pub fn for_composition(width: u32, height: u32) -> Result<(Gpu, *mut c_void), Error> {
        let mut error = [0 as c_char; 256];
        let mut swapchain = std::ptr::null_mut();
        // SAFETY: both out-pointers are valid for the call.
        let ptr = unsafe {
            ffi::bsv_gpu_create_composition(
                width as c_int,
                height as c_int,
                &mut swapchain,
                error.as_mut_ptr(),
                error.len() as c_int,
            )
        };
        NonNull::new(ptr)
            .map(|ptr| (Gpu { ptr }, swapchain))
            .ok_or_else(|| Error(text(&error)))
    }

    /// How many pixels one unit of the application's panel is (its display scaling).
    #[cfg(windows)]
    pub fn set_scale(&mut self, scale: f32) {
        // SAFETY: plain call on an owned gpu.
        unsafe { ffi::bsv_gpu_set_scale(self.ptr.as_ptr(), scale) };
    }

    /// Android: show the pictures of the device's own decoder in `video` and draw subtitles
    /// into `overlay`, a see-through window above it (null for none). Both are
    /// `ANativeWindow*`. Create this before opening a video decoder, which draws into `video`.
    ///
    /// # Safety
    /// Both windows must be live; the gpu takes references of its own, so they need not
    /// outlive it.
    #[cfg(target_os = "android")]
    pub unsafe fn for_android_windows(
        video: *mut c_void,
        overlay: *mut c_void,
    ) -> Result<Gpu, Error> {
        fonts::hand_over();
        let mut error = [0 as c_char; 256];
        // SAFETY: upheld by the caller; the error buffer outlives the call.
        let ptr = unsafe {
            ffi::bsv_gpu_create_android(video, overlay, error.as_mut_ptr(), error.len() as c_int)
        };
        NonNull::new(ptr)
            .map(|ptr| Gpu { ptr })
            .ok_or_else(|| Error(text(&error)))
    }

    /// Android: how fast the film runs against the clock, 1 as made.
    #[cfg(target_os = "android")]
    pub fn set_speed(&mut self, speed: f64) {
        // SAFETY: plain call on an owned gpu.
        unsafe { ffi::bsv_gpu_set_speed(self.ptr.as_ptr(), speed) };
    }

    /// Render into a `CAMetalLayer`.
    ///
    /// # Safety
    /// `layer` must point to a live `CAMetalLayer` that outlives the returned `Gpu`.
    #[cfg(target_os = "macos")]
    pub unsafe fn for_metal_layer(layer: *mut c_void) -> Result<Gpu, Error> {
        let mut error = [0 as c_char; 256];
        // SAFETY: upheld by the caller; the error buffer outlives the call.
        let ptr =
            unsafe { ffi::bsv_gpu_create_metal(layer, error.as_mut_ptr(), error.len() as c_int) };
        NonNull::new(ptr)
            .map(|ptr| Gpu { ptr })
            .ok_or_else(|| Error(text(&error)))
    }

    /// The window's size in physical pixels changed.
    pub fn resize(&mut self, width: u32, height: u32) {
        // SAFETY: plain call on an owned gpu.
        unsafe { ffi::bsv_gpu_resize(self.ptr.as_ptr(), width as c_int, height as c_int) };
    }

    /// Choose a rendering preset, then apply libplacebo options on top ("key=value,key=value").
    pub fn set_options(&mut self, quality: Quality, options: &str) -> Result<(), Error> {
        let c_options =
            CString::new(options).map_err(|_| Error("options contain a NUL byte".into()))?;
        // SAFETY: the string outlives the call.
        match unsafe {
            ffi::bsv_gpu_set_options(self.ptr.as_ptr(), quality as c_int, c_options.as_ptr())
        } {
            0 => Ok(()),
            _ => Err(Error(format!(
                "the renderer does not accept the options \"{options}\""
            ))),
        }
    }

    /// Double pictures smaller than the window with a neural network, or (`None`) leave all
    /// scaling to the renderer's own filter. Takes effect from the next picture drawn.
    ///
    /// A shader given in place of the built-in one ([`Upscaler::replace`]) that the renderer
    /// cannot make out is given up for the rest of the program: the built-in one is set, and
    /// the error says so. One it makes out and the GPU then cannot build is found out only
    /// when a picture is drawn, and ends as any shader does that fails there: the renderer
    /// says so once and scales with its own filter.
    pub fn set_upscaler(&mut self, upscaler: Option<Upscaler>) -> Result<(), Error> {
        let rtx = upscaler == Some(Upscaler::Rtx);
        #[cfg(windows)]
        // SAFETY: plain call on an owned gpu.
        let rtx_there =
            unsafe { ffi::bsv_gpu_set_rtx_upscaling(self.ptr.as_ptr(), rtx as c_int) } == 0;
        #[cfg(not(windows))]
        let rtx_there = !rtx;
        let own = upscaler.and_then(Upscaler::own);
        if self.put_upscaler(own.or(upscaler.and_then(Upscaler::built_in))) {
            return match rtx_there {
                true => Ok(()),
                false => Err(Error(
                    "this graphics card or its driver has no RTX Video Super Resolution: pictures are scaled the usual way"
                        .into(),
                )),
            };
        }
        let Some(upscaler) = upscaler.filter(|_| own.is_some()) else {
            return Err(Error("the upscaling shader cannot be read".into()));
        };
        OWN_REFUSED[upscaler as usize].store(true, std::sync::atomic::Ordering::Relaxed);
        if self.put_upscaler(upscaler.built_in()) {
            return Err(Error(format!(
                "the renderer cannot read the upscaling shader given in place of {}: the one built in is used",
                upscaler.file()
            )));
        }
        Err(Error("the upscaling shader cannot be read".into()))
    }

    /// Hand the renderer a shader (text with a zero after it), or none. Whether it took it.
    fn put_upscaler(&mut self, shader: Option<&'static str>) -> bool {
        // The length is the shader's own, without the zero that follows it.
        let (text, len) = shader.map_or((std::ptr::null(), 0), |s| (s.as_ptr(), s.len() - 1));
        // SAFETY: the text lives for the whole program; the call reads `len` bytes of it.
        unsafe { ffi::bsv_gpu_set_upscaler(self.ptr.as_ptr(), text as *const c_char, len) == 0 }
    }

    /// Take shaders compiled in an earlier run (what [`compiled`](Self::compiled) gave then),
    /// so that they are not compiled again. Call before the first picture. Data that is not
    /// such a cache, or is another version's, is left aside.
    pub fn recall_compiled(&mut self, data: &[u8]) {
        // SAFETY: the buffer outlives the call, which copies what it takes.
        unsafe {
            ffi::bsv_gpu_cache_load(
                self.ptr.as_ptr(),
                data.as_ptr() as *const c_void,
                data.len(),
            )
        };
    }

    /// A mark that changes whenever a shader is compiled that was not known before.
    pub fn compiled_mark(&self) -> u64 {
        // SAFETY: plain call on an owned gpu.
        unsafe { ffi::bsv_gpu_cache_signature(self.ptr.as_ptr()) }
    }

    /// Every shader compiled so far, for keeping in a file until the next run.
    pub fn compiled(&self) -> Vec<u8> {
        // SAFETY: the first call writes nothing; the second writes at most `data.len()` bytes.
        unsafe {
            let size = ffi::bsv_gpu_cache_save(self.ptr.as_ptr(), std::ptr::null_mut(), 0);
            let mut data = vec![0u8; size];
            let written =
                ffi::bsv_gpu_cache_save(self.ptr.as_ptr(), data.as_mut_ptr() as *mut c_void, size);
            data.truncate(written.min(size));
            data
        }
    }

    /// Make a font from inside the file available to styled subtitles. Call before
    /// [`begin_subtitles`](Self::begin_subtitles).
    pub fn add_font(&mut self, name: &str, data: &[u8]) {
        let Ok(c_name) = CString::new(name) else {
            return;
        };
        // SAFETY: both buffers outlive the call, which copies them.
        unsafe {
            ffi::bsv_gpu_subs_add_font(
                self.ptr.as_ptr(),
                c_name.as_ptr(),
                data.as_ptr() as *const c_void,
                data.len() as c_int,
            )
        };
    }

    /// Start showing a subtitle track of this kind, or none. `track` is what the file says of
    /// it: its language decides how some letters are drawn. `video_size` is the picture's size
    /// in the file, which subtitle styles are scaled against.
    pub fn begin_subtitles(
        &mut self,
        kind: Option<&SubtitleKind>,
        track: Option<&Track>,
        video_size: (u32, u32),
    ) {
        let (code, header): (c_int, Option<&[u8]>) = match kind {
            None => (0, None),
            Some(SubtitleKind::Text { header }) => (1, header.as_deref()),
            Some(SubtitleKind::Pictures) => (2, None),
        };
        let letters = track.map_or(c"", |t| fonts::letters(&t.language, &t.title));
        // SAFETY: the header and the language outlive the call, which copies them.
        unsafe {
            ffi::bsv_gpu_subs_begin(
                self.ptr.as_ptr(),
                code,
                header.map_or(std::ptr::null(), |h| h.as_ptr() as *const c_char),
                header.map_or(0, |h| h.len() as c_int),
                letters.as_ptr(),
                video_size.0 as c_int,
                video_size.1 as c_int,
            )
        };
    }

    /// How subtitles look: `scale` is the text size (1.0 as styled), `nits` how bright their
    /// white is in cd/m² (0.0 for the usual SDR white).
    pub fn set_subtitle_look(&mut self, scale: f32, nits: f32) {
        // SAFETY: plain call on an owned gpu.
        unsafe { ffi::bsv_gpu_subs_set_look(self.ptr.as_ptr(), scale, nits) };
    }

    pub fn set_subtitle_style(&mut self, style: SubtitleStyle) {
        // SAFETY: plain call on an owned gpu.
        unsafe {
            ffi::bsv_gpu_subs_set_style(
                self.ptr.as_ptr(),
                style.yellow as c_int,
                style.boxed as c_int,
                style.height,
                style.in_bars as c_int,
            )
        };
    }

    /// Brighten, add contrast or colour to the picture, or take them away.
    pub fn set_adjustment(&mut self, adjustment: Adjustment) {
        // At the ends of the controls: a quarter of the way to white or black, half again
        // as much contrast or half as much, colour doubled or gone.
        let a = adjustment;
        // SAFETY: plain call on an owned gpu.
        unsafe {
            ffi::bsv_gpu_set_adjustment(
                self.ptr.as_ptr(),
                a.brightness.clamp(-1.0, 1.0) * 0.25,
                1.0 + a.contrast.clamp(-1.0, 1.0) * 0.5,
                1.0 + a.saturation.clamp(-1.0, 1.0),
            )
        };
    }

    /// Keep subtitles clear of this many pixels at the bottom of the window.
    pub fn set_subtitle_lift(&mut self, pixels: f32) {
        // SAFETY: plain call on an owned gpu.
        unsafe { ffi::bsv_gpu_subs_set_lift(self.ptr.as_ptr(), pixels) };
    }

    /// Show each subtitle this many seconds after the moment it is timed for (negative: before).
    pub fn set_subtitle_delay(&mut self, seconds: f64) {
        // SAFETY: plain call on an owned gpu.
        unsafe { ffi::bsv_gpu_subs_set_delay(self.ptr.as_ptr(), seconds) };
    }

    /// After a seek: forget the subtitle events received so far.
    pub fn clear_subtitles(&mut self) {
        // SAFETY: plain call on an owned gpu.
        unsafe { ffi::bsv_gpu_subs_clear(self.ptr.as_ptr()) };
    }

    /// Show a second track of subtitles at the top: text only, so a track of pictures (or
    /// `None`) puts it away.
    pub fn begin_second_subtitles(
        &mut self,
        kind: Option<&SubtitleKind>,
        track: Option<&Track>,
        video_size: (u32, u32),
    ) {
        let (on, header): (c_int, Option<&[u8]>) = match kind {
            Some(SubtitleKind::Text { header }) => (1, header.as_deref()),
            _ => (0, None),
        };
        let letters = track.map_or(c"", |t| fonts::letters(&t.language, &t.title));
        // SAFETY: the header and the language outlive the call, which copies them.
        unsafe {
            ffi::bsv_gpu_subs2_begin(
                self.ptr.as_ptr(),
                on,
                header.map_or(std::ptr::null(), |h| h.as_ptr() as *const c_char),
                header.map_or(0, |h| h.len() as c_int),
                letters.as_ptr(),
                video_size.0 as c_int,
                video_size.1 as c_int,
            )
        };
    }

    pub fn clear_second_subtitles(&mut self) {
        // SAFETY: plain call on an owned gpu.
        unsafe { ffi::bsv_gpu_subs2_clear(self.ptr.as_ptr()) };
    }

    pub fn push_second_subtitle(&mut self, event: SubtitleEvent) {
        // SAFETY: ownership of the event moves to the gpu.
        unsafe { ffi::bsv_gpu_subs2_push(self.ptr.as_ptr(), event.ptr.as_ptr()) };
        std::mem::forget(event);
    }

    /// Queue a subtitle for showing at its time.
    pub fn push_subtitle(&mut self, event: SubtitleEvent) {
        // SAFETY: ownership of the event moves to the gpu.
        unsafe { ffi::bsv_gpu_subs_push(self.ptr.as_ptr(), event.ptr.as_ptr()) };
        std::mem::forget(event);
    }

    /// Apply a frame's Dolby Vision RPU (the default), or leave it aside and show the base
    /// layer as the plain signal it also is. Holds for frames taken from now on.
    /// How the picture is placed in the window. `shape`: width over height to show it at, or
    /// `None` for its own. `cut`: a shape to cut it down to (2.39 takes away the bars above
    /// and below a scope film kept in 16:9). `fill`: fill the window, cutting what does not fit.
    pub fn set_picture(&mut self, shape: Option<f64>, cut: Option<f64>, fill: bool) {
        // SAFETY: plain call on an owned gpu.
        unsafe {
            ffi::bsv_gpu_set_picture(
                self.ptr.as_ptr(),
                shape.unwrap_or(0.0),
                cut.unwrap_or(0.0),
                fill as c_int,
            )
        };
    }

    /// Draw, for a refresh of the display that falls between two pictures, the picture of
    /// that moment, where the pictures carry the movement between them
    /// ([`Interpolator::note`]). `curve` says, at even steps of the way from one picture to
    /// the next (first 0, last 1), how far along that way the picture drawn is; empty for
    /// exactly as far as time has passed.
    pub fn set_motion(&mut self, on: bool, curve: &[f32]) {
        // SAFETY: plain call on an owned gpu; the curve is copied during it.
        unsafe {
            ffi::bsv_gpu_set_motion(
                self.ptr.as_ptr(),
                on as c_int,
                if curve.len() >= 2 {
                    curve.as_ptr()
                } else {
                    std::ptr::null()
                },
                curve.len() as c_int,
            )
        };
    }

    /// Whether this renderer can draw the pictures between two at all.
    pub fn motion_draws(&self) -> bool {
        // SAFETY: plain question of an owned gpu.
        unsafe { ffi::bsv_gpu_motion_draws(self.ptr.as_ptr()) != 0 }
    }

    /// Where the pictures between two are drawn ([`Gpu::set_motion`]): one anew at every
    /// `every`-th refresh of the display only, standing for the ones between. For a
    /// graphics card that has no time for one at each; 1 as it begins.
    pub fn set_motion_every(&mut self, every: u32) {
        // SAFETY: plain call on an owned gpu.
        unsafe { ffi::bsv_gpu_set_motion_every(self.ptr.as_ptr(), every.max(1) as c_int) };
    }

    pub fn set_dolby_vision(&mut self, apply: bool) {
        // SAFETY: plain call on an owned gpu.
        unsafe { ffi::bsv_gpu_set_dolby_vision(self.ptr.as_ptr(), apply as c_int) };
    }

    /// Pace whole-frame repeats by the screen. Screen zero restores normal swapchain pacing.
    #[cfg(target_os = "macos")]
    pub fn wait_refresh(&mut self, screen: u32, hz: f64, redraw: bool) -> bool {
        // SAFETY: the render thread exclusively owns this GPU and its display link.
        unsafe { ffi::bsv_gpu_wait_refresh(self.ptr.as_ptr(), screen, hz, redraw as c_int) != 0 }
    }

    /// How many refreshes of the display a picture waits in line between being drawn and
    /// being shown.
    pub fn frames_in_line(&self) -> u32 {
        // SAFETY: plain call on an owned gpu.
        unsafe { ffi::bsv_gpu_frames_in_line(self.ptr.as_ptr()) }.max(0) as u32
    }

    /// Forget every queued frame: after a seek, or before another file.
    pub fn reset(&mut self) {
        // SAFETY: plain call on an owned gpu.
        unsafe { ffi::bsv_gpu_reset(self.ptr.as_ptr()) };
    }

    /// Show the picture for time `pts` and wait for the display's next refresh.
    ///
    /// `pull` is called, possibly several times, whenever the queue wants more frames.
    /// `judge` is asked for the peak of each SDR picture raised to HDR where that cannot be
    /// settled as the frame is pulled (Android: see [`Frame::light`]); elsewhere it is not
    /// called.
    pub fn render(
        &mut self,
        pts: f64,
        vsync: f64,
        output: &Output,
        mut pull: &mut dyn FnMut() -> Pull,
        mut judge: Judge,
    ) -> Result<(RenderStatus, RenderStats), Error> {
        let mut target = target_to_c(output);
        target.expand_judge = Some(judge_trampoline);
        target.expand_judge_user = &mut judge as *mut Judge as *mut c_void;
        let mut c = ffi::bsv_render_stats::default();
        let user = &mut pull as *mut &mut dyn FnMut() -> Pull as *mut c_void;
        // SAFETY: every pointer is valid for the duration of the call, and `pull` is only
        // invoked inside it.
        let status = unsafe {
            ffi::bsv_gpu_render(
                self.ptr.as_ptr(),
                pts,
                vsync,
                &target,
                Some(pull_trampoline),
                user,
                &mut c,
            )
        };
        let stats = RenderStats {
            source_primaries: primaries_from_c(c.src_primaries),
            source_transfer: transfer_from_c(c.src_transfer),
            source_nits: (c.src_min_nits, c.src_max_nits),
            source_max_cll: c.src_max_cll,
            scene_nits: c.src_scene_max_nits,
            dolby_vision: c.src_dolby_vision != 0,
            hdr10_plus: c.src_hdr10_plus != 0,
            subtitle_shown: c.subtitle_shown != 0,
            expanded: c.expanded != 0,
            expand_nits: c.expand_nits,
            upscaled: c.upscaled != 0,
            rtx_upscaled: Rtx::from_c(c.rtx_upscaled),
            rtx_hdr: Rtx::from_c(c.rtx_hdr),
            interlaced: c.interlaced != 0,
            new_picture: c.new_picture != 0,
            between: c.between != 0,
            gpu_ms: c.gpu_ms,
            output_primaries: primaries_from_c(c.out_primaries),
            output_transfer: transfer_from_c(c.out_transfer),
            output_nits: (c.out_min_nits, c.out_max_nits),
            output_bits: c.out_bits.max(0) as u32,
            fps: c.fps,
            first_ahead: (c.first_ahead > 0.0).then_some(c.first_ahead),
        };
        match status {
            0 => Ok((RenderStatus::Shown, stats)),
            1 => Ok((RenderStatus::Waiting, stats)),
            2 => Ok((RenderStatus::Ended, stats)),
            _ => Err(Error("rendering failed".into())),
        }
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        // SAFETY: we own the gpu.
        unsafe { ffi::bsv_gpu_destroy(self.ptr.as_ptr()) };
    }
}

/// Android: whether the display takes Dolby Vision, as the system reports it. Without it a
/// Dolby Vision file is decoded as the plain layer underneath (HDR10, for most). Holds for
/// video decoders opened afterwards.
/// Android: SDR is to be shown as HDR with its highlights raised. Holds for video decoders
/// opened afterwards: such a video's pictures are drawn by the engine, not by the decoder.
#[cfg(target_os = "android")]
pub fn set_raise(raise: bool) {
    // SAFETY: sets a flag behind a lock.
    unsafe { ffi::bsv_android_set_raise(raise as c_int) };
}

/// Android: whether this device can show SDR as HDR at all. No longer, either, once drawing
/// has failed in the middle of a film: a film opened for it is then to be opened again.
#[cfg(target_os = "android")]
pub fn can_raise() -> bool {
    // SAFETY: asks the system what it can do, once, and reads a flag.
    unsafe { ffi::bsv_android_can_raise() != 0 }
}

/// The curve as the table a shader is given: see `bsv_expand_gains`.
pub fn expand_gains(gains: &mut [f32], white: f32, knee: f32, peak: f32) {
    // SAFETY: the table is ours for the call, and as long as it says.
    unsafe { ffi::bsv_expand_gains(gains.as_mut_ptr(), gains.len() as c_int, white, knee, peak) }
}

#[cfg(target_os = "android")]
pub fn set_display_dolby_vision(shown: bool) {
    // SAFETY: sets a flag behind a lock.
    unsafe { ffi::bsv_android_set_display(shown as c_int) };
}

#[cfg(test)]
#[cfg(not(target_os = "android"))]
mod seek_tests {
    use super::{Decoded, Read, Source, VideoDecoder};

    /// Three seconds of HEVC at 24 pictures a second, a keyframe every second, cut the way
    /// x265 cuts by default: the groups of pictures are open, so the four pictures shown
    /// before a keyframe lie after it in the file and lean on it.
    const OPEN_GROUPS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/open-gop.mp4");

    /// The first picture that comes out after a seek to `target`, decoded in software.
    fn first_picture(source: &mut Source, decoder: &mut VideoDecoder, target: f64) -> (f64, f64) {
        source.seek(target).unwrap();
        decoder.flush(target);
        loop {
            match source.read().unwrap() {
                Read::Video(packet) => decoder.send(Some(packet)).unwrap(),
                Read::End => decoder.send(None).unwrap(),
                _ => continue,
            }
            match decoder.receive().unwrap() {
                Decoded::Some(frame) => return (frame.pts, frame.duration),
                Decoded::NeedsPacket => {}
                Decoded::Finished => panic!("no picture after a seek to {target}"),
            }
        }
    }

    /// A seek to one of the pictures shown just before a keyframe used to land on that
    /// keyframe, which is shown after them: the demuxer goes by the order in the file. The
    /// decoder cannot make those pictures starting there and leaves them out, so the first
    /// picture to come out lay after the place asked for, and a player that waits for the
    /// picture of that place waited for ever. Wherever in the film a seek goes, the picture
    /// on screen at that moment is the first to come out.
    #[test]
    fn a_seek_brings_the_picture_of_the_place_asked_for() {
        let mut source = Source::open(OPEN_GROUPS).unwrap();
        let mut decoder = VideoDecoder::open(&source, false).unwrap();
        // Every picture from before the second keyframe to after the third, asked for a
        // third of the way through its time on screen; then the same going backwards, as
        // stepping back picture by picture does.
        let forwards: Vec<f64> = (12..60).map(|n| (n as f64 + 0.33) / 24.0).collect();
        let backwards = forwards.iter().rev().copied();
        for target in forwards.iter().copied().chain(backwards) {
            let (pts, duration) = first_picture(&mut source, &mut decoder, target);
            assert!(
                pts <= target && target < pts + duration,
                "a seek to {target:.4} s brought the picture of {pts:.4} s"
            );
        }
    }

    /// Two seconds of HEVC with two subtitle tracks whose first lines, at the very start, lie
    /// in the file before the first picture.
    const SUBTITLES_FIRST: &str =
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/subtitle-first.mp4");

    /// Where the next line of the first subtitle track read lies.
    fn next_line(source: &mut Source) -> Option<f64> {
        loop {
            match source.read().unwrap() {
                Read::Subtitle(packet) => return packet.pts,
                Read::End => panic!("no subtitle line was read"),
                _ => continue,
            }
        }
    }

    /// Looking at where a seek landed means reading on to the first picture. A track chosen
    /// after the seek is owed everything from the place the caller has read to, as when
    /// nothing is read ahead: whether it is chosen before the first read (the look is that
    /// read's, not the seek's) or while packets the look read are still kept (they are kept
    /// of every track, not of the ones played then).
    #[test]
    fn a_track_chosen_after_a_seek_is_read_from_the_place_read_to() {
        let mut source = Source::open(SUBTITLES_FIRST).unwrap();
        let tracks: Vec<i32> = source
            .tracks()
            .iter()
            .filter(|t| t.kind == super::TrackKind::Subtitle)
            .map(|t| t.index)
            .collect();
        assert_eq!(tracks.len(), 2);

        source.select_subtitle(None).unwrap();
        source.seek(0.0).unwrap();
        source.select_subtitle(Some(tracks[0])).unwrap();
        assert_eq!(
            next_line(&mut source),
            Some(0.0),
            "chosen before the first read: the line at the start"
        );

        // That line was the first packet in the file; the other track's lies after it.
        source.select_subtitle(Some(tracks[1])).unwrap();
        assert_eq!(
            next_line(&mut source),
            Some(0.0),
            "chosen after the first read: the line at the start"
        );
    }

    /// Six seconds of HEVC in a Matroska file, a keyframe every second and a new cluster at
    /// least as often, with two subtitle tracks. The first has a line from 0.5 s to 5.5 s,
    /// one from 0.95 s to 5.2 s that lies in the file after the keyframe at 1 s, two that
    /// begin together at 1.2 s (one over at 1.7 s, one at 5.0 s), and one from 4.5 s to
    /// 5.0 s. The second has one line, from 0.8 s to 5.8 s.
    const LONG_LINES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/long-line.mkv");

    /// Where the lines of the two tracks lie, to the millisecond, that are read up to the
    /// first picture after a seek, and then to the end of the file.
    fn lines_after_seek(source: &mut Source, to: f64) -> [(Vec<f64>, Vec<f64>); 2] {
        source.seek(to).unwrap();
        let mut lines = [(Vec::new(), Vec::new()), (Vec::new(), Vec::new())];
        let mut part = 0;
        let at = |packet: &super::Packet| (packet.pts.unwrap() * 1000.0).round() / 1000.0;
        loop {
            match source.read().unwrap() {
                Read::Subtitle(packet) => lines[part].0.push(at(&packet)),
                Read::SecondSubtitle(packet) => lines[part].1.push(at(&packet)),
                Read::Video(_) => part = 1,
                Read::End => return lines,
                _ => {}
            }
        }
    }

    /// A seek lands on a keyframe, and the file is read on from there. A line of the
    /// subtitles that began before that keyframe and is still to be on screen at the place
    /// asked for lies before it in the file: it was never read, and the film went on without
    /// it until the next line began. A song or a sign lasts minutes. Such lines are gone
    /// back for, and read before anything else: the ones that begin together all of them,
    /// and none twice, though two keyframes gone back to may lie in one cluster.
    #[test]
    fn a_line_begun_before_the_place_sought_is_read_after_the_seek() {
        let mut source = Source::open(LONG_LINES).unwrap();
        let tracks = subtitle_tracks(&source);
        assert_eq!(tracks.len(), 2);
        source.select_subtitle(Some(tracks[0])).unwrap();
        source.select_second_subtitle(Some(tracks[1])).unwrap();

        // In the middle of the long lines. The short one is over, and comes with the rest:
        // how long a line stays is the renderer's to mind, which may show them all later.
        let [before, after] = lines_after_seek(&mut source, 3.3);
        assert_eq!(
            before,
            (vec![0.5, 0.95, 1.2, 1.2], vec![0.8]),
            "before the first picture"
        );
        assert_eq!(after, (vec![4.5], vec![]), "after it");

        // Landing on the keyframe at 1 s: what lies after it in the file is read in its
        // turn, and only what lies before it is gone back for.
        let [before, after] = lines_after_seek(&mut source, 1.4);
        assert_eq!(before, (vec![0.5], vec![0.8]), "before the first picture");
        assert_eq!(after, (vec![0.95, 1.2, 1.2, 4.5], vec![]), "after it");

        // Where the seek lands before every line: each is read once, in its turn.
        let [before, after] = lines_after_seek(&mut source, 0.9);
        assert_eq!([before.0, after.0].concat(), vec![0.5, 0.95, 1.2, 1.2, 4.5]);
        assert_eq!([before.1, after.1].concat(), vec![0.8]);

        // A track that is not played is not gone back for.
        source.select_second_subtitle(None).unwrap();
        let [before, _] = lines_after_seek(&mut source, 3.3);
        assert_eq!(before, (vec![0.5, 0.95, 1.2, 1.2], vec![]));
    }

    /// Three seconds of H.264 in a Matroska file, a keyframe and a new cluster every second,
    /// and before the picture a subtitle track with one line, from 1.0 s to 2.9 s: it begins
    /// with the keyframe at 1 s and lies just before it in the file, in the cluster before.
    const TIED_LINE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/tied-line.mkv");

    /// Six seconds of H.264 at four pictures a second, a keyframe every second and pictures
    /// that lean on later ones between them, so that the picture of 1.75 s lies in the file
    /// before the one of 1.25 s. Two subtitle tracks: the first has 260 lines of two
    /// thousandths of a second each before 0.9 s and then one from 1.1 s to 5.0 s, the
    /// second one line from 1.0 s to 5.0 s.
    const DENSE_LINES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/dense-lines.mkv");

    /// The subtitle tracks of a film, in the order they lie in it.
    fn subtitle_tracks(source: &Source) -> Vec<i32> {
        source
            .tracks()
            .iter()
            .filter(|t| t.kind == super::TrackKind::Subtitle)
            .map(|t| t.index)
            .collect()
    }

    /// A line that begins at the same moment as a keyframe may lie before that keyframe in
    /// the file. Seeking to the keyframe of its moment lands after it: the keyframe to go
    /// back to is the one before the line in the file.
    #[test]
    fn a_line_lying_before_the_keyframe_of_its_moment_is_gone_back_for() {
        let mut source = Source::open(TIED_LINE).unwrap();
        let tracks = subtitle_tracks(&source);
        source.select_subtitle(Some(tracks[0])).unwrap();
        let [before, after] = lines_after_seek(&mut source, 2.3);
        assert_eq!(before, (vec![1.0], vec![]), "before the first picture");
        assert_eq!(after, (vec![], vec![]), "after it");
    }

    /// Pictures lie in a file in the order they are decoded in: one shown well after a line
    /// begins may lie before the line. And a track may have hundreds of lines that are long
    /// over before the one that is still on. Neither keeps that one from being found, nor
    /// the second track's from having room.
    #[test]
    fn a_line_is_found_among_pictures_out_of_order_and_many_lines_that_are_over() {
        let mut source = Source::open(DENSE_LINES).unwrap();
        let tracks = subtitle_tracks(&source);
        assert_eq!(tracks.len(), 2);
        source.select_subtitle(Some(tracks[0])).unwrap();
        source.select_second_subtitle(Some(tracks[1])).unwrap();
        let [before, after] = lines_after_seek(&mut source, 4.3);
        assert_eq!(
            before.0.last(),
            Some(&1.1),
            "the line that is on comes last"
        );
        assert!(
            before.0.len() <= 64,
            "{} lines kept of one track",
            before.0.len()
        );
        assert!(
            before.0.windows(2).all(|pair| pair[0] < pair[1]),
            "in order, none twice"
        );
        assert_eq!(before.1, vec![1.0]);
        assert_eq!(after, (vec![], vec![]), "after the first picture");
    }

    /// The look reads the tracks that are not played too, to keep what it passes of them. A
    /// packet of such a track that cannot be read stops nothing when the track is left
    /// unread, and must stop nothing here: the film plays as it does without the look.
    #[test]
    fn a_broken_track_that_is_not_played_does_not_stop_a_seek() {
        // The same film with its first subtitle track called closed captions, which its
        // lines of plain text are not: reading one fails.
        let mut film = std::fs::read(SUBTITLES_FIRST).unwrap();
        let at = film.windows(4).position(|w| w == b"tx3g").unwrap();
        film[at..at + 4].copy_from_slice(b"c608");
        let path =
            std::env::temp_dir().join(format!("bsv-broken-track-{}.mp4", std::process::id()));
        std::fs::write(&path, film).unwrap();
        let mut source = Source::open(path.to_str().unwrap()).unwrap();
        source.select_subtitle(None).unwrap();
        source.seek(0.0).unwrap();
        let first = source.read();
        let _ = std::fs::remove_file(&path);
        assert!(
            matches!(first, Ok(Read::Video(_))),
            "the first read after the seek was not a picture"
        );
    }
}

#[cfg(test)]
#[cfg(not(target_os = "android"))]
mod charset_tests {
    use super::{Read, Source, SubtitleDecoder, SubtitleKind, TrackKind};

    const RUSSIAN: [&str; 4] = ["Привет, мир! Ёжик №5", "«Да» — нет", "Я…", "OK, поехали"];

    /// Text in Windows-1251: what the tests write in it.
    fn cp1251(text: &str) -> Vec<u8> {
        text.chars()
            .map(|c| match c {
                '\0'..='\x7f' => c as u8,
                'А'..='я' => (c as u32 - 'А' as u32 + 0xC0) as u8,
                'Ё' => 0xA8,
                'ё' => 0xB8,
                'І' => 0xB2,
                'і' => 0xB3,
                'ї' => 0xBF,
                'Ї' => 0xAF,
                'є' => 0xBA,
                '№' => 0xB9,
                '«' => 0xAB,
                '»' => 0xBB,
                '…' => 0x85,
                '—' => 0x97,
                _ => panic!("{c} is not in the table"),
            })
            .collect()
    }

    /// Text in Windows-1252: what the tests write in it.
    fn cp1252(text: &str) -> Vec<u8> {
        text.chars()
            .map(|c| match c {
                '\0'..='\x7f' | '\u{a0}'..='\u{ff}' => c as u32 as u8,
                '€' => 0x80,
                '…' => 0x85,
                '’' => 0x92,
                'œ' => 0x9C,
                _ => panic!("{c} is not in the table"),
            })
            .collect()
    }

    /// An `.srt` with these lines, a second apart.
    fn srt(lines: &[&str]) -> String {
        let mut file = String::new();
        for (n, line) in lines.iter().enumerate() {
            let at = n + 1;
            file += &format!("{at}\n00:00:{at:02},000 --> 00:00:{at:02},900\n{line}\n\n");
        }
        file
    }

    /// Everything read from a subtitle file made of these bytes: when each packet lies, what
    /// it says, and the styling the file brings.
    fn read(ending: &str, bytes: &[u8]) -> (Vec<(f64, String)>, Option<String>) {
        use std::sync::atomic::{AtomicU32, Ordering};
        static FILES: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "bsv-charset-{}-{}.{ending}",
            std::process::id(),
            FILES.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, bytes).unwrap();
        // Written as an address, a path is still a path.
        let sources = ["", "file:"].map(|scheme| {
            Source::open_sidecar(&format!("{scheme}{}", path.display())).map(everything)
        });
        let _ = std::fs::remove_file(&path);
        let [plain, address] = sources.map(Result::unwrap);
        assert_eq!(plain, address);
        plain
    }

    fn everything(mut source: Source) -> (Vec<(f64, String)>, Option<String>) {
        let mut decoder = SubtitleDecoder::open(&source).unwrap();
        let SubtitleKind::Text { header } = decoder.kind() else {
            panic!("a subtitle file is text");
        };
        let mut lines = Vec::new();
        while let Read::Subtitle(packet) = source.read().unwrap() {
            let at = packet.pts.unwrap();
            if let Some(event) = decoder.decode(packet) {
                lines.push((at, event.texts().join("|")));
            }
        }
        (lines, header.map(|h| String::from_utf8(h).unwrap()))
    }

    /// A file with nothing in it is no subtitles, and no trouble.
    #[test]
    fn an_empty_file_is_refused() {
        let path = std::env::temp_dir().join(format!("bsv-empty-{}.srt", std::process::id()));
        std::fs::write(&path, b"").unwrap();
        let source = Source::open_sidecar(path.to_str().unwrap());
        let _ = std::fs::remove_file(&path);
        assert!(source.is_err());
    }

    fn texts(ending: &str, bytes: &[u8]) -> Vec<String> {
        read(ending, bytes).0.into_iter().map(|l| l.1).collect()
    }

    #[test]
    fn utf8_is_read_as_it_is() {
        let lines = [RUSSIAN.as_slice(), &["naïve café", "日本語", "plain"]].concat();
        let file = srt(&lines);
        let (read_back, header) = read("srt", file.as_bytes());
        let expected: Vec<(f64, String)> = lines
            .iter()
            .enumerate()
            .map(|(n, l)| ((n + 1) as f64, l.to_string()))
            .collect();
        assert_eq!(read_back, expected, "every line, once, in order");
        assert_eq!(header, None);
        let marked = [b"\xEF\xBB\xBF", file.as_bytes()].concat();
        assert_eq!(texts("srt", &marked), lines, "with a byte order mark");
    }

    #[test]
    fn utf16_is_known_by_its_mark() {
        let file = format!("\u{feff}{}", srt(&RUSSIAN));
        let little: Vec<u8> = file.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let big: Vec<u8> = file.encode_utf16().flat_map(u16::to_be_bytes).collect();
        assert_eq!(texts("srt", &little), RUSSIAN);
        assert_eq!(texts("srt", &big), RUSSIAN);
        // With the line ends of Windows, and a character that takes a pair.
        let lines = ["日本語 🎬", "Ёлка"];
        let file = format!("\u{feff}{}", srt(&lines)).replace('\n', "\r\n");
        let little: Vec<u8> = file.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(texts("srt", &little), lines);
    }

    /// "Я…" is among the lines because its two bytes happen to be a character of UTF-8 as
    /// well: it is the rest of the file that says what they are.
    #[test]
    fn cyrillic_in_windows_1251() {
        assert_eq!(texts("srt", &cp1251(&srt(&RUSSIAN))), RUSSIAN);
        let ukrainian = ["Її ім'я", "і є", "Добрий день"];
        assert_eq!(texts("srt", &cp1251(&srt(&ukrainian))), ukrainian);
        // Mostly English, as signs and names are, with a little Russian.
        let mixed = ["Breaking News", "Hello there, John", "Стой!"];
        assert_eq!(texts("srt", &cp1251(&srt(&mixed))), mixed);
        let vtt = "WEBVTT\n\n00:01.000 --> 00:02.000\nПривет\n";
        assert_eq!(texts("vtt", &cp1251(vtt)), ["Привет"]);
    }

    #[test]
    fn western_european_in_windows_1252() {
        for lines in [
            ["Où étais-tu ? À l’œuvre…", "Une idée créée", "Ça va, 5 €"],
            ["Größe", "Schöne Grüße", "Ja, über Öl"],
            ["¿Él? ¡Sí!", "Mañana", "Adiós"],
            ["Não", "As ações são más", "Coração"],
        ] {
            assert_eq!(texts("srt", &cp1252(&srt(&lines))), lines);
        }
    }

    /// A styled file's header names styles, which its lines then ask for.
    #[test]
    fn a_styled_file_in_windows_1251_keeps_its_styles() {
        let file = "[Script Info]\nScriptType: v4.00+\n\n[V4+ Styles]\n\
            Format: Name, Fontname, Fontsize\nStyle: Надпись,Arial,40\n\n[Events]\n\
            Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
            Dialogue: 0,0:00:01.00,0:00:02.00,Надпись,,0,0,0,,Он\\NЯ\\Nи снова он\n";
        let (lines, header) = read("ass", &cp1251(file));
        assert_eq!(lines, [(1.0, "Он\\NЯ\\Nи снова он".to_owned())]);
        assert!(header.unwrap().contains("Style: Надпись,Arial"));
    }

    /// A file in UTF-8 with a letter cut in half is not one in an 8-bit set: the line shows
    /// what is whole of it.
    #[test]
    fn damaged_utf8_stays_utf8() {
        let mut file = srt(&["Привет", "Пока", "До завтра"]).into_bytes();
        let at = file
            .windows(8)
            .position(|w| w == "Пока".as_bytes())
            .unwrap();
        file.remove(at + 7);
        assert_eq!(texts("srt", &file), ["Привет", "Пок\u{fffd}", "До завтра"]);
    }

    /// Inside a film nothing is read beforehand: only a line that is not UTF-8 is touched.
    #[test]
    fn a_track_inside_a_film_is_put_right_line_by_line() {
        const FILM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/long-line.mkv");
        fn lines(path: &str) -> Vec<String> {
            let mut source = Source::open(path).unwrap();
            let track = source
                .tracks()
                .iter()
                .find(|t| t.kind == TrackKind::Subtitle)
                .unwrap()
                .index;
            source.select_subtitle(Some(track)).unwrap();
            let mut decoder = SubtitleDecoder::open(&source).unwrap();
            let mut lines = Vec::new();
            loop {
                match source.read().unwrap() {
                    Read::Subtitle(p) => lines.extend(decoder.decode(p).unwrap().texts()),
                    Read::End => return lines,
                    _ => {}
                }
            }
        }
        let before = lines(FILM);
        let mut film = std::fs::read(FILM).unwrap();
        // As long as the lines they take the place of, so that nothing else in the file moves.
        for (was, is) in [
            ("A line begun with it", cp1251("Строка в кодировке 1")),
            (
                "A late line",
                "Поздн".as_bytes().iter().copied().chain(*b"!").collect(),
            ),
        ] {
            let at = film
                .windows(was.len())
                .position(|w| w == was.as_bytes())
                .unwrap();
            assert_eq!(is.len(), was.len());
            film[at..at + is.len()].copy_from_slice(&is);
        }
        let path = std::env::temp_dir().join(format!("bsv-charset-{}.mkv", std::process::id()));
        std::fs::write(&path, film).unwrap();
        let after = lines(path.to_str().unwrap());
        let _ = std::fs::remove_file(&path);
        let expected: Vec<String> = before
            .iter()
            .map(|line| match line.as_str() {
                "A line begun with it" => "Строка в кодировке 1".to_owned(),
                "A late line" => "Поздн!".to_owned(),
                other => other.to_owned(),
            })
            .collect();
        assert_ne!(before, expected);
        assert_eq!(after, expected);
    }
}

#[cfg(test)]
mod expand_tests {
    use super::{expand_gains, expand_nits};

    /// Each picture's peak is carried to the curve by libplacebo: see `expand.h` for the two
    /// things this checks, and the one it cannot. A newer libplacebo that stopped doing
    /// either would leave every scene at the first one's peak, with nothing else to show
    /// for it.
    #[test]
    #[cfg(not(target_os = "android"))]
    fn the_renderer_heeds_each_pictures_peak() {
        // SAFETY: plain arithmetic on tables of its own.
        assert_eq!(unsafe { crate::ffi::bsv_expand_peak_is_heeded() }, 1);
    }

    /// The table a shader draws with says what the curve says.
    #[test]
    fn the_table_is_the_curve() {
        let mut gains = [0.0f32; 256];
        expand_gains(&mut gains, WHITE, KNEE, 600.0);
        // The knee is at half of white's light, which is 84% of the way along the table:
        // nothing is changed below it.
        assert!(gains[..210].iter().all(|g| (g - 1.0).abs() < 1e-6));
        assert!((gains[255] - 600.0 / WHITE).abs() < 0.01, "{}", gains[255]);
        assert!(gains.windows(2).all(|w| w[1] >= w[0] - 1e-6));
        // An entry says what the curve says of the light it stands for.
        let u = 240.0f32 / 255.0;
        let nits = WHITE * u.powi(4);
        assert!((gains[240] - expand_nits(nits, WHITE, KNEE, 600.0) / nits).abs() < 1e-4);
        // With nowhere to go, nothing moves.
        expand_gains(&mut gains, WHITE, KNEE, WHITE);
        assert!(gains.iter().all(|g| (g - 1.0).abs() < 1e-6));
    }

    const WHITE: f32 = 203.0;
    const KNEE: f32 = 0.75;

    /// What an SDR signal level is as light, on a display whose white is `WHITE`.
    fn sdr(level: f32) -> f32 {
        WHITE * level.powf(2.4)
    }

    #[test]
    fn below_the_knee_nothing_moves() {
        for i in 0..=75 {
            let nits = sdr(i as f32 / 100.0);
            assert_eq!(expand_nits(nits, WHITE, KNEE, 1000.0), nits, "at {i}%");
        }
    }

    #[test]
    fn white_reaches_the_peak_asked_for() {
        for peak in [260.0, 406.0, 609.0, 1015.0] {
            let got = expand_nits(WHITE, WHITE, KNEE, peak);
            assert!((got - peak).abs() < peak * 0.002, "{got} for {peak}");
        }
    }

    #[test]
    fn a_brighter_level_is_never_shown_darker() {
        let mut last = 0.0;
        for i in 0..=1000 {
            let got = expand_nits(sdr(i as f32 / 1000.0), WHITE, KNEE, 1015.0);
            assert!(got >= last, "{got} after {last} at {i}");
            last = got;
        }
    }

    #[test]
    fn the_rise_begins_without_a_corner() {
        // Just above the knee the curve has barely left the line it came in on: a step of a
        // hundredth of the signal there is raised by under a hundredth of itself.
        let nits = sdr(KNEE + 0.01);
        let got = expand_nits(nits, WHITE, KNEE, 1015.0);
        assert!(got > nits && got < nits * 1.01, "{nits} became {got}");
    }

    #[test]
    fn no_peak_above_white_means_no_change() {
        for i in 0..=100 {
            let nits = sdr(i as f32 / 100.0);
            assert_eq!(expand_nits(nits, WHITE, KNEE, WHITE), nits);
            assert_eq!(expand_nits(nits, WHITE, KNEE, 100.0), nits);
        }
    }

    #[test]
    fn it_holds_for_another_white() {
        // Windows with its SDR brightness turned up.
        let white = 320.0;
        let below = white * 0.6f32.powf(2.4);
        assert_eq!(expand_nits(below, white, KNEE, 960.0), below);
        let top = expand_nits(white, white, KNEE, 960.0);
        assert!((top - 960.0).abs() < 2.0, "{top}");
    }
}

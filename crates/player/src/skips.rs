//! Openings and credits, to be skipped.
//!
//! Where the file's chapters are named for them ("Opening", "OP", "Ending", "Credits"...),
//! the chapters say where they are. Otherwise an episode is compared by its sound with the
//! episodes beside it in the folder: an opening song or a credits song is the same in every
//! episode, and nothing else is. Each file is listened to once, its start and its end, without
//! its picture; what was heard is kept as a fingerprint of a few hundred kilobytes, so that the
//! next episode is compared at once.
//!
//! The fingerprint is the one of Haitsma and Kalker ("A Highly Robust Audio Fingerprinting
//! System", 2002): 33 bands between 300 and 2000 Hz, one bit for each pair of neighbouring
//! bands, telling whether the difference between them grew or shrank since the frame before.
//! It does not change with loudness or with the way the sound was compressed.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use bsv_engine::{AudioDecoder, Chapter, Decoded, Read, Source};

// ---- What is skipped -------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Opening,
    Credits,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Opening => "opening",
            Kind::Credits => "credits",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub kind: Kind,
    pub start: f64,
    pub end: f64,
}

/// What the user chose to happen at an opening or the credits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// A button to skip it.
    Button,
    /// Skipped as soon as it begins.
    Auto,
    Off,
}

impl Mode {
    pub fn parse(text: &str) -> Mode {
        match text {
            "auto" => Mode::Auto,
            "off" => Mode::Off,
            _ => Mode::Button,
        }
    }
}

// ---- From the chapters ------------------------------------------------------------------------

const OPENING_NAMES: [&str; 17] = [
    "opening",
    "op",
    "intro",
    "opening credits",
    "opening titles",
    "opening song",
    "opening theme",
    "intro song",
    "title sequence",
    "main title",
    "main titles",
    "заставка",
    "опенинг",
    "начальные титры",
    "вступительные титры",
    "オープニング",
    "片头",
];
const CREDITS_NAMES: [&str; 20] = [
    "ending",
    "ed",
    "credits",
    "end credits",
    "ending credits",
    "closing credits",
    "end titles",
    "ending song",
    "ending theme",
    "outro",
    "эндинг",
    "титры",
    "конечные титры",
    "финальные титры",
    "заключительные титры",
    "end",
    "closing",
    "credit",
    "エンディング",
    "片尾",
];

/// A chapter's title as words of letters only: "OP 1" and "Opening2" are "op" and "opening".
fn words(title: &str) -> String {
    title
        .to_lowercase()
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Openings and credits that the chapters are named for. A chapter of a length nothing of
/// the kind has (an "Intro" of twenty minutes) is not taken for one.
pub fn from_chapters(chapters: &[Chapter], duration: f64) -> Vec<Segment> {
    let mut found = Vec::new();
    for (at, chapter) in chapters.iter().enumerate() {
        let name = words(&chapter.title);
        let kind = if OPENING_NAMES.contains(&name.as_str()) {
            Kind::Opening
        } else if CREDITS_NAMES.contains(&name.as_str()) {
            Kind::Credits
        } else {
            continue;
        };
        let end = chapters
            .get(at + 1)
            .map(|next| next.start)
            .or(chapter.end.filter(|&end| end > chapter.start))
            .unwrap_or(duration);
        let length = end - chapter.start;
        let longest = match kind {
            Kind::Opening => MOST_OPENING,
            Kind::Credits => MOST_CREDITS,
        };
        if length >= 5.0 && length <= longest && found.iter().all(|s: &Segment| s.kind != kind) {
            found.push(Segment {
                kind,
                start: chapter.start,
                end,
            });
        }
    }
    found
}

/// Nothing longer is an opening.
const MOST_OPENING: f64 = 210.0;
/// Nor credits: a film's can be long.
const MOST_CREDITS: f64 = 900.0;
/// A shorter stretch two episodes share is a logo or a jingle, not something worth skipping.
const LEAST_SHARED: f64 = 15.0;

// ---- Fingerprints -----------------------------------------------------------------------------

/// The sound is listened to at this rate, as one channel: enough for the bands used.
const RATE: u32 = 5512;
/// Samples looked at for each frame (0.37 s), and how far each frame is from the one before.
const WINDOW: usize = 2048;
const HOP: usize = 256;
const BANDS: usize = 33;
const LOWEST: f64 = 300.0;
const HIGHEST: f64 = 2000.0;
/// A frame quieter than this (its loudness as a fraction of full scale) is not compared:
/// two silences are alike in every episode, and in every other file.
const QUIET: f32 = 0.003;

/// What was heard over a stretch of a file: one 32-bit hash for each frame, 0 for a frame
/// too quiet to compare.
#[derive(Clone, Debug, PartialEq)]
pub struct Print {
    /// Where the stretch begins, in seconds on the player's timeline.
    pub start: f64,
    pub hashes: Vec<u32>,
}

impl Print {
    /// The time a frame stands for: the middle of what it heard.
    fn time(&self, frame: usize) -> f64 {
        self.start + (frame * HOP + WINDOW / 2) as f64 / RATE as f64
    }
}

/// Turns sound into frames' hashes.
struct Hasher {
    window: Vec<f32>,
    /// FFT bins where each band begins, and where the last ends.
    edges: [usize; BANDS + 1],
    twiddles: Vec<(f32, f32)>,
    reversed: Vec<usize>,
    previous: Option<[f32; BANDS]>,
    re: Vec<f32>,
    im: Vec<f32>,
}

impl Hasher {
    fn new() -> Hasher {
        let window = (0..WINDOW)
            .map(|n| {
                let x = std::f32::consts::TAU * n as f32 / WINDOW as f32;
                0.5 - 0.5 * x.cos()
            })
            .collect();
        let mut edges = [0; BANDS + 1];
        for (k, edge) in edges.iter_mut().enumerate() {
            let f = LOWEST * (HIGHEST / LOWEST).powf(k as f64 / BANDS as f64);
            *edge = (f * WINDOW as f64 / RATE as f64).round() as usize;
        }
        let twiddles = (0..WINDOW / 2)
            .map(|k| {
                let a = -std::f32::consts::TAU * k as f32 / WINDOW as f32;
                (a.cos(), a.sin())
            })
            .collect();
        let bits = WINDOW.trailing_zeros();
        let reversed = (0..WINDOW)
            .map(|i| i.reverse_bits() >> (usize::BITS - bits))
            .collect();
        Hasher {
            window,
            edges,
            twiddles,
            reversed,
            previous: None,
            re: vec![0.0; WINDOW],
            im: vec![0.0; WINDOW],
        }
    }

    /// The hash of a frame of `WINDOW` samples.
    fn hash(&mut self, samples: &[f32]) -> u32 {
        let loudness = (samples.iter().map(|s| s * s).sum::<f32>() / WINDOW as f32).sqrt();
        for ((sample, weight), &to) in samples.iter().zip(&self.window).zip(&self.reversed) {
            self.re[to] = sample * weight;
        }
        self.im.fill(0.0);
        // An in-place radix-2 FFT.
        let mut size = 2;
        while size <= WINDOW {
            let half = size / 2;
            let step = WINDOW / size;
            for start in (0..WINDOW).step_by(size) {
                for k in 0..half {
                    let (wr, wi) = self.twiddles[k * step];
                    let (a, b) = (start + k, start + k + half);
                    let tr = self.re[b] * wr - self.im[b] * wi;
                    let ti = self.re[b] * wi + self.im[b] * wr;
                    self.re[b] = self.re[a] - tr;
                    self.im[b] = self.im[a] - ti;
                    self.re[a] += tr;
                    self.im[a] += ti;
                }
            }
            size *= 2;
        }
        let mut energy = [0f32; BANDS];
        for (m, band) in energy.iter_mut().enumerate() {
            *band = (self.edges[m]..self.edges[m + 1].max(self.edges[m] + 1))
                .map(|k| self.re[k] * self.re[k] + self.im[k] * self.im[k])
                .sum();
        }
        let previous = self.previous.replace(energy);
        let Some(previous) = previous else { return 0 };
        if loudness < QUIET {
            return 0;
        }
        let mut hash = 0u32;
        for m in 0..BANDS - 1 {
            let now = energy[m] - energy[m + 1];
            let before = previous[m] - previous[m + 1];
            if now - before > 0.0 {
                hash |= 1 << m;
            }
        }
        // 0 means "too quiet"; a loud frame that happens to hash to it stays loud.
        hash.max(1)
    }
}

/// Hash sound given as it comes, a run at a time.
struct Listener {
    hasher: Hasher,
    buffer: Vec<f32>,
    used: usize,
    hashes: Vec<u32>,
}

impl Listener {
    fn new() -> Listener {
        Listener {
            hasher: Hasher::new(),
            buffer: Vec::new(),
            used: 0,
            hashes: Vec::new(),
        }
    }

    fn push(&mut self, samples: &[f32]) {
        self.buffer.extend_from_slice(samples);
        while self.buffer.len() - self.used >= WINDOW {
            let frame = &self.buffer[self.used..self.used + WINDOW];
            let hash = self.hasher.hash(frame);
            self.hashes.push(hash);
            self.used += HOP;
        }
        // Let go of what every later frame is past.
        if self.used > 1 << 16 {
            self.buffer.drain(..self.used);
            self.used = 0;
        }
    }
}

/// The hashes of `samples` (mono, at `RATE`), as if they began at `start`.
pub fn print_of(samples: &[f32], start: f64) -> Print {
    let mut listener = Listener::new();
    listener.push(samples);
    Print {
        start,
        hashes: listener.hashes,
    }
}

/// Listen to the file from `from` to `to` seconds. `None` if it was stopped, or the file
/// has no sound there.
fn listen(path: &str, from: f64, to: f64, stop: &AtomicBool) -> Result<Option<Print>, String> {
    let (mut source, _) = Source::open_listening(path).map_err(|e| e.to_string())?;
    let mut decoder = AudioDecoder::open(&source, RATE, 1).map_err(|e| e.to_string())?;
    if from > 0.0 {
        source.seek(from).map_err(|e| e.to_string())?;
        decoder.flush();
    }
    let mut listener = Listener::new();
    let mut start: Option<f64> = None;
    let mut heard = 0usize;
    let mut finished = false;
    while !finished {
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        match source.read().map_err(|e| e.to_string())? {
            Read::Audio(packet) => decoder.send(Some(packet)).map_err(|e| e.to_string())?,
            Read::End => {
                decoder.send(None).map_err(|e| e.to_string())?;
                finished = true;
            }
            _ => continue,
        }
        loop {
            match decoder.receive().map_err(|e| e.to_string())? {
                Decoded::Some(samples) => {
                    // What a seek brought from before the stretch is not wanted.
                    let late = samples.pts + samples.data.len() as f64 / RATE as f64;
                    if start.is_none() && late <= from {
                        continue;
                    }
                    let begin = *start.get_or_insert(samples.pts.max(0.0));
                    listener.push(samples.data);
                    heard += samples.data.len();
                    if begin + heard as f64 / RATE as f64 >= to {
                        finished = true;
                        break;
                    }
                }
                Decoded::NeedsPacket => break,
                Decoded::Finished => {
                    finished = true;
                    break;
                }
            }
        }
    }
    Ok(start
        .filter(|_| !listener.hashes.is_empty())
        .map(|start| Print {
            start,
            hashes: listener.hashes,
        }))
}

/// The stretches of a file that are listened to: its beginning, where an opening is, and its
/// end, where the credits are. About ten minutes and eight, less of a short file.
fn stretches(duration: f64) -> ((f64, f64), (f64, f64)) {
    let head = (0.0, (duration * 0.4).min(600.0));
    let tail_from = (duration - (duration * 0.4).min(480.0)).max(head.1);
    (head, (tail_from, duration))
}

/// Both ends of a file, heard.
#[derive(Clone, Debug, PartialEq)]
pub struct Prints {
    pub duration: f64,
    pub head: Print,
    pub tail: Print,
}

fn listen_to(path: &str, stop: &AtomicBool) -> Result<Option<Prints>, String> {
    let (_, duration) = Source::open_listening(path).map_err(|e| e.to_string())?;
    if duration < 120.0 {
        return Err("too short to have an opening".into());
    }
    let (head, tail) = stretches(duration);
    let Some(head) = listen(path, head.0, head.1, stop)? else {
        return Ok(None);
    };
    let Some(tail) = listen(path, tail.0, tail.1, stop)? else {
        return Ok(None);
    };
    Ok(Some(Prints {
        duration,
        head,
        tail,
    }))
}

// ---- Comparing --------------------------------------------------------------------------------

/// Two frames this alike (bits that differ, of 32) are taken for the same sound.
const ALIKE: u32 = 10;
/// Within a shared stretch, frames may differ for this long (about a second) at a time.
const GAP: usize = 22;
/// And at least this share of its frames must be alike: nowhere else do two pieces of sound
/// come near it by chance.
const DENSITY: f64 = 0.4;

/// The longest stretch of sound the two prints share, wherever it is in each: as (first
/// frame, last frame) in `a`, and the first frame in `b`.
fn shared(a: &Print, b: &Print) -> Option<(usize, usize, usize)> {
    let (n, m) = (a.hashes.len() as isize, b.hashes.len() as isize);
    let mut best: Option<(usize, usize, usize)> = None;
    let mut best_length = 0;
    // `b`'s frame `i + shift` against `a`'s frame `i`.
    for shift in -(n - 1)..m {
        let first = 0.max(-shift);
        let last = n.min(m - shift);
        if last - first <= best_length as isize {
            continue;
        }
        let mut run: Option<(isize, isize, usize)> = None;
        let mut close = |run: Option<(isize, isize, usize)>| {
            if let Some((start, end, alike)) = run {
                let length = (end - start + 1) as usize;
                if length > best_length && alike as f64 >= DENSITY * length as f64 {
                    best_length = length;
                    best = Some((start as usize, end as usize, (start + shift) as usize));
                }
            }
        };
        for i in first..last {
            let (x, y) = (a.hashes[i as usize], b.hashes[(i + shift) as usize]);
            if x == 0 || y == 0 || (x ^ y).count_ones() > ALIKE {
                continue;
            }
            run = match run {
                Some((start, end, alike)) if (i - end) as usize <= GAP => {
                    Some((start, i, alike + 1))
                }
                other => {
                    close(other);
                    Some((i, i, 1))
                }
            };
        }
        close(run);
    }
    best
}

/// What `this` shares with `other` at the beginning and at the end, as it is in `this`.
pub fn compare(this: &Prints, other: &Prints) -> Vec<Segment> {
    let mut found = Vec::new();
    let ends = [
        (Kind::Opening, &this.head, &other.head, MOST_OPENING),
        (Kind::Credits, &this.tail, &other.tail, MOST_CREDITS),
    ];
    for (kind, a, b, longest) in ends {
        let Some((first, last, _)) = shared(a, b) else {
            continue;
        };
        let (start, end) = (a.time(first), a.time(last));
        let length = end - start;
        if !(LEAST_SHARED..=longest).contains(&length) {
            continue;
        }
        // Begun or ended within a few seconds of the file's own edge: from or to it.
        let start = if start < 3.0 { 0.0 } else { start };
        let end = if this.duration - end < 3.0 {
            this.duration
        } else {
            end
        };
        found.push(Segment { kind, start, end });
    }
    found
}

// ---- Kept between runs ------------------------------------------------------------------------

/// Prints are kept for this many files; the oldest go first.
const KEPT: usize = 400;
const MAGIC: &[u8; 8] = b"BSVPRNT1";

/// The name of what is kept about a file, with this ending: the same as long as the file is
/// the same, by its path, size and the time it was last changed.
pub(crate) fn kept_name(path: &Path, ending: &str) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    let changed = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    let text = format!("{}\n{}\n{changed}", path.display(), meta.len());
    // FNV-1a: the same in every build.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    Some(format!("{hash:016x}.{ending}"))
}

fn encode(prints: &Prints) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.extend(prints.duration.to_le_bytes());
    for print in [&prints.head, &prints.tail] {
        out.extend(print.start.to_le_bytes());
        out.extend((print.hashes.len() as u32).to_le_bytes());
        for hash in &print.hashes {
            out.extend(hash.to_le_bytes());
        }
    }
    out
}

fn decode(bytes: &[u8]) -> Option<Prints> {
    let rest = bytes.strip_prefix(MAGIC.as_slice())?;
    let (duration, mut rest) = rest.split_first_chunk::<8>()?;
    let mut print = || -> Option<Print> {
        let (start, after) = rest.split_first_chunk::<8>()?;
        let (count, after) = after.split_first_chunk::<4>()?;
        let count = u32::from_le_bytes(*count) as usize;
        let (hashes, after) = after.split_at_checked(count.checked_mul(4)?)?;
        rest = after;
        Some(Print {
            start: f64::from_le_bytes(*start),
            hashes: hashes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| u32::from_le_bytes(*c))
                .collect(),
        })
    };
    let head = print()?;
    let tail = print()?;
    Some(Prints {
        duration: f64::from_le_bytes(*duration),
        head,
        tail,
    })
}

/// The file's prints: kept ones if the file has not changed since, otherwise heard now and
/// kept. `None` if stopped.
fn prints(path: &Path, cache: &Path, stop: &AtomicBool) -> Result<Option<Prints>, String> {
    let key = kept_name(path, "print").ok_or_else(|| "not a file on this machine".to_string())?;
    let kept = cache.join(&key);
    if let Some(prints) = std::fs::read(&kept).ok().and_then(|b| decode(&b)) {
        return Ok(Some(prints));
    }
    let text = path.to_str().ok_or("the path is not text")?;
    let Some(prints) = listen_to(text, stop)? else {
        return Ok(None);
    };
    if std::fs::create_dir_all(cache).is_ok() {
        let _ = std::fs::write(&kept, encode(&prints));
        forget_oldest(cache, "print");
    }
    Ok(Some(prints))
}

/// Keep only the newest of the files with this ending.
pub(crate) fn forget_oldest(cache: &Path, ending: &str) {
    let Ok(entries) = std::fs::read_dir(cache) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == ending))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if files.len() <= KEPT {
        return;
    }
    files.sort();
    for (_, file) in &files[..files.len() - KEPT] {
        let _ = std::fs::remove_file(file);
    }
}

// ---- For one file being played ------------------------------------------------------------------

/// What to do at the press of the button, or by itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Seek(f64),
    /// To the next episode: nothing is left of this one after its credits.
    Next,
}

/// How a segment was found, for the line printed about it.
#[derive(Clone, Debug, PartialEq)]
enum Found {
    Chapters,
    Sound(String),
}

/// Listening is begun this long after the file starts, so as not to slow its start.
const SETTLE: Duration = Duration::from_secs(2);
/// Between two looks at the position, a move longer than this is a jump, not playing.
const JUMP: f64 = 1.5;
/// After an automatic skip, a way back to what was skipped is offered for this long.
const UNDO_FOR: Duration = Duration::from_secs(6);

/// What comparing found, and with which file; or why it could not.
type Outcome = Result<(Vec<Segment>, Option<String>), String>;

struct Job {
    result: Receiver<Outcome>,
    stop: Arc<AtomicBool>,
}

/// The openings and credits of the file playing, and what is done about them.
pub struct Skips {
    path: PathBuf,
    cache: PathBuf,
    began: Instant,
    from_chapters: Option<Vec<Segment>>,
    from_sound: Vec<Segment>,
    /// Episodes already compared with.
    tried: Vec<PathBuf>,
    job: Option<Job>,
    /// Lines to print, each once.
    news: Vec<String>,
    told: Vec<(Kind, Found)>,
    /// Segments skipped by themselves already, which are not skipped again.
    skipped: Vec<Kind>,
    /// The last automatic skip, and where it went from.
    undo: Option<(Kind, f64, Instant)>,
    last_position: Option<f64>,
    /// Where playing has gone on from without a jump: the start of the file, or the place
    /// last sought to.
    played_from: f64,
}

impl Drop for Skips {
    fn drop(&mut self) {
        if let Some(job) = &self.job {
            job.stop.store(true, Ordering::Relaxed);
        }
    }
}

/// What the interface is told.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkipState {
    /// "opening" or "credits".
    pub kind: &'static str,
    /// What the button does: "skip" or "next".
    pub action: &'static str,
    /// Seconds left of it.
    pub left: f64,
}

impl Skips {
    /// For the file at `path`; prints are kept in `cache`.
    pub fn new(path: &str, cache: PathBuf) -> Skips {
        Skips {
            path: PathBuf::from(path),
            cache,
            began: Instant::now(),
            from_chapters: None,
            from_sound: Vec::new(),
            tried: Vec::new(),
            job: None,
            news: Vec::new(),
            told: Vec::new(),
            skipped: Vec::new(),
            undo: None,
            last_position: None,
            played_from: 0.0,
        }
    }

    /// Everything found so far: by the chapters where they say, by sound otherwise.
    pub fn segments(&self) -> Vec<Segment> {
        let mut all = self.from_chapters.clone().unwrap_or_default();
        for segment in &self.from_sound {
            if all.iter().all(|s| s.kind != segment.kind) {
                all.push(segment.clone());
            }
        }
        all
    }

    fn missing(&self) -> bool {
        let all = self.segments();
        [Kind::Opening, Kind::Credits]
            .iter()
            .any(|k| all.iter().all(|s| s.kind != *k))
    }

    /// Lines about what was found, each once.
    pub fn news(&mut self) -> Vec<String> {
        std::mem::take(&mut self.news)
    }

    fn tell(&mut self, segment: &Segment, how: Found) {
        if self.told.iter().any(|(k, _)| *k == segment.kind) {
            return;
        }
        let by = match &how {
            Found::Chapters => "by its chapter".to_string(),
            Found::Sound(other) => format!("by its sound, as in {other}"),
        };
        self.news.push(format!(
            "Skip:    {} {} to {} ({by})",
            segment.kind.name(),
            crate::report::clock(segment.start),
            crate::report::clock(segment.end),
        ));
        self.told.push((segment.kind, how));
    }

    /// Called a few times a second. `neighbours`: the episodes beside this one, `next`
    /// whether there is a file after it. Says what to do by itself, if anything.
    pub fn tick(
        &mut self,
        status: &crate::playback::Status,
        neighbours: &[PathBuf],
        next: bool,
        mode: Mode,
    ) -> Option<Action> {
        let duration = status.info.as_ref().map_or(0.0, |i| i.duration);
        if duration <= 0.0 {
            return None;
        }
        if self.from_chapters.is_none() {
            let found = from_chapters(&status.chapters, duration);
            for segment in &found {
                self.tell(segment, Found::Chapters);
            }
            self.from_chapters = Some(found);
        }
        self.poll();
        if mode != Mode::Off {
            self.start(neighbours);
        }
        let position = status.position;
        match self.last_position.replace(position) {
            Some(before) if (position - before).abs() <= JUMP => {}
            _ => self.played_from = position,
        }
        // Nothing by itself while the film stands, paused or held for the display: going
        // on to the next file then would set it playing to a screen that is still dark.
        // Once it plays again this is looked at afresh.
        if mode != Mode::Auto || status.stands() || status.ended {
            return None;
        }
        // Skipped by itself only when played into from before it, even if it was found a
        // little after it began: not when the user went into it on purpose.
        let segment = self.segments().into_iter().find(|s| {
            !self.skipped.contains(&s.kind)
                && self.played_from <= s.start + 0.5
                && position >= s.start
                && position < s.end - 3.0
        })?;
        let action = self.action(&segment, duration, next)?;
        self.news.push(format!(
            "Skip:    the {} skipped by itself, {}",
            segment.kind.name(),
            match action {
                Action::Seek(at) => format!("to {}", crate::report::clock(at)),
                Action::Next => "to the next file".to_string(),
            }
        ));
        self.skipped.push(segment.kind);
        self.undo = Some((segment.kind, segment.start, Instant::now()));
        Some(action)
    }

    fn action(&self, segment: &Segment, duration: f64, next: bool) -> Option<Action> {
        if duration - segment.end < 3.0 {
            // Nothing after it but the end.
            return next.then_some(Action::Next);
        }
        Some(Action::Seek(segment.end))
    }

    /// The button's segment, playing at `position`.
    fn playing(&self, position: f64) -> Option<Segment> {
        self.segments()
            .into_iter()
            .find(|s| position >= s.start && position < s.end - 2.0)
    }

    /// What the button does now, if it is there.
    pub fn press(&mut self, status: &crate::playback::Status, next: bool) -> Option<Action> {
        let duration = status.info.as_ref().map_or(0.0, |i| i.duration);
        let segment = self.playing(status.position)?;
        self.undo = None;
        self.action(&segment, duration, next)
    }

    /// Back to the start of what was skipped by itself.
    pub fn back(&mut self) -> Option<f64> {
        self.undo.take().map(|(_, start, _)| start)
    }

    /// The button, if it is to be shown now.
    pub fn state(
        &self,
        status: &crate::playback::Status,
        next: bool,
        mode: Mode,
    ) -> Option<SkipState> {
        let duration = status.info.as_ref().map_or(0.0, |i| i.duration);
        if mode == Mode::Off || self.undone().is_some() {
            return None;
        }
        let segment = self.playing(status.position)?;
        let action = match self.action(&segment, duration, next)? {
            Action::Seek(_) => "skip",
            Action::Next => "next",
        };
        Some(SkipState {
            kind: segment.kind.name(),
            action,
            left: (segment.end - status.position).max(0.0).floor(),
        })
    }

    /// What was just skipped by itself, while the way back is offered.
    pub fn undone(&self) -> Option<&'static str> {
        self.undo
            .filter(|(_, _, at)| at.elapsed() < UNDO_FOR)
            .map(|(kind, _, _)| kind.name())
    }

    fn poll(&mut self) {
        let Some(job) = &self.job else { return };
        let outcome = match job.result.try_recv() {
            Ok(outcome) => outcome,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.job = None;
                return;
            }
        };
        self.job = None;
        match outcome {
            Ok((found, other)) => {
                let other = other.unwrap_or_default();
                for segment in found {
                    if self.from_sound.iter().all(|s| s.kind != segment.kind) {
                        if self
                            .from_chapters
                            .as_ref()
                            .is_none_or(|c| c.iter().all(|s| s.kind != segment.kind))
                        {
                            self.tell(&segment, Found::Sound(other.clone()));
                        }
                        self.from_sound.push(segment);
                    }
                }
            }
            Err(why) => self.news.push(format!(
                "Skip:    the episodes could not be compared: {why}"
            )),
        }
    }

    /// Compare with episodes not compared with yet, while something is still not found.
    fn start(&mut self, neighbours: &[PathBuf]) {
        if self.job.is_some() || !self.missing() || self.began.elapsed() < SETTLE {
            return;
        }
        let fresh: Vec<PathBuf> = neighbours
            .iter()
            .filter(|n| !self.tried.contains(n))
            .cloned()
            .collect();
        if fresh.is_empty() {
            return;
        }
        self.tried.extend(fresh.iter().cloned());
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (path, cache, halt) = (self.path.clone(), self.cache.clone(), stop.clone());
        let spawned = thread::Builder::new()
            .name("listening".into())
            .spawn(move || {
                let _ = tx.send(find(&path, &fresh, &cache, &halt));
            });
        if spawned.is_ok() {
            self.job = Some(Job { result: rx, stop });
        }
    }
}

/// Everything there is to say about a file's opening and credits, found now, for the command
/// line: what its chapters say, and what comparing it with the episodes beside it finds.
pub fn examine(path: &Path, cache: &Path) -> Result<Vec<String>, String> {
    let text = path.to_str().ok_or("the path is not text")?;
    let (_, duration) = Source::open_listening(text).map_err(|e| e.to_string())?;
    let source = Source::open(text).map_err(|e| e.to_string())?;
    let chapters = crate::chapters::tidy(source.chapters(), duration);
    drop(source);
    let mut lines = Vec::new();
    let line = |segment: &Segment, how: &str| {
        format!(
            "{:<9}{} to {} ({how})",
            format!(
                "{}:",
                if segment.kind == Kind::Opening {
                    "Opening"
                } else {
                    "Credits"
                }
            ),
            crate::report::clock(segment.start),
            crate::report::clock(segment.end),
        )
    };
    for segment in from_chapters(&chapters, duration) {
        lines.push(line(&segment, "by its chapter"));
    }
    let others = crate::queue::series_around(path);
    if others.is_empty() {
        lines.push("No episodes beside it to compare with.".into());
        return Ok(lines);
    }
    let began = Instant::now();
    let stop = AtomicBool::new(false);
    let (found, with) = find(path, &others, cache, &stop)?;
    let with = with.unwrap_or_default();
    for segment in &found {
        lines.push(line(segment, &format!("by its sound, as in {with}")));
    }
    if found.is_empty() {
        let names: Vec<String> = others
            .iter()
            .filter_map(|o| o.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        lines.push(format!("Nothing shared with {}.", names.join(", ")));
    }
    lines.push(format!("Took {:.1} s.", began.elapsed().as_secs_f64()));
    Ok(lines)
}

/// Compare `path` with each of `others` in turn until both an opening and credits are found.
/// Says what was found and with which file.
fn find(path: &Path, others: &[PathBuf], cache: &Path, stop: &AtomicBool) -> Outcome {
    let Some(this) = prints(path, cache, stop)? else {
        return Ok((Vec::new(), None));
    };
    let mut found: Vec<Segment> = Vec::new();
    let mut with = None;
    for other in others {
        let Ok(Some(theirs)) = prints(other, cache, stop) else {
            continue;
        };
        for segment in compare(&this, &theirs) {
            if found.iter().all(|s| s.kind != segment.kind) {
                found.push(segment);
                with.get_or_insert_with(|| {
                    other
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default()
                });
            }
        }
        if found.len() == 2 {
            break;
        }
    }
    Ok((found, with))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chapter(start: f64, title: &str) -> Chapter {
        Chapter {
            start,
            end: None,
            title: title.into(),
        }
    }

    #[test]
    fn nothing_is_skipped_by_itself_while_the_film_stands() {
        let info = bsv_engine::MediaInfo {
            width: 1920,
            height: 1080,
            pixel_aspect: 1.0,
            rotation: 0,
            bit_depth: 8,
            fps: 24.0,
            duration: 1420.0,
            codec: "h264".into(),
            pixel_format: "yuv420p".into(),
            hardware: false,
            primaries: bsv_display::policy::Primaries::Bt709,
            transfer: bsv_display::policy::SourceTransfer::Sdr,
            mastering_nits: None,
            max_cll: None,
            max_fall: None,
            dolby_vision: None,
        };
        let mut status = crate::playback::Status {
            info: Some(info),
            chapters: vec![
                chapter(0.0, "Avant Title"),
                chapter(20.0, "Opening"),
                chapter(110.0, "A Part"),
            ],
            position: 19.5,
            ..Default::default()
        };
        let mut skips = Skips::new("/nowhere/film.mkv", PathBuf::from("/nowhere"));
        let mut look = |status: &crate::playback::Status| skips.tick(status, &[], true, Mode::Auto);
        assert_eq!(look(&status), None);
        // Played into the opening, and held there for the display: it waits.
        status.position = 20.5;
        status.held = true;
        assert_eq!(look(&status), None);
        // Paused by the user meanwhile, and let go by the display: it waits still.
        status.paused = true;
        status.held = false;
        assert_eq!(look(&status), None);
        // Playing again, it is skipped as it would have been.
        status.paused = false;
        assert_eq!(look(&status), Some(Action::Seek(110.0)));
    }

    #[test]
    fn chapters_named_for_an_opening_or_credits_are_found() {
        let chapters = [
            chapter(0.0, "Avant Title"),
            chapter(20.0, "Opening"),
            chapter(110.0, "A Part"),
            chapter(700.0, "B Part"),
            chapter(1300.0, "ED 2"),
            chapter(1390.0, "Preview"),
        ];
        assert_eq!(
            from_chapters(&chapters, 1420.0),
            [
                Segment {
                    kind: Kind::Opening,
                    start: 20.0,
                    end: 110.0
                },
                Segment {
                    kind: Kind::Credits,
                    start: 1300.0,
                    end: 1390.0
                },
            ]
        );
        // An "Intro" as long as an act is not an opening; numbered chapters say nothing.
        let chapters = [chapter(0.0, "Intro"), chapter(1500.0, "Chapter 2")];
        assert!(from_chapters(&chapters, 3000.0).is_empty());
        let chapters = [
            chapter(0.0, "Пролог"),
            chapter(60.0, "Заставка"),
            chapter(150.0, "Серия"),
        ];
        assert_eq!(from_chapters(&chapters, 1400.0)[0].start, 60.0);
        // The last chapter ends with the file.
        let chapters = [chapter(0.0, "Film"), chapter(5000.0, "End Credits")];
        assert_eq!(from_chapters(&chapters, 5400.0)[0].end, 5400.0);
    }

    /// Sound that is the same wherever it is made from the same seed: notes of a melody,
    /// a new one every 0.3 s, with a little noise.
    fn music(seed: u64, seconds: f64) -> Vec<f32> {
        let mut state = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as f64 / (1u64 << 31) as f64
        };
        let count = (seconds * RATE as f64) as usize;
        let note_length = (0.3 * RATE as f64) as usize;
        let mut out = Vec::with_capacity(count);
        let mut freqs = [0.0; 3];
        for n in 0..count {
            if n % note_length == 0 {
                for f in &mut freqs {
                    *f = 300.0 + next() * 1500.0;
                }
            }
            let t = n as f64 / RATE as f64;
            let tone: f64 = freqs
                .iter()
                .map(|f| (std::f64::consts::TAU * f * t).sin())
                .sum::<f64>()
                / 3.0;
            out.push((0.3 * tone + 0.02 * (next() - 0.5)) as f32);
        }
        out
    }

    #[test]
    fn the_sound_two_episodes_share_is_found_wherever_it_is() {
        let song = music(7, 40.0);
        // Episode one: 30 s of its own, the song, 20 s of its own.
        let mut one = music(1, 30.0);
        one.extend(&song);
        one.extend(music(2, 20.0));
        // Episode two: 55 s of its own first, a little louder, and the song cut by a few
        // samples, as a different encoding would.
        let mut two = music(3, 55.0);
        two.extend(song[37..].iter().map(|s| s * 1.4));
        two.extend(music(4, 10.0));
        let (a, b) = (print_of(&one, 0.0), print_of(&two, 0.0));
        let (first, last, _) = shared(&a, &b).expect("the song is found");
        let (start, end) = (a.time(first), a.time(last));
        assert!((start - 30.0).abs() < 1.0, "begins at {start}");
        assert!((end - 70.0).abs() < 1.0, "ends at {end}");
    }

    #[test]
    fn different_sound_and_silence_are_not_taken_for_the_same() {
        let a = print_of(&music(11, 60.0), 0.0);
        let b = print_of(&music(12, 60.0), 0.0);
        assert!(shared(&a, &b).is_none_or(|(f, l, _)| a.time(l) - a.time(f) < 5.0));
        let silence = vec![0.0f32; 60 * RATE as usize];
        let (a, b) = (print_of(&silence, 0.0), print_of(&silence, 0.0));
        assert!(shared(&a, &b).is_none());
    }

    #[test]
    fn a_print_kept_reads_back_the_same() {
        let prints = Prints {
            duration: 1420.5,
            head: print_of(&music(5, 3.0), 0.0),
            tail: print_of(&music(6, 3.0), 940.25),
        };
        assert_eq!(decode(&encode(&prints)), Some(prints));
        assert_eq!(decode(b"BSVPRNT1short"), None);
    }

    #[test]
    fn the_episode_end_counts_as_the_end() {
        let song = music(9, 30.0);
        let mut one = music(1, 120.0);
        one.extend(&song);
        let mut two = music(2, 100.0);
        two.extend(&song);
        let this = Prints {
            duration: 150.0,
            head: print_of(&music(20, 20.0), 0.0),
            tail: print_of(&one, 0.0),
        };
        let other = Prints {
            duration: 130.0,
            head: print_of(&music(21, 20.0), 0.0),
            tail: print_of(&two, 0.0),
        };
        let found = compare(&this, &other);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, Kind::Credits);
        assert!((found[0].start - 120.0).abs() < 1.0);
        assert_eq!(found[0].end, 150.0);
    }
}

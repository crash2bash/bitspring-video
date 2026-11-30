//! Loudness evened out between files: one film or episode is not left much quieter or louder
//! than the next.
//!
//! A file's loudness is measured as broadcasters do (ITU-R BS.1770: the sound weighted for
//! how the ear hears it, in blocks of 0.4 s, quiet stretches left out), from twenty short
//! stretches across it rather than the whole of it: a few seconds of listening, without the
//! picture. The file is then played that much louder or quieter, the same all through, so its
//! own quiet and loud passages stay as they were mixed. A file is made louder only as far as
//! its loudest sample allows. What was measured is kept, so a file is measured once.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::thread;

use bsv_engine::{AudioDecoder, Decoded, Read, Source};

/// What files are brought to, in LUFS: the loudness of television (EBU R128 asks for −23).
const TARGET: f64 = -24.0;
/// No file is made louder or quieter than this, in dB.
const MOST_UP: f64 = 9.0;
const MOST_DOWN: f64 = 15.0;
/// Room kept above the loudest sample when a file is made louder, in dB.
const HEADROOM: f64 = 0.5;

/// The sound is measured at this rate, in two channels: what a stereo output plays.
const RATE: u32 = 48_000;
const STRETCHES: usize = 20;
const STRETCH_SECONDS: f64 = 15.0;

/// A file's loudness and its loudest sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level {
    /// Integrated loudness, LUFS.
    pub loudness: f64,
    /// The largest sample heard, 1.0 at full scale.
    pub peak: f32,
}

impl Level {
    /// How much louder (or, negative, quieter) to play it, in dB.
    pub fn gain_db(&self) -> f64 {
        let wanted = (TARGET - self.loudness).clamp(-MOST_DOWN, MOST_UP);
        if wanted <= 0.0 || self.peak <= 0.0 {
            return wanted;
        }
        let room = -20.0 * (self.peak as f64).log10() - HEADROOM;
        wanted.min(room.max(0.0))
    }
}

// ---- Measuring --------------------------------------------------------------------------------

/// A biquad filter, in the form BS.1770 gives its coefficients.
#[derive(Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Biquad {
    fn run(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// The ear's weighting ("K") for 48 kHz: a shelf that lifts the treble, then a high-pass.
fn k_weighting() -> [Biquad; 2] {
    [
        Biquad {
            b: [
                1.535_124_859_586_97,
                -2.691_696_189_406_38,
                1.198_392_810_852_85,
            ],
            a: [-1.690_659_293_182_41, 0.732_480_774_215_85],
            z: [0.0; 2],
        },
        Biquad {
            b: [1.0, -2.0, 1.0],
            a: [-1.990_047_454_833_98, 0.990_072_250_366_21],
            z: [0.0; 2],
        },
    ]
}

/// Gathers the mean square of each 0.4 s block (every 0.1 s) of weighted stereo sound.
pub struct Meter {
    filters: [[Biquad; 2]; 2],
    /// Weighted energy of each 0.1 s step not yet part of a full block.
    steps: Vec<f64>,
    step_energy: f64,
    step_count: usize,
    blocks: Vec<f64>,
    peak: f32,
}

const STEP: usize = (RATE / 10) as usize;

impl Default for Meter {
    fn default() -> Meter {
        Meter::new()
    }
}

impl Meter {
    pub fn new() -> Meter {
        Meter {
            filters: [k_weighting(), k_weighting()],
            steps: Vec::new(),
            step_energy: 0.0,
            step_count: 0,
            blocks: Vec::new(),
            peak: 0.0,
        }
    }

    /// A break in the sound (another stretch of the file follows): blocks do not span it.
    pub fn restart(&mut self) {
        self.filters = [k_weighting(), k_weighting()];
        self.steps.clear();
        self.step_energy = 0.0;
        self.step_count = 0;
    }

    /// Interleaved stereo samples.
    pub fn push(&mut self, samples: &[f32]) {
        for frame in samples.as_chunks::<2>().0 {
            let mut energy = 0.0;
            for (channel, &sample) in frame.iter().enumerate() {
                self.peak = self.peak.max(sample.abs());
                let [first, second] = &mut self.filters[channel];
                let weighted = second.run(first.run(sample as f64));
                energy += weighted * weighted;
            }
            self.step_energy += energy;
            self.step_count += 1;
            if self.step_count == STEP {
                self.steps.push(self.step_energy / STEP as f64);
                self.step_energy = 0.0;
                self.step_count = 0;
                if self.steps.len() >= 4 {
                    let n = self.steps.len();
                    self.blocks
                        .push(self.steps[n - 4..].iter().sum::<f64>() / 4.0);
                }
            }
        }
    }

    /// The loudness of everything heard, gated as BS.1770 says. `None` for silence.
    pub fn level(&self) -> Option<Level> {
        let loudness = |energy: f64| -0.691 + 10.0 * energy.log10();
        let mean = |blocks: &[f64]| blocks.iter().sum::<f64>() / blocks.len() as f64;
        let loud: Vec<f64> = self
            .blocks
            .iter()
            .copied()
            .filter(|&e| e > 0.0 && loudness(e) > -70.0)
            .collect();
        if loud.is_empty() {
            return None;
        }
        let relative = loudness(mean(&loud)) - 10.0;
        let kept: Vec<f64> = loud
            .into_iter()
            .filter(|&e| loudness(e) > relative)
            .collect();
        Some(Level {
            loudness: loudness(mean(&kept)),
            peak: self.peak,
        })
    }
}

/// Measure the file from twenty stretches across it. `None` if stopped.
fn measure(path: &str, stop: &AtomicBool) -> Result<Option<Level>, String> {
    let (mut source, duration) = Source::open_listening(path).map_err(|e| e.to_string())?;
    let mut decoder = AudioDecoder::open(&source, RATE, 2).map_err(|e| e.to_string())?;
    let mut meter = Meter::new();
    // A short file is heard whole.
    let starts: Vec<f64> = if duration <= STRETCHES as f64 * STRETCH_SECONDS * 1.5 {
        vec![0.0]
    } else {
        (0..STRETCHES)
            .map(|i| duration * (0.05 + 0.85 * i as f64 / (STRETCHES - 1) as f64))
            .collect()
    };
    let length = if starts.len() == 1 {
        duration.max(1.0)
    } else {
        STRETCH_SECONDS
    };
    for start in starts {
        if start > 0.0 {
            source.seek(start).map_err(|e| e.to_string())?;
            decoder.flush();
        }
        meter.restart();
        let mut heard = 0.0;
        let mut finished = false;
        while !finished && heard < length {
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
                        let seconds = samples.data.len() as f64 / 2.0 / RATE as f64;
                        // What a seek brought from before the stretch is not wanted.
                        if samples.pts + seconds <= start {
                            continue;
                        }
                        meter.push(samples.data);
                        heard += seconds;
                    }
                    Decoded::NeedsPacket => break,
                    Decoded::Finished => {
                        finished = true;
                        break;
                    }
                }
            }
        }
    }
    meter
        .level()
        .map(Some)
        .ok_or_else(|| "the file is silent".to_string())
}

/// Measure a file now, for the command line: its level, and what would be done with it.
pub fn examine(path: &str) -> Result<String, String> {
    let began = std::time::Instant::now();
    let level = measure(path, &AtomicBool::new(false))?.ok_or("stopped")?;
    Ok(format!(
        "{:.1} LUFS, peak {:.1} dBFS: played {} (measured in {:.1} s)",
        level.loudness,
        20.0 * (level.peak.max(1e-6) as f64).log10(),
        describe(level.gain_db()),
        began.elapsed().as_secs_f64()
    ))
}

// ---- Kept between runs ------------------------------------------------------------------------

fn read_kept(file: &Path) -> Option<Level> {
    let text = std::fs::read_to_string(file).ok()?;
    let mut numbers = text.split_whitespace().map(|n| n.parse::<f64>().ok());
    Some(Level {
        loudness: numbers.next()??,
        peak: numbers.next()?? as f32,
    })
}

/// The file's level: kept if the file has not changed since, otherwise measured now and kept.
fn level_of(path: &Path, cache: &Path, stop: &AtomicBool) -> Result<Option<Level>, String> {
    let name = crate::skips::kept_name(path, "level")
        .ok_or_else(|| "not a file on this machine".to_string())?;
    let kept = cache.join(name);
    if let Some(level) = read_kept(&kept) {
        return Ok(Some(level));
    }
    let text = path.to_str().ok_or("the path is not text")?;
    let Some(level) = measure(text, stop)? else {
        return Ok(None);
    };
    if std::fs::create_dir_all(cache).is_ok() {
        let _ = std::fs::write(&kept, format!("{} {}\n", level.loudness, level.peak));
        crate::skips::forget_oldest(cache, "level");
    }
    Ok(Some(level))
}

// ---- For one file being played ------------------------------------------------------------------

/// The level of the file playing, measured on a thread of its own.
pub struct Leveller {
    result: Option<Receiver<Result<Option<Level>, String>>>,
    stop: Arc<AtomicBool>,
    level: Option<Level>,
    news: Vec<String>,
}

impl Drop for Leveller {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Leveller {
    /// Begin measuring `path`, unless levelling is off; what is measured is kept in `cache`.
    pub fn new(path: &str, cache: PathBuf, on: bool) -> Leveller {
        let stop = Arc::new(AtomicBool::new(false));
        let mut leveller = Leveller {
            result: None,
            stop: stop.clone(),
            level: None,
            news: Vec::new(),
        };
        if on {
            leveller.start(path, cache);
        }
        leveller
    }

    /// Measure now, if that was not begun: levelling was just switched on.
    pub fn start(&mut self, path: &str, cache: PathBuf) {
        if self.result.is_some() || self.level.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let (path, stop) = (PathBuf::from(path), self.stop.clone());
        let spawned = thread::Builder::new()
            .name("loudness".into())
            .spawn(move || {
                let _ = tx.send(level_of(&path, &cache, &stop));
            });
        if spawned.is_ok() {
            self.result = Some(rx);
        }
    }

    /// Take the measurement if it has come. Says whether it just did.
    pub fn poll(&mut self) -> bool {
        let Some(result) = &self.result else {
            return false;
        };
        let outcome = match result.try_recv() {
            Ok(outcome) => outcome,
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.result = None;
                return false;
            }
        };
        self.result = None;
        match outcome {
            Ok(Some(level)) => {
                self.news.push(format!(
                    "Level:   {:.1} LUFS, peak {:.1} dBFS: played {}",
                    level.loudness,
                    20.0 * (level.peak.max(1e-6) as f64).log10(),
                    describe(level.gain_db()),
                ));
                self.level = Some(level);
                true
            }
            Ok(None) => false,
            Err(why) => {
                self.news.push(format!(
                    "Level:   the loudness could not be measured: {why}"
                ));
                false
            }
        }
    }

    /// Being measured still.
    pub fn measuring(&self) -> bool {
        self.result.is_some()
    }

    /// dB to play the file louder by (negative: quieter), once known.
    pub fn gain_db(&self) -> Option<f64> {
        self.level.map(|l| l.gain_db())
    }

    pub fn news(&mut self) -> Vec<String> {
        std::mem::take(&mut self.news)
    }
}

fn describe(db: f64) -> String {
    if db.abs() < 0.5 {
        "as it is".to_string()
    } else if db > 0.0 {
        format!("{db:.1} dB louder")
    } else {
        format!("{:.1} dB quieter", -db)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 1 kHz sine in both channels at `amplitude`, for `seconds`.
    fn tone(amplitude: f32, seconds: f64) -> Vec<f32> {
        let count = (seconds * RATE as f64) as usize;
        (0..count)
            .flat_map(|n| {
                let s = amplitude
                    * (std::f64::consts::TAU * 1000.0 * n as f64 / RATE as f64).sin() as f32;
                [s, s]
            })
            .collect()
    }

    #[test]
    fn a_full_scale_tone_measures_as_the_standard_says() {
        // BS.1770's own check: a 0 dBFS 1 kHz sine in one channel reads −3.01 LUFS; in both,
        // twice the energy, about 0.
        let mut meter = Meter::new();
        meter.push(&tone(1.0, 5.0));
        let level = meter.level().unwrap();
        assert!((level.loudness - 0.0).abs() < 0.2, "{}", level.loudness);
        let mut meter = Meter::new();
        meter.push(&tone(0.1, 5.0));
        assert!((meter.level().unwrap().loudness + 20.0).abs() < 0.2);
    }

    #[test]
    fn silence_has_no_level_and_quiet_gaps_do_not_pull_it_down() {
        let mut meter = Meter::new();
        meter.push(&vec![0.0; RATE as usize * 4]);
        assert!(meter.level().is_none());
        let mut meter = Meter::new();
        meter.push(&tone(0.1, 5.0));
        meter.push(&vec![0.0; RATE as usize * 20]);
        assert!((meter.level().unwrap().loudness + 20.0).abs() < 0.2);
    }

    #[test]
    fn louder_only_as_far_as_the_peak_allows() {
        let quiet = Level {
            loudness: -30.0,
            peak: 0.5,
        };
        // 6 dB wanted; the peak at −6 dBFS leaves 5.5.
        assert!((quiet.gain_db() - 5.52).abs() < 0.05);
        let loud = Level {
            loudness: -14.0,
            peak: 1.0,
        };
        assert_eq!(loud.gain_db(), -10.0);
        let at_target = Level {
            loudness: -24.0,
            peak: 1.0,
        };
        assert_eq!(at_target.gain_db(), 0.0);
        let very_quiet = Level {
            loudness: -50.0,
            peak: 0.01,
        };
        assert_eq!(very_quiet.gain_db(), MOST_UP);
    }
}

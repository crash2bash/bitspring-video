//! The sleep timer: playback stops after the file playing, or after so many minutes, the
//! sound fading out over the last seconds. It pauses rather than closes, so that the film is
//! there to go on with.

use std::time::{Duration, Instant};

use serde::Serialize;

/// The sound fades out over this long before the stop.
const FADE: f64 = 20.0;

/// What was asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Asked {
    Off,
    /// When the file playing ends: the next does not start by itself.
    EndOfFile,
    Minutes(u32),
}

impl Asked {
    /// "off", "end", or a number of minutes.
    pub fn parse(text: &str) -> Option<Asked> {
        match text.trim() {
            "off" => Some(Asked::Off),
            "end" => Some(Asked::EndOfFile),
            minutes => minutes
                .parse::<u32>()
                .ok()
                .filter(|m| (1..=600).contains(m))
                .map(Asked::Minutes),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Set {
    EndOfFile,
    /// The file it was set for has ended: nothing starts by itself until another is opened.
    Held,
    At(Instant),
}

/// What playback should do now, as the timer sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tick {
    /// How loud, as a share of the volume set: 1 until the last seconds.
    pub fade: f32,
    /// The time is up: pause now.
    pub pause: bool,
}

/// What the interface is told while the timer runs.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SleepState {
    /// "end" (after this file) or "time".
    pub kind: &'static str,
    /// Whole seconds left; for "end", of the file.
    pub left: f64,
}

#[derive(Default)]
pub struct Sleep {
    set: Option<Set>,
}

impl Sleep {
    pub fn ask(&mut self, asked: Asked) {
        self.set = match asked {
            Asked::Off => None,
            Asked::EndOfFile => Some(Set::EndOfFile),
            Asked::Minutes(m) => Some(Set::At(Instant::now() + Duration::from_secs(m as u64 * 60))),
        };
    }

    /// Whether the file after this one is kept from starting by itself.
    pub fn holds_next(&self) -> bool {
        matches!(self.set, Some(Set::EndOfFile | Set::Held))
    }

    /// Another file was opened: one held at its end is let go.
    pub fn opened(&mut self) {
        if self.set == Some(Set::Held) {
            self.set = None;
        }
    }

    /// Seconds until the stop, from where playback is.
    fn left(&self, position: f64, duration: f64) -> Option<f64> {
        match self.set? {
            Set::EndOfFile => (duration > 0.0).then(|| (duration - position).max(0.0)),
            Set::Held => None,
            Set::At(when) => Some(when.saturating_duration_since(Instant::now()).as_secs_f64()),
        }
    }

    /// Called a few times a second with where playback is (`playing`: a file is open).
    pub fn tick(
        &mut self,
        playing: bool,
        position: f64,
        duration: f64,
        ended: bool,
        paused: bool,
    ) -> Tick {
        let quiet = Tick {
            fade: 1.0,
            pause: false,
        };
        match self.set {
            None | Some(Set::Held) => quiet,
            Some(Set::EndOfFile) if !playing => {
                self.set = None;
                quiet
            }
            // The file has ended: the timer has done its work, and holds the next one back.
            Some(Set::EndOfFile) if ended => {
                self.set = Some(Set::Held);
                quiet
            }
            Some(Set::EndOfFile) => Tick {
                fade: fade(self.left(position, duration)),
                pause: false,
            },
            Some(Set::At(when)) if Instant::now() >= when => {
                self.set = None;
                Tick {
                    fade: 1.0,
                    pause: playing && !paused && !ended,
                }
            }
            Some(Set::At(_)) => Tick {
                fade: fade(self.left(position, duration)),
                pause: false,
            },
        }
    }

    pub fn state(&self, position: f64, duration: f64) -> Option<SleepState> {
        let kind = match self.set? {
            Set::EndOfFile => "end",
            Set::Held => return None,
            Set::At(_) => "time",
        };
        Some(SleepState {
            kind,
            left: self.left(position, duration).unwrap_or(0.0).ceil(),
        })
    }
}

fn fade(left: Option<f64>) -> f32 {
    left.map_or(1.0, |left| (left / FADE).clamp(0.0, 1.0) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_can_be_asked() {
        assert_eq!(Asked::parse("30"), Some(Asked::Minutes(30)));
        assert_eq!(Asked::parse("end"), Some(Asked::EndOfFile));
        assert_eq!(Asked::parse("off"), Some(Asked::Off));
        assert_eq!(Asked::parse("0"), None);
        assert_eq!(Asked::parse("soon"), None);
    }

    #[test]
    fn after_this_file_the_sound_fades_at_its_end_and_the_next_waits() {
        let mut sleep = Sleep::default();
        sleep.ask(Asked::EndOfFile);
        assert!(sleep.holds_next());
        assert_eq!(sleep.tick(true, 600.0, 1400.0, false, false).fade, 1.0);
        assert_eq!(sleep.tick(true, 1390.0, 1400.0, false, false).fade, 0.5);
        assert_eq!(sleep.state(1390.0, 1400.0).unwrap().left, 10.0);
        let at_end = sleep.tick(true, 1400.0, 1400.0, true, false);
        assert_eq!((at_end.fade, at_end.pause), (1.0, false));
        assert!(sleep.state(0.0, 0.0).is_none());
        // Still held while the ended file stays open; let go when another opens.
        sleep.tick(true, 1400.0, 1400.0, true, false);
        assert!(sleep.holds_next());
        sleep.opened();
        assert!(!sleep.holds_next());
    }

    #[test]
    fn minutes_run_out_into_a_pause() {
        let mut sleep = Sleep::default();
        sleep.ask(Asked::Minutes(30));
        let early = sleep.tick(true, 10.0, 1400.0, false, false);
        assert_eq!((early.fade, early.pause), (1.0, false));
        sleep.set = Some(Set::At(Instant::now() + Duration::from_secs(5)));
        assert!(sleep.tick(true, 10.0, 1400.0, false, false).fade < 0.3);
        sleep.set = Some(Set::At(Instant::now()));
        let up = sleep.tick(true, 10.0, 1400.0, false, false);
        assert_eq!((up.fade, up.pause), (1.0, true));
        assert!(sleep.state(10.0, 1400.0).is_none());
    }
}

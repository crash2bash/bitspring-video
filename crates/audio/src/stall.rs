//! Noticing an output that has stopped taking sound.
//!
//! An output that goes away usually says so: writing to it fails. Not always. Android's
//! `AudioTrack` rebuilds itself when the television renegotiates HDMI (as it does when the
//! picture switches to HDR or to another refresh rate), and the rebuilt track may take
//! nothing more without a single write failing. The player's clock is told by what the
//! output has taken, so it then stands still for ever. Such an output is treated as gone.

use std::time::{Duration, Instant};

/// Watches how much an output has taken while it is meant to be playing with sound waiting.
#[derive(Debug, Default)]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) struct StallWatch {
    /// What had been taken, and since when it has not moved.
    still: Option<(u64, Instant)>,
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
impl StallWatch {
    /// How long an output may take nothing before it counts as gone: longer than a television
    /// takes to renegotiate HDMI (a second or two), and longer than a track takes to fill
    /// before it starts.
    pub(crate) const PATIENCE: Duration = Duration::from_secs(3);

    /// Look again. `taken`: frames the output has taken so far, when it is meant to be playing
    /// and has been handed sound it has not taken yet; `None` otherwise (paused, emptied, or
    /// everything handed over has been played), which starts the watch over. Returns how long
    /// the output has taken nothing, once that is longer than [`PATIENCE`](Self::PATIENCE).
    pub(crate) fn look(&mut self, taken: Option<u64>, now: Instant) -> Option<Duration> {
        let Some(taken) = taken else {
            self.still = None;
            return None;
        };
        match self.still {
            Some((before, since)) if before == taken => {
                let still = now.saturating_duration_since(since);
                (still > Self::PATIENCE).then_some(still)
            }
            _ => {
                self.still = Some((taken, now));
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOMENT: Duration = Duration::from_millis(500);

    #[test]
    fn an_output_that_keeps_taking_is_never_stalled() {
        let mut watch = StallWatch::default();
        let start = Instant::now();
        for step in 0..40u64 {
            assert_eq!(
                watch.look(Some(step * 24_000), start + MOMENT * step as u32),
                None
            );
        }
    }

    #[test]
    fn an_output_that_stops_taking_is_stalled_after_the_patience() {
        let mut watch = StallWatch::default();
        let start = Instant::now();
        assert_eq!(watch.look(Some(1_000), start), None);
        assert_eq!(watch.look(Some(1_000), start + StallWatch::PATIENCE), None);
        let later = start + StallWatch::PATIENCE + MOMENT;
        assert_eq!(
            watch.look(Some(1_000), later),
            Some(StallWatch::PATIENCE + MOMENT)
        );
    }

    #[test]
    fn a_pause_or_an_empty_output_starts_the_watch_over() {
        let mut watch = StallWatch::default();
        let start = Instant::now();
        assert_eq!(watch.look(Some(0), start), None);
        assert_eq!(watch.look(None, start + StallWatch::PATIENCE), None);
        // Playing again: the patience counts from here, not from before the pause.
        let again = start + StallWatch::PATIENCE + MOMENT;
        assert_eq!(watch.look(Some(0), again), None);
        assert_eq!(watch.look(Some(0), again + MOMENT), None);
        assert!(
            watch
                .look(Some(0), again + StallWatch::PATIENCE + MOMENT)
                .is_some()
        );
    }

    #[test]
    fn taking_again_after_a_while_starts_the_watch_over() {
        let mut watch = StallWatch::default();
        let start = Instant::now();
        assert_eq!(watch.look(Some(0), start), None);
        assert_eq!(watch.look(Some(0), start + StallWatch::PATIENCE), None);
        // It moved just in time.
        let moved = start + StallWatch::PATIENCE + MOMENT;
        assert_eq!(watch.look(Some(1_536), moved), None);
        assert_eq!(watch.look(Some(1_536), moved + MOMENT), None);
    }
}

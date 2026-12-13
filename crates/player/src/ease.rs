//! When to ask less of the renderer: the GPU keeps missing refreshes of the display.
//!
//! A refresh missed now and then is the system's doing as often as the renderer's (measured
//! on an M4 Max at 120 Hz: three to six in half a minute of 4K film, nearly all of them at
//! refreshes with a fifth of a millisecond of drawing to do). A GPU that cannot draw a
//! picture in the time it has misses one for every picture instead: a fifth of all
//! refreshes for a film on a 120 Hz display, and more for anything faster. That is told
//! apart here, over a few seconds, so that a hitch (a shader compiled in the middle of a
//! film, another program busy for a moment) changes nothing.

/// Seconds of playing that are judged together.
const STRETCH: f64 = 2.0;
/// The share of a stretch's refreshes that have to be missed for it to count as behind.
const BEHIND: f64 = 0.05;
/// This many stretches behind, one after another, and the GPU is not keeping up.
const RUNNING: u32 = 3;

/// Counts refreshes missed while a film plays, and says when they are too many.
#[derive(Debug, Default)]
pub struct KeepingUp {
    drawn: u32,
    missed: u32,
    behind: u32,
}

impl KeepingUp {
    /// Start counting afresh: the renderer was just asked for something else.
    pub fn reset(&mut self) {
        *self = KeepingUp::default();
    }

    /// One refresh was drawn for, and `missed` more went by while it was being drawn, on a
    /// display of `refresh_hz`. True when less is to be asked of the renderer; counting
    /// then starts afresh.
    pub fn refresh(&mut self, missed: u32, refresh_hz: f64) -> bool {
        self.drawn += 1;
        self.missed = self.missed.saturating_add(missed);
        let passed = self.drawn + self.missed;
        if f64::from(passed) < STRETCH * refresh_hz.max(1.0) {
            return false;
        }
        if f64::from(self.missed) >= BEHIND * f64::from(passed) {
            self.behind += 1;
        } else {
            self.behind = 0;
        }
        self.drawn = 0;
        self.missed = 0;
        if self.behind >= RUNNING {
            self.reset();
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Play `seconds` on a 120 Hz display, missing a refresh at every `every`-th one drawn.
    fn play(k: &mut KeepingUp, seconds: f64, every: u32) -> bool {
        let mut passed = 0.0;
        let mut i = 0u32;
        while passed < seconds * 120.0 {
            i += 1;
            let missed = u32::from(every > 0 && i.is_multiple_of(every));
            passed += 1.0 + f64::from(missed);
            if k.refresh(missed, 120.0) {
                return true;
            }
        }
        false
    }

    #[test]
    fn a_gpu_that_keeps_up_is_left_alone() {
        let mut k = KeepingUp::default();
        assert!(!play(&mut k, 600.0, 0));
        // The odd refresh the system misses: one in six hundred.
        assert!(!play(&mut k, 600.0, 600));
    }

    #[test]
    fn a_miss_for_every_picture_is_too_many() {
        // A film on 120 Hz, each new picture late for its refresh: one of every four drawn.
        let mut k = KeepingUp::default();
        assert!(play(&mut k, 10.0, 4));
    }

    #[test]
    fn it_takes_a_few_seconds_to_say_so() {
        let mut k = KeepingUp::default();
        assert!(!play(&mut k, 4.0, 4));
        assert!(play(&mut k, 3.0, 4));
    }

    #[test]
    fn a_hitch_is_not_a_gpu_too_slow() {
        let mut k = KeepingUp::default();
        for _ in 0..20 {
            // A tenth of a second lost at once (a shader compiled, say), then ten good seconds.
            assert!(!k.refresh(12, 120.0));
            assert!(!play(&mut k, 10.0, 0));
        }
        // And two bad stretches with a good one after them count for nothing.
        assert!(!play(&mut k, 4.0, 4));
        assert!(!play(&mut k, 2.5, 0));
        assert!(!play(&mut k, 4.0, 4));
    }

    #[test]
    fn counting_starts_afresh_once_said() {
        let mut k = KeepingUp::default();
        assert!(play(&mut k, 10.0, 4));
        assert!(!play(&mut k, 4.0, 4));
    }
}

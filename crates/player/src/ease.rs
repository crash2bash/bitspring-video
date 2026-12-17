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

/// Fewer pictures between two than this for each of the film's own, and none are drawn: a
/// film at 24 shown as 30 moves no more evenly than it does as it is.
const WORTH_DRAWING: f64 = 1.5;
/// The share of a refresh a picture may take the GPU for one to be drawn at every refresh.
const ROOM: f64 = 0.8;

/// Where a picture is drawn for the moment of each refresh (see `motion`) and the GPU is
/// not keeping up: at every which refresh to draw one from here, the one before standing
/// meanwhile. `every` is what it was drawn at, `gpu_ms` what one took, `refresh_hz` the
/// display's rate and `pictures_a_second` the film's. `None`: not often enough to be worth
/// drawing any; the film's pictures are then shown as they are.
pub fn ease_motion(
    every: u32,
    gpu_ms: f64,
    refresh_hz: f64,
    pictures_a_second: f64,
) -> Option<u32> {
    if refresh_hz <= 0.0 || pictures_a_second <= 0.0 {
        return None;
    }
    // One step at least; and straight to what the time a picture takes asks for, where that
    // is known to be more.
    let needed = (gpu_ms.max(0.0) * refresh_hz / 1000.0 / ROOM)
        .ceil()
        .min(64.0) as u32;
    let next = (every.max(1) + 1).max(needed);
    (refresh_hz / f64::from(next) >= WORTH_DRAWING * pictures_a_second).then_some(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_film_on_a_fast_display_is_drawn_at_every_second_refresh_before_being_given_up() {
        // 24 pictures a second on 120 Hz: 60 drawn, then 40, then none (30 is not worth it).
        assert_eq!(ease_motion(1, 9.0, 120.0, 23.976), Some(2));
        assert_eq!(ease_motion(2, 9.0, 120.0, 23.976), Some(3));
        assert_eq!(ease_motion(3, 9.0, 120.0, 23.976), None);
        // A picture that takes two refreshes and a half goes straight to every third.
        assert_eq!(ease_motion(1, 20.0, 120.0, 23.976), Some(3));
        // On a display at 60 there is no half to fall back to.
        assert_eq!(ease_motion(1, 18.0, 60.0, 23.976), None);
        // 25 on 100 Hz: 50 drawn, and no further.
        assert_eq!(ease_motion(1, 11.0, 100.0, 25.0), Some(2));
        assert_eq!(ease_motion(2, 11.0, 100.0, 25.0), None);
        assert_eq!(ease_motion(1, 5.0, 0.0, 24.0), None);
    }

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

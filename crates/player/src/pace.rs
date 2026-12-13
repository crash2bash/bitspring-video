//! The moment each refresh of the display is drawn for, kept in even steps.
//!
//! The sound's clock says what is due now, but read once for every refresh it is uneven: the
//! loop wakes a millisecond or two early or late, and the sound device's own time is read
//! between two of its reports. Measured on a 120 Hz display, the time asked for moved on by
//! anything from 5 to 12 ms where a refresh lasts 8.33, which is enough to send a film's
//! frame to the screen for four refreshes and the next for six where each should have five.
//!
//! So the time asked for goes on by exactly one refresh at a time, and the clock only
//! steers it: a small share of the difference between the two is taken up at every
//! refresh. A refresh that was missed (the clock is a whole step ahead, and still is at the
//! next reading) is followed in whole steps, so the pictures keep their places among the
//! refreshes.

/// Of the difference from the clock, the share taken up at each refresh once the pace is
/// found. One part in 64 turns a millisecond of unevenness into less than a tenth of one,
/// and lets a display that runs a thousandth off its stated rate (59.94 Hz called 60)
/// trail the sound by a twentieth of a refresh, which is under a millisecond.
const SHARE: f64 = 1.0 / 64.0;

/// The clock is followed in whole steps once it is this much of a step away: more than its
/// own unevenness (under half a step), less than the whole step a missed refresh makes.
const SLIP: f64 = 0.75;

/// This many steps away the clock has gone somewhere else, and the pace starts over there.
const LOST: f64 = 6.0;

/// Keeps the time pictures are drawn for in step with the display.
#[derive(Debug, Default)]
pub struct Pacer {
    /// The moment the last refresh was drawn for, when the pace is being kept.
    last: Option<f64>,
    /// Refreshes drawn since the pace started over: the first of them find its place, each
    /// counting as much as the ones before it.
    kept: u32,
    /// For how many refreshes running the clock has been most of a step away.
    away: u32,
}

impl Pacer {
    /// Start over at the next refresh: time stood still, or went somewhere else.
    pub fn reset(&mut self) {
        *self = Pacer::default();
    }

    /// The moment to draw this refresh for. `clock` is what the sound says is due at it,
    /// and `step` what one refresh is worth in the film's time.
    pub fn moment(&mut self, clock: f64, step: f64) -> f64 {
        let Some(last) = self.last.filter(|_| step > 0.0) else {
            return self.start(clock);
        };
        let mut next = last + step;
        let mut off = clock - next;
        if off.abs() > LOST * step {
            return self.start(clock);
        }
        if off.abs() > SLIP * step {
            self.away = self.away.saturating_add(1);
            if self.away == 1 {
                // Once is the loop woken late, with the pictures in line for the display
                // covering for it: the next reading is back in its place. A refresh that
                // was missed is still a step away then.
                self.last = Some(next);
                return next;
            }
            let steps = (off / step).round() * step;
            next += steps;
            off -= steps;
            // Still away after that: the clock is going at another pace, to be found anew.
            if self.away > 3 {
                self.kept = 0;
            }
        } else {
            self.away = 0;
        }
        self.kept = self.kept.saturating_add(1);
        let share = (1.0 / f64::from(self.kept + 1)).max(SHARE);
        let moment = next + off * share;
        self.last = Some(moment);
        moment
    }

    fn start(&mut self, clock: f64) -> f64 {
        self.last = Some(clock);
        self.kept = 0;
        self.away = 0;
        clock
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: f64 = 1.0 / 120.0;

    /// Unevenness of up to `by` seconds either way, the same on every run.
    fn uneven(i: u32, by: f64) -> f64 {
        let x = (f64::from(i) * 12.9898).sin() * 43758.5453;
        (x - x.floor() - 0.5) * 2.0 * by
    }

    fn steps(moments: &[f64]) -> Vec<f64> {
        moments.windows(2).map(|w| w[1] - w[0]).collect()
    }

    #[test]
    fn an_even_clock_is_left_as_it_is() {
        let mut pacer = Pacer::default();
        for i in 0..500 {
            let clock = 10.0 + f64::from(i) * STEP;
            assert!((pacer.moment(clock, STEP) - clock).abs() < 1e-9);
        }
    }

    #[test]
    fn an_uneven_clock_gives_even_steps() {
        let mut pacer = Pacer::default();
        let moments: Vec<f64> = (0..2000)
            .map(|i| pacer.moment(f64::from(i) * STEP + uneven(i, 0.003), STEP))
            .collect();
        // Once the pace is found: steps within a tenth of a millisecond of the display's,
        // where the clock's own were up to six milliseconds out.
        for step in &steps(&moments)[200..] {
            assert!((step - STEP).abs() < 0.0001, "step of {step}");
        }
        // And the sound is not left: the time drawn for stays within a millisecond of it.
        for (i, moment) in moments.iter().enumerate().skip(200) {
            assert!((moment - i as f64 * STEP).abs() < 0.001);
        }
    }

    #[test]
    fn the_pace_is_found_within_a_few_refreshes() {
        // The first reading is the worst the clock gives: three milliseconds late.
        let mut pacer = Pacer::default();
        let mut moment = pacer.moment(0.003, STEP);
        for i in 1..40 {
            moment = pacer.moment(f64::from(i) * STEP, STEP);
        }
        assert!((moment - 39.0 * STEP).abs() < 0.0002);
    }

    #[test]
    fn a_missed_refresh_is_followed_by_a_whole_step() {
        let mut pacer = Pacer::default();
        let mut clock = 0.0;
        let mut moments = Vec::new();
        for i in 0..650 {
            // One refresh in a hundred takes the time of two.
            clock += if i % 100 == 99 { 2.0 * STEP } else { STEP };
            moments.push(pacer.moment(clock + uneven(i, 0.002), STEP));
        }
        for step in &steps(&moments)[100..] {
            let whole = (step / STEP).round();
            assert!(whole == 1.0 || whole == 2.0);
            assert!((step - whole * STEP).abs() < 0.0002, "step of {step}");
        }
        assert!((moments[649] - clock).abs() < 0.001);
    }

    #[test]
    fn a_reading_taken_late_moves_nothing() {
        let mut pacer = Pacer::default();
        let moments: Vec<f64> = (0..600)
            .map(|i| {
                // One reading in a hundred is taken seven milliseconds late; the refresh
                // it was for is shown all the same, and the next is read on time.
                let late = if i % 100 == 50 { 0.007 } else { 0.0 };
                pacer.moment(f64::from(i) * STEP + late, STEP)
            })
            .collect();
        for step in &steps(&moments) {
            assert!((step - STEP).abs() < 0.00001, "step of {step}");
        }
    }

    #[test]
    fn a_display_slightly_off_its_rate_is_followed() {
        // The display is called 120 Hz and refreshes 119.88 times a second: the clock moves
        // on a thousandth more at each refresh than the step that is asked for.
        let mut pacer = Pacer::default();
        let real = STEP * 1.001;
        let moments: Vec<f64> = (0..6000)
            .map(|i| pacer.moment(f64::from(i) * real + uneven(i, 0.002), STEP))
            .collect();
        for step in &steps(&moments)[1000..] {
            assert!((step - real).abs() < 0.0001);
        }
        let behind = 5999.0 * real - moments[5999];
        assert!((0.0..0.001).contains(&behind), "{behind} behind");
    }

    #[test]
    fn a_clock_gone_elsewhere_is_taken_up_there() {
        let mut pacer = Pacer::default();
        for i in 0..100 {
            pacer.moment(f64::from(i) * STEP, STEP);
        }
        assert_eq!(pacer.moment(300.0, STEP), 300.0);
        assert_eq!(pacer.moment(2.0, STEP), 2.0);
    }

    #[test]
    fn a_clock_that_stands_still_is_not_run_past() {
        let mut pacer = Pacer::default();
        for i in 0..100 {
            pacer.moment(f64::from(i) * STEP, STEP);
        }
        let stood = 99.0 * STEP;
        // By one step, the once: it might have been the loop that was late.
        assert!(pacer.moment(stood, STEP) - stood < STEP * 1.01);
        for _ in 0..50 {
            assert!((pacer.moment(stood, STEP) - stood).abs() < STEP * 0.3);
        }
        // And it is taken up again as soon as it goes on.
        let mut moment = 0.0;
        for i in 1..=60 {
            moment = pacer.moment(stood + f64::from(i) * STEP, STEP);
        }
        assert!((moment - (stood + 60.0 * STEP)).abs() < 0.0003);
    }

    #[test]
    fn another_speed_is_another_step() {
        let mut pacer = Pacer::default();
        let step = STEP * 1.5;
        let moments: Vec<f64> = (0..600)
            .map(|i| pacer.moment(f64::from(i) * step + uneven(i, 0.002), step))
            .collect();
        for s in &steps(&moments)[200..] {
            assert!((s - step).abs() < 0.0001);
        }
    }
}

//! Which refresh rate suits a film.
//!
//! A display that refreshes a whole number of times for each picture shows every picture for
//! the same length of time. One that does not has to give some pictures a refresh more than
//! others (24 pictures a second on 60 Hz: two refreshes, then three), which is seen as a
//! stutter in every slow pan. Where the display has a rate that is a whole multiple of the
//! film's, it can be driven at that one for as long as the film plays.
//!
//! The renderer has a wider idea of "a whole number" than this module does: it shows
//! pictures whole, unmixed, wherever the refreshes for one are within half a part in a
//! hundred of a whole number (`WHOLE_WITHIN` in the engine's `bsv.c`). That takes in film
//! at 23.976 on a 120.00 Hz display, where one picture in a thousand still gets a refresh
//! too many. That one refresh is what changing the display's rate is for, so here 120.00 is
//! not a multiple of 23.976, and only 119.88 is.

/// How far a rate may be from a whole multiple of the film's, as a share of it, and still
/// be taken for one. Rates come from the system rounded to two decimals at best (23.98 for
/// 24000/1001, which is 1.7 parts in ten thousand out), and the rates that must be told
/// apart are a whole part in a thousand from each other (24 and 23.976).
pub const MATCH_WITHIN: f64 = 0.0003;

/// How far above the rate it runs at now a rate may be and still count as no faster: the
/// same rate read twice differs by less, the next one up by much more.
const NO_FASTER_WITHIN: f64 = 0.002;

/// How many refreshes each picture of a film at `fps` gets on a display at `rate`, when
/// that is a whole number of them.
pub fn refreshes(fps: f64, rate: f64) -> Option<u32> {
    if !(fps.is_finite() && rate.is_finite() && fps > 1.0 && rate > 1.0) {
        return None;
    }
    let each = rate / fps;
    let whole = each.round();
    (whole >= 1.0 && (each - whole).abs() <= whole * MATCH_WITHIN).then_some(whole as u32)
}

/// The rate to drive the display at for a film of `fps` pictures a second: `current` when
/// that suits it already, or else one of `rates` (those the display has at its present
/// size); `None` when no rate is a whole multiple of the film's.
///
/// Of several that suit, the fastest that is no faster than `current`: the connection is
/// known to carry that much at the colour depth in use, and what is drawn over the film
/// (the controls, the pointer) stays as smooth as it can. Only when every one that suits
/// is faster is the slowest of those taken.
pub fn choose(fps: f64, rates: &[f64], current: f64) -> Option<f64> {
    if refreshes(fps, current).is_some() {
        return Some(current);
    }
    let suits = |rate: &&f64| refreshes(fps, **rate).is_some();
    let no_faster = |rate: &&f64| **rate <= current * (1.0 + NO_FASTER_WITHIN);
    rates
        .iter()
        .filter(suits)
        .filter(no_faster)
        .copied()
        .reduce(f64::max)
        .or_else(|| {
            rates
                .iter()
                .filter(suits)
                .filter(|rate| !no_faster(rate))
                .copied()
                .reduce(f64::min)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILM: f64 = 24000.0 / 1001.0;
    const NTSC: f64 = 30000.0 / 1001.0;
    /// What a television over HDMI 2.1 offers, as the system reports it.
    const TELEVISION: [f64; 11] = [
        23.98, 24.0, 25.0, 29.97, 30.0, 50.0, 59.94, 60.0, 100.0, 119.88, 120.0,
    ];
    /// A computer monitor: whole rates only.
    const MONITOR: [f64; 8] = [24.0, 25.0, 30.0, 50.0, 60.0, 100.0, 120.0, 240.0];

    #[test]
    fn film_at_23_976_takes_the_fastest_multiple_the_display_runs_at() {
        assert_eq!(choose(FILM, &TELEVISION, 120.0), Some(119.88));
        // From 60 Hz nothing faster is asked of the connection than it carries now.
        assert_eq!(choose(FILM, &TELEVISION, 60.0), Some(23.98));
        let with_double = [23.976, 24.0, 47.952, 48.0, 59.94, 60.0];
        assert_eq!(choose(FILM, &with_double, 60.0), Some(47.952));
    }

    #[test]
    fn film_at_24_takes_120_48_or_24() {
        assert_eq!(
            choose(24.0, &[24.0, 48.0, 50.0, 60.0, 120.0], 60.0),
            Some(48.0)
        );
        assert_eq!(choose(24.0, &[24.0, 50.0, 60.0], 60.0), Some(24.0));
        assert_eq!(choose(24.0, &[24.0, 100.0, 120.0], 100.0), Some(24.0));
    }

    #[test]
    fn television_at_25_and_50_takes_100_or_50() {
        assert_eq!(choose(25.0, &MONITOR, 120.0), Some(100.0));
        assert_eq!(choose(50.0, &MONITOR, 120.0), Some(100.0));
        assert_eq!(choose(25.0, &MONITOR, 60.0), Some(50.0));
        assert_eq!(choose(50.0, &MONITOR, 60.0), Some(50.0));
    }

    #[test]
    fn video_at_29_97_and_59_94_takes_59_94_or_119_88() {
        assert_eq!(choose(NTSC, &TELEVISION, 60.0), Some(59.94));
        assert_eq!(choose(2.0 * NTSC, &TELEVISION, 60.0), Some(59.94));
        assert_eq!(choose(NTSC, &TELEVISION, 120.0), Some(119.88));
        assert_eq!(choose(2.0 * NTSC, &TELEVISION, 120.0), Some(119.88));
    }

    #[test]
    fn a_rate_that_suits_already_is_kept() {
        assert_eq!(choose(24.0, &MONITOR, 120.0), Some(120.0));
        assert_eq!(choose(30.0, &MONITOR, 240.0), Some(240.0));
        assert_eq!(choose(FILM, &TELEVISION, 119.88), Some(119.88));
        // Even one the list does not have, such as a rate measured rather than reported.
        assert_eq!(choose(60.0, &MONITOR, 119.9999), Some(119.9999));
    }

    #[test]
    fn a_whole_rate_is_no_multiple_of_film_at_23_976() {
        // The renderer shows these pictures whole (five refreshes each, a sixth every
        // forty seconds): within its half a part in a hundred, but not within ours.
        let each = 120.0 / FILM;
        assert!((each - each.round()).abs() <= each.round() * 0.005);
        assert_eq!(refreshes(FILM, 120.0), None);
        assert_eq!(refreshes(FILM, 24.0), None);
        assert_eq!(refreshes(24.0, 119.88), None);
        assert_eq!(choose(FILM, &MONITOR, 120.0), None);
        assert_eq!(choose(2.0 * NTSC, &MONITOR, 60.0), None);
    }

    #[test]
    fn a_rate_reported_to_two_decimals_is_still_its_film() {
        assert_eq!(refreshes(FILM, 23.98), Some(1));
        assert_eq!(refreshes(FILM, 47.95), Some(2));
        assert_eq!(refreshes(FILM, 119.88), Some(5));
        assert_eq!(refreshes(NTSC, 59.94), Some(2));
        assert_eq!(refreshes(2.0 * NTSC, 119.88), Some(2));
        assert_eq!(refreshes(25.0, 100.0), Some(4));
    }

    #[test]
    fn a_faster_rate_is_taken_only_for_want_of_any_other() {
        assert_eq!(choose(24.0, &[50.0, 60.0, 120.0, 240.0], 50.0), Some(120.0));
        assert_eq!(choose(25.0, &[30.0, 50.0, 60.0, 100.0], 30.0), Some(50.0));
    }

    #[test]
    fn a_display_slower_than_the_film_does_not_suit_it() {
        assert_eq!(refreshes(50.0, 25.0), None);
        assert_eq!(choose(50.0, &[24.0, 25.0, 30.0], 30.0), None);
    }

    #[test]
    fn nonsense_suits_nothing() {
        assert_eq!(choose(0.0, &MONITOR, 60.0), None);
        assert_eq!(choose(f64::NAN, &MONITOR, 60.0), None);
        assert_eq!(choose(24.0, &[], 60.0), None);
        assert_eq!(choose(24.0, &[0.0, f64::INFINITY], 0.0), None);
    }
}

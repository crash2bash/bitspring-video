//! How smooth the movement is made, when pictures are drawn for the moments between a
//! video's own.
//!
//! Between two pictures of a film the renderer can draw the picture of any moment
//! ([`bsv_engine::Gpu::set_motion`]). Drawn for exactly the moment each refresh of the
//! display falls on, a pan glides as evenly as the display can show it, and a film at 24
//! pictures a second looks like video at 120: the "soap opera" look, which some want and
//! many do not. Drawn nearer to the film's own pictures than time has really moved, some of
//! the film's step stays, and with it the look of film; the judder of a slow pan still goes.
//! The curve here is that choice, handed to the renderer once and read by it at every
//! refresh.

/// How many even steps of the way from one picture to the next the curve is given at.
pub const STEPS: usize = 16;

/// The moment drawn for the true moment `t`: both from 0 (the first of two pictures) to 1
/// (the second). `smoothness` runs from 0 (the film as it is: each picture held until the
/// next) to 1 (every moment its own picture).
///
/// Whatever the shape, it must start at 0, end at 1 and never run backwards, or the
/// picture would jump or move against its own movement.
pub fn moment_drawn(t: f64, smoothness: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    let smoothness = smoothness.clamp(0.0, 1.0);
    if smoothness <= 0.0 {
        // The film as it is: the first picture until the second is due.
        return if t < 1.0 { 0.0 } else { 1.0 };
    }
    // An S: slow away from the first picture, quick through the middle, slow into the
    // second. What moves then rests a little at each of the film's own pictures, which is
    // the film's step, and glides from one to the next instead of jumping, which is what
    // takes the judder out of a pan. The less smooth, the longer the rest and the quicker
    // the glide. It also keeps most of what is drawn close to a picture of the film's,
    // where a movement found wrongly shows least.
    //
    // t^p against (1-t)^p is the same seen from either picture, a straight line at p = 1
    // and ever nearer a single step in the middle as p grows. At 24 pictures a second on a
    // display at 120 the four refreshes between two pictures draw 0.20, 0.40, 0.60, 0.80
    // of the way at the smoothest; 0.12, 0.36, 0.64, 0.88 at 0.7; 0.03, 0.27, 0.73, 0.97
    // at 0.4.
    //
    // Reckoned as 1 / (1 + ((1-t)/t)^p): the two powers themselves come to nothing at a
    // smoothness near 0 (p in the thousands), and nothing over nothing is no moment at all.
    if t <= 0.0 || t >= 1.0 {
        return t;
    }
    let steepness = 1.0 / smoothness;
    1.0 / (1.0 + (steepness * ((1.0 - t) / t).ln()).exp())
}

/// The curve for the renderer: [`moment_drawn`] at [`STEPS`] even steps and both ends.
pub fn curve(smoothness: f64) -> [f32; STEPS + 1] {
    let mut steps = [0.0; STEPS + 1];
    for (i, step) in steps.iter_mut().enumerate() {
        *step = moment_drawn(i as f64 / STEPS as f64, smoothness) as f32;
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_smoothness_starts_at_one_picture_and_ends_at_the_next() {
        for smoothness in [0.0, 0.0001, 0.1, 0.25, 0.5, 0.75, 1.0] {
            assert_eq!(moment_drawn(0.0, smoothness), 0.0, "at {smoothness}");
            assert_eq!(moment_drawn(1.0, smoothness), 1.0, "at {smoothness}");
        }
    }

    #[test]
    fn the_picture_never_moves_against_its_movement() {
        for smoothness in [0.0, 0.0001, 0.1, 0.25, 0.5, 0.75, 1.0] {
            let mut before = 0.0;
            for i in 0..=1000 {
                let drawn = moment_drawn(i as f64 / 1000.0, smoothness);
                assert!((0.0..=1.0).contains(&drawn), "{drawn} at {smoothness}");
                assert!(
                    drawn >= before,
                    "back from {before} to {drawn} at {smoothness}"
                );
                before = drawn;
            }
        }
    }

    #[test]
    fn the_smoothest_draws_every_moment_where_it_is() {
        for i in 0..=100 {
            let t = i as f64 / 100.0;
            assert!((moment_drawn(t, 1.0) - t).abs() < 1e-9);
        }
    }

    #[test]
    fn none_at_all_holds_each_picture_until_the_next() {
        assert_eq!(moment_drawn(0.5, 0.0), 0.0);
        assert_eq!(moment_drawn(0.99, 0.0), 0.0);
    }

    #[test]
    fn a_picture_is_as_far_from_its_neighbours_either_way() {
        // Seen from the second picture back, the curve is the same as from the first on.
        for smoothness in [0.25, 0.5, 0.75, 1.0] {
            for i in 1..100 {
                let t = i as f64 / 100.0;
                let there = moment_drawn(t, smoothness);
                let back = 1.0 - moment_drawn(1.0 - t, smoothness);
                assert!(
                    (there - back).abs() < 1e-9,
                    "{there} and {back} at {t}, {smoothness}"
                );
            }
        }
    }

    #[test]
    fn less_smooth_stays_nearer_the_films_own_pictures() {
        // Before the middle, nearer the first picture the less smooth; and the middle is
        // the middle for all.
        for (smoother, less) in [(1.0, 0.7), (0.7, 0.4), (0.4, 0.1)] {
            for t in [0.1, 0.2, 0.3, 0.4] {
                assert!(
                    moment_drawn(t, less) < moment_drawn(t, smoother),
                    "{t}, {less}"
                );
            }
            assert!((moment_drawn(0.5, less) - 0.5).abs() < 1e-9);
        }
        assert!((moment_drawn(0.2, 0.7) - 0.12).abs() < 0.01);
        assert!((moment_drawn(0.4, 0.4) - 0.27).abs() < 0.01);
    }

    #[test]
    fn the_curve_is_the_function_at_even_steps() {
        let steps = curve(1.0);
        assert_eq!(steps[0], 0.0);
        assert_eq!(steps[STEPS], 1.0);
        assert!((steps[STEPS / 2] - 0.5).abs() < 1e-6);
    }
}

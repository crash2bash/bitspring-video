//! SDR shown as HDR: how far each picture's highlights are raised.
//!
//! The renderer has a curve that leaves a picture alone up to a knee and raises what lies
//! above it towards a peak. This module chooses that peak, picture by picture, from what the
//! picture is like. SDR keeps a white shirt and a glint of sun at the same level, so the level
//! alone cannot say which to raise; how much of the picture is that bright can. A glint is
//! small. A wall, a page, a field of snow is not, and raised it would only glare.

/// How far the user wants SDR highlights taken.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AutoHdr {
    /// SDR is shown as SDR.
    #[default]
    Off,
    Subtle,
    Standard,
    Vivid,
    /// Made HDR by NVIDIA's driver (RTX Video HDR), where the graphics card has it: a network
    /// that looks at the whole picture, for all the display has. While the driver does not do
    /// it, the picture is raised as by [`AutoHdr::Standard`].
    Rtx,
}

impl AutoHdr {
    /// The most a highlight is raised to, as a multiple of SDR white. Eight-bit pictures
    /// take about twice without their steps showing (ITU-R BT.2446 settles on 2.3); more is
    /// for displays and tastes that want it.
    pub fn most(self) -> f32 {
        match self {
            AutoHdr::Off => 1.0,
            AutoHdr::Subtle => 2.0,
            AutoHdr::Standard | AutoHdr::Rtx => 3.0,
            AutoHdr::Vivid => 5.0,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            AutoHdr::Off => "off",
            AutoHdr::Subtle => "subtle",
            AutoHdr::Standard => "standard",
            AutoHdr::Vivid => "vivid",
            AutoHdr::Rtx => "rtx",
        }
    }

    pub fn named(name: &str) -> Option<AutoHdr> {
        Some(match name {
            "off" => AutoHdr::Off,
            "subtle" => AutoHdr::Subtle,
            "standard" => AutoHdr::Standard,
            "vivid" => AutoHdr::Vivid,
            "rtx" => AutoHdr::Rtx,
            _ => return None,
        })
    }
}

/// The signal level highlights begin at: just above where skin and most of a scene lie.
/// The engine measures [`Light::bright`] against the same level.
pub const KNEE: f32 = 0.75;

/// SDR white on a display that says nothing else, cd/m² (ITU-R BT.2408).
pub const WHITE: f32 = 203.0;

/// A display must have this much above SDR white for raising highlights to be worth a
/// change of signal.
pub const LEAST_ROOM: f32 = 1.5;

/// What the renderer is told when SDR is to be shown as HDR.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Expand {
    /// How bright SDR white is on this display, cd/m²: the picture below the knee stays
    /// exactly where the system would have put it.
    pub white_nits: f32,
    /// See [`KNEE`].
    pub knee: f32,
}

/// What a picture's light is like. Levels are signal levels: 0 black, 1 white.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Light {
    /// The average level.
    pub mean: f32,
    /// The part of the picture at or above [`KNEE`], 0 to 1.
    pub bright: f32,
    /// The part of it close to white, where SDR has cut its highlights off.
    pub top: f32,
}

/// The peak a picture's white is raised to, cd/m², between `white` (left as it is) and `most`.
///
/// This is where the feature's taste lives. What it has to weigh:
/// - highlights that cover little of the picture (a lamp, a glint, a window in a dark room)
///   are what HDR is for: they take the whole of `most`;
/// - a picture that is bright all over (snow, a white page, a cartoon on white) is surfaces,
///   not highlights: raised, it glares, tires the eye, and makes an OLED dim itself;
/// - between the two the change must be gradual, or a slow pan flickers.
pub fn scene_peak(light: &Light, white: f32, most: f32) -> f32 {
    peak_of(highlight_share(light), white, most)
}

/// The same without the display: how far a picture's white goes of the way from where it is
/// to the most there is, 0 to 1.
pub fn highlight_share(light: &Light) -> f32 {
    // Up to this much of the picture may be highlights and still be raised in full...
    const SMALL: f32 = 0.02;
    // ...and from this much on it is surfaces, and nothing is raised.
    const LARGE: f32 = 0.25;
    let t = ((light.bright - SMALL) / (LARGE - SMALL)).clamp(0.0, 1.0);
    let surfaces = t * t * (3.0 - 2.0 * t);
    1.0 - surfaces
}

/// The peak that is `share` of the way from `white` to `most`, cd/m²: in equal ratios, which
/// is how the eye counts brightness.
pub fn peak_of(share: f32, white: f32, most: f32) -> f32 {
    if most <= white {
        return white;
    }
    white * (most / white).powf(share.clamp(0.0, 1.0))
}

/// The peak from picture to picture: steady within a scene, new at once after a cut.
///
/// A peak chosen afresh for every picture would breathe with every movement in it. It is
/// therefore let follow the pictures slowly, except where the film itself changes at once.
#[derive(Clone, Debug, Default)]
pub struct Scene {
    /// The last picture, and how far its white went of the way to the most there was.
    last: Option<(Light, f32)>,
}

/// How long the peak takes to cover most of the way to a new value within a scene, seconds.
const SETTLE: f64 = 0.8;
/// A change of the average level this large between two pictures is a cut.
const CUT_MEAN: f32 = 0.08;
/// So is this much of the picture turning bright or dark at once.
const CUT_BRIGHT: f32 = 0.2;

impl Scene {
    pub fn new() -> Scene {
        Scene::default()
    }

    /// Forget the scene: after a seek, or when another file begins.
    pub fn reset(&mut self) {
        self.last = None;
    }

    /// The peak for the next picture, which lasts `seconds`.
    pub fn next(&mut self, light: &Light, seconds: f64, white: f32, most: f32) -> f32 {
        if most <= white {
            self.last = None;
            return white;
        }
        peak_of(self.share(light, seconds), white, most)
    }

    /// The same without the display: how far the next picture's white goes of the way from
    /// where it is to the most there is, 0 to 1.
    ///
    /// The scene is kept as this share and not as a peak, so a setting or a display that
    /// changes in the middle of one moves the peak at once and in proportion: to where it
    /// would have been had things been so all along. Nothing has to settle, and a picture
    /// that stands still follows as well, since it carries its share with it.
    pub fn share(&mut self, light: &Light, seconds: f64) -> f32 {
        let wanted = highlight_share(light);
        let share = match self.last {
            Some((before, share))
                if (light.mean - before.mean).abs() < CUT_MEAN
                    && (light.bright - before.bright).abs() < CUT_BRIGHT =>
            {
                let seconds = if seconds.is_finite() {
                    seconds.clamp(0.0, 0.5)
                } else {
                    0.04
                };
                let step = 1.0 - (-seconds / SETTLE).exp() as f32;
                share + (wanted - share) * step
            }
            _ => wanted,
        };
        let share = share.clamp(0.0, 1.0);
        self.last = Some((*light, share));
        share
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DARK_WITH_A_LAMP: Light = Light {
        mean: 0.12,
        bright: 0.008,
        top: 0.004,
    };
    const SNOW: Light = Light {
        mean: 0.78,
        bright: 0.7,
        top: 0.2,
    };

    #[test]
    fn small_highlights_take_everything() {
        assert_eq!(scene_peak(&DARK_WITH_A_LAMP, 203.0, 609.0), 609.0);
    }

    #[test]
    fn a_picture_bright_all_over_is_left_alone() {
        assert_eq!(scene_peak(&SNOW, 203.0, 609.0), 203.0);
    }

    #[test]
    fn more_brightness_never_means_a_higher_peak() {
        let mut last = f32::MAX;
        for i in 0..=100 {
            let light = Light {
                bright: i as f32 / 100.0,
                ..DARK_WITH_A_LAMP
            };
            let peak = scene_peak(&light, 203.0, 1000.0);
            assert!((203.0..=1000.0).contains(&peak));
            assert!(peak <= last, "{peak} after {last}");
            last = peak;
        }
    }

    #[test]
    fn no_room_means_no_change() {
        assert_eq!(scene_peak(&DARK_WITH_A_LAMP, 203.0, 203.0), 203.0);
        assert_eq!(scene_peak(&DARK_WITH_A_LAMP, 300.0, 250.0), 300.0);
    }

    #[test]
    fn a_cut_takes_effect_on_its_first_picture() {
        let mut scene = Scene::new();
        assert_eq!(scene.next(&SNOW, 0.04, 203.0, 609.0), 203.0);
        let after = scene.next(&DARK_WITH_A_LAMP, 0.04, 203.0, 609.0);
        assert!((after - 609.0).abs() < 0.5, "{after}");
    }

    #[test]
    fn within_a_scene_the_peak_moves_slowly_and_arrives() {
        let mut scene = Scene::new();
        let start = Light {
            mean: 0.3,
            bright: 0.02,
            top: 0.0,
        };
        // Something bright comes into view, too gradually to be a cut.
        let end = Light {
            mean: 0.34,
            bright: 0.14,
            top: 0.0,
        };
        let first = scene.next(&start, 0.04, 203.0, 609.0);
        let second = scene.next(&end, 0.04, 203.0, 609.0);
        let wanted = scene_peak(&end, 203.0, 609.0);
        assert!(wanted < first);
        // One picture later it has barely moved...
        assert!(first - second < (first - wanted) * 0.1, "{first} {second}");
        // ...and three seconds later it is there.
        let mut peak = second;
        for _ in 0..75 {
            peak = scene.next(&end, 0.04, 203.0, 609.0);
        }
        assert!((peak - wanted).abs() < wanted * 0.03, "{peak} {wanted}");
    }

    #[test]
    fn a_new_setting_is_obeyed_at_once() {
        let mut scene = Scene::new();
        scene.next(&DARK_WITH_A_LAMP, 0.04, 203.0, 1015.0);
        let peak = scene.next(&DARK_WITH_A_LAMP, 0.04, 203.0, 406.0);
        assert!(peak <= 406.0 + 0.5, "{peak}");
    }

    #[test]
    fn a_change_of_setting_shows_at_once_and_keeps_the_scene() {
        // A scene that is settling: half way between two answers.
        let mut scene = Scene::new();
        let glint = Light {
            mean: 0.3,
            bright: 0.03,
            top: 0.0,
        };
        let more = Light {
            mean: 0.32,
            bright: 0.15,
            top: 0.0,
        };
        scene.next(&glint, 0.04, WHITE, WHITE * 3.0);
        let before = scene.next(&more, 0.04, WHITE, WHITE * 3.0);
        // The same picture again, standing still, with more to raise to: brighter, not
        // dimmer, and by as much as the setting grew.
        let after = scene.next(&more, 0.0, WHITE, WHITE * 5.0);
        assert!(after > before, "{before} -> {after}");
        let share = |peak: f32, most: f32| (peak / WHITE).log2() / (most / WHITE).log2();
        assert!((share(after, WHITE * 5.0) - share(before, WHITE * 3.0)).abs() < 1e-4);
        // And back again is back where it was.
        let back = scene.next(&more, 0.0, WHITE, WHITE * 3.0);
        assert!((back - before).abs() < 0.01, "{before} -> {back}");
    }
}

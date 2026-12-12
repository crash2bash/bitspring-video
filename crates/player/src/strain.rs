//! Whether the graphics card keeps up with the upscaling network.
//!
//! The network costs the same for every picture of a video, and a machine either has the
//! time for it or has not: 1080p doubled takes 7.5 ms on an M4 Max (2026-12-11), and several
//! times that on the smallest Macs, which is more than a picture at 60 a second is on screen
//! for. A film that stutters is worse than one scaled the usual way, so the playback loop
//! tells this once a second of playing how many of the display's refreshes were missed, and
//! the network is switched off when that goes on.
//!
//! Refreshes are missed for other reasons too, and some are not missed at all: a display
//! that says how fast it can go and not how fast it goes (a MacBook's, held at 60 Hz to save
//! the battery) makes every picture look late. So switching the network off is a trial. If
//! the seconds after it are no better, the network was not what held the card up: it is put
//! back, and left alone for the rest of the file. Each side of the trial is judged by its
//! best second: one stall (shaders compiling, a seek) is in one second or two, and what the
//! card cannot do is in all of them.
//!
//! The renderer's own timing of its passes cannot be used for this: through MoltenVK it
//! counts about a third of what the network's compute passes take (2.7 ms where the pictures
//! themselves, drawn one after another, came to 7.5).

/// Refreshes missed in one second that count as the card not keeping up. A film at 24
/// pictures a second on a 60 Hz display loses a picture's smoothness at the first; this many
/// in one second are seen as a stutter.
const MISSED: u64 = 3;

/// Seconds on end it has to go on for, and seconds the trial without the network is judged
/// over (after one that is not counted). The first picture after the network is switched on waits for its shaders to compile
/// (a quarter of a second here, twenty seconds the first time through Direct3D), which misses
/// many refreshes in one second, or in two when it falls across their boundary, and says
/// nothing about the seconds after.
const SECONDS: u32 = 3;

/// What the playback loop is to do with the network after one more second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Nothing.
    Stay,
    /// Switch it off: the card does not seem to keep up with it.
    Off,
    /// Switch it on again: without it the card missed as many refreshes.
    BackOn,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    /// The network is the user's choice; `seconds` on end were strained, `missed` in them.
    #[default]
    Watching,
    /// Switched off `seconds` ago, to see whether that helps.
    Trying,
    /// It helped: off for the rest of the file.
    GivenUp,
    /// It did not help: back on, and no longer judged.
    Cleared,
}

#[derive(Debug, Default)]
pub struct Strain {
    state: State,
    seconds: u32,
    /// Refreshes missed in the best of the strained seconds with the network.
    with: u64,
    /// And in the best of as many seconds without it.
    without: u64,
    /// Refreshes missed in each of the last seconds on end with the network at work,
    /// strained or not, and how many such seconds there have been.
    lately: [u64; SECONDS as usize],
    counted: u32,
}

impl Strain {
    /// One more second of playing: `missed` refreshes came and went in it while a picture
    /// was still being drawn, and `upscaled` says whether the network was at work.
    pub fn second(&mut self, missed: u64, upscaled: bool) -> Verdict {
        match self.state {
            State::Watching => {
                if upscaled {
                    self.lately[(self.counted % SECONDS) as usize] = missed;
                    self.counted += 1;
                } else {
                    self.counted = 0;
                }
                if upscaled && missed >= MISSED {
                    self.with = if self.seconds == 0 {
                        missed
                    } else {
                        self.with.min(missed)
                    };
                    self.seconds += 1;
                } else {
                    self.seconds = 0;
                }
                if self.seconds >= SECONDS {
                    (self.state, self.seconds, self.without) = (State::Trying, 0, u64::MAX);
                    return Verdict::Off;
                }
            }
            State::Trying => {
                self.seconds += 1;
                // The first second has the change itself in it: the renderer starts over.
                if self.seconds > 1 {
                    self.without = self.without.min(missed);
                }
                if self.seconds > SECONDS {
                    // A quarter fewer missed, or better, is the network's doing. Not "half":
                    // on a display that makes every picture look late, 60 a second are
                    // counted for a film shown whole, and 90 for one the network halves.
                    if self.without * 4 < self.with * 3 {
                        self.state = State::GivenUp;
                    } else {
                        self.state = State::Cleared;
                        return Verdict::BackOn;
                    }
                }
            }
            State::GivenUp | State::Cleared => {}
        }
        Verdict::Stay
    }

    /// The network is off for this file, as far as is known, because the card did not keep
    /// up with it.
    pub fn given_up(&self) -> bool {
        matches!(self.state, State::Trying | State::GivenUp)
    }

    /// The network is off to see whether that helps: the refreshes missed meanwhile are
    /// this trial's to judge, and nothing else is to be changed until it is over.
    pub fn on_trial(&self) -> bool {
        self.state == State::Trying
    }

    /// The card was found behind by another count, one that takes longer, is of the share
    /// of refreshes missed and not of their number, and is not held up by a pause (see
    /// `ease`). With the network at work (`upscaled`) and not yet judged, its trial begins
    /// now, against the best of its last seconds as any trial is: true when the network is
    /// to be switched off. False when there is nothing to try, and less has to be asked in
    /// another way: no network at work, too few seconds of it, or one of them without a
    /// refresh missed, which no trial could better.
    pub fn hasten(&mut self, upscaled: bool) -> bool {
        if self.state != State::Watching || !upscaled || self.counted < SECONDS {
            return false;
        }
        let with = self.lately.iter().copied().min().unwrap_or(0);
        if with == 0 {
            return false;
        }
        (self.state, self.seconds, self.with, self.without) = (State::Trying, 0, with, u64::MAX);
        true
    }

    /// The display is changing its rate: refreshes missed at the old one and at the new are
    /// not to be counted together. What was gathered against the network is forgotten, and
    /// a trial under way is given up, to be made again at the new rate if there is cause:
    /// true when the network is to be put back for that.
    pub fn display_changed(&mut self) -> bool {
        match self.state {
            State::Watching => {
                self.reset();
                false
            }
            State::Trying => {
                self.reset();
                true
            }
            State::GivenUp | State::Cleared => false,
        }
    }

    /// The user chose again: whatever is chosen gets its own chance.
    pub fn reset(&mut self) {
        *self = Strain::default();
    }
}

#[cfg(test)]
mod tests {
    use super::Verdict::{BackOn, Off, Stay};
    use super::*;

    #[test]
    fn a_card_that_keeps_up_is_left_alone() {
        let mut s = Strain::default();
        for _ in 0..600 {
            assert_eq!(s.second(0, true), Stay);
        }
        // A missed refresh now and then is not a stutter.
        for missed in [1, 0, 2, 0, 1, 2, 2, 1] {
            assert_eq!(s.second(missed, true), Stay);
        }
        assert!(!s.given_up());
    }

    #[test]
    fn compiling_the_shaders_is_not_taken_for_a_slow_card() {
        let mut s = Strain::default();
        // The stall falls across two seconds, and playback is smooth after.
        assert_eq!(s.second(40, true), Stay);
        assert_eq!(s.second(25, true), Stay);
        for _ in 0..10 {
            assert_eq!(s.second(0, true), Stay);
        }
        assert!(!s.given_up());
    }

    #[test]
    fn a_card_that_does_not_keep_up_loses_the_network_once() {
        let mut s = Strain::default();
        assert_eq!(s.second(20, true), Stay);
        assert_eq!(s.second(22, true), Stay);
        assert_eq!(s.second(19, true), Off);
        assert!(s.given_up());
        // Without the network: the change itself in the first second, smooth after.
        for missed in [12, 0, 1, 0] {
            assert_eq!(s.second(missed, false), Stay);
        }
        // Whatever comes later, it stays off and nothing more is said.
        for _ in 0..10 {
            assert_eq!(s.second(30, false), Stay);
        }
        assert!(s.given_up());
    }

    #[test]
    fn a_card_no_better_without_the_network_gets_it_back() {
        // A display held at half the rate it names: every picture looks a refresh late,
        // with the network or without.
        let mut s = Strain::default();
        assert_eq!(s.second(60, true), Stay);
        assert_eq!(s.second(60, true), Stay);
        assert_eq!(s.second(60, true), Off);
        assert!(s.given_up());
        assert_eq!(s.second(60, false), Stay);
        assert_eq!(s.second(60, false), Stay);
        assert_eq!(s.second(60, false), Stay);
        assert_eq!(s.second(60, false), BackOn);
        assert!(!s.given_up());
        // And it is not judged again in this file.
        for _ in 0..10 {
            assert_eq!(s.second(60, true), Stay);
        }
        assert!(!s.given_up());
    }

    #[test]
    fn something_else_holding_the_card_up_as_well_still_counts_against_the_network() {
        let mut s = Strain::default();
        for verdict in [Stay, Stay, Off] {
            assert_eq!(s.second(40, true), verdict);
        }
        // A third as many without it: better by more than a quarter.
        for missed in [40, 13, 13, 13] {
            assert_eq!(s.second(missed, false), Stay);
        }
        assert!(s.given_up());
    }

    #[test]
    fn a_display_that_makes_every_picture_look_late_does_not_hide_a_slow_card() {
        // 60 a second counted for a film shown whole, 90 for one the network halves.
        let mut s = Strain::default();
        for verdict in [Stay, Stay, Off] {
            assert_eq!(s.second(90, true), verdict);
        }
        for _ in 0..4 {
            assert_eq!(s.second(60, false), Stay);
        }
        assert!(s.given_up());
    }

    #[test]
    fn one_stall_does_not_decide_the_trial() {
        // The shaders compile in the first second; a few refreshes are missed in every
        // second for another reason, with the network or without.
        let mut s = Strain::default();
        for (missed, verdict) in [(40, Stay), (3, Stay), (3, Off)] {
            assert_eq!(s.second(missed, true), verdict);
        }
        for (missed, verdict) in [(9, Stay), (3, Stay), (4, Stay), (3, BackOn)] {
            assert_eq!(s.second(missed, false), verdict);
        }
        assert!(!s.given_up());
        // And a stall in the trial of a card the network was too much for: still off.
        let mut s = Strain::default();
        for verdict in [Stay, Stay, Off] {
            assert_eq!(s.second(30, true), verdict);
        }
        for missed in [5, 0, 45, 1] {
            assert_eq!(s.second(missed, false), Stay);
        }
        assert!(s.given_up());
    }

    #[test]
    fn refreshes_missed_without_the_network_are_not_its_fault() {
        let mut s = Strain::default();
        for _ in 0..10 {
            assert_eq!(s.second(30, false), Stay);
        }
        // And seconds with the network at work have to follow one another.
        assert_eq!(s.second(30, true), Stay);
        assert_eq!(s.second(30, true), Stay);
        assert_eq!(s.second(30, false), Stay);
        assert_eq!(s.second(30, true), Stay);
        assert!(!s.given_up());
    }

    #[test]
    fn a_trial_begun_early_is_judged_over_as_many_seconds_as_any() {
        // Two refreshes missed in every second, on a display slow enough for that to be
        // one in twelve: too few for the count here, but the network may be the cause.
        let mut s = Strain::default();
        assert!(!s.hasten(true));
        assert_eq!(s.second(2, true), Stay);
        assert_eq!(s.second(2, true), Stay);
        assert!(!s.hasten(true));
        assert_eq!(s.second(2, true), Stay);
        assert!(!s.hasten(false));
        assert!(s.hasten(true));
        assert!(s.on_trial() && s.given_up());
        assert!(!s.hasten(true));
        for missed in [9, 1, 0, 2] {
            assert_eq!(s.second(missed, false), Stay);
        }
        assert!(s.given_up() && !s.on_trial());
        // And one that was no help ends as any other.
        let mut s = Strain::default();
        for missed in [5, 2, 2] {
            assert_eq!(s.second(missed, true), Stay);
        }
        assert!(s.hasten(true));
        for (missed, verdict) in [(20, Stay), (2, Stay), (3, Stay), (2, BackOn)] {
            assert_eq!(s.second(missed, false), verdict);
        }
        assert!(!s.on_trial() && !s.given_up());
        assert!(!s.hasten(true));
    }

    #[test]
    fn stalls_that_come_and_go_begin_no_trial() {
        // Twelve refreshes missed in every other second: a clean second with the network
        // is as good as any second without it could be.
        let mut s = Strain::default();
        for missed in [12, 0, 12, 0, 12, 0, 12] {
            assert_eq!(s.second(missed, true), Stay);
            assert!(!s.hasten(true));
        }
        // And the seconds have to follow one another with the network at work.
        let mut s = Strain::default();
        for (missed, upscaled) in [(4, true), (4, true), (4, false), (4, true), (4, true)] {
            s.second(missed, upscaled);
        }
        assert!(!s.hasten(true));
    }

    #[test]
    fn a_display_changing_its_rate_starts_the_count_over() {
        // Two strained seconds at the old rate and one at the new are not three.
        let mut s = Strain::default();
        assert_eq!(s.second(20, true), Stay);
        assert_eq!(s.second(20, true), Stay);
        assert!(!s.display_changed());
        assert_eq!(s.second(20, true), Stay);
        assert!(!s.hasten(true));
        assert_eq!(s.second(20, true), Stay);
        assert_eq!(s.second(20, true), Off);
        // A trial it falls into is given up, and the network gets another at the new rate.
        assert_eq!(s.second(20, false), Stay);
        assert!(s.display_changed());
        assert!(!s.on_trial() && !s.given_up());
        for verdict in [Stay, Stay, Off] {
            assert_eq!(s.second(20, true), verdict);
        }
        // What was settled stays settled.
        for missed in [20, 1, 1, 1] {
            assert_eq!(s.second(missed, false), Stay);
        }
        assert!(s.given_up() && !s.on_trial());
        assert!(!s.display_changed());
        assert!(s.given_up());
    }

    #[test]
    fn choosing_again_gives_another_chance() {
        let mut s = Strain::default();
        for _ in 0..3 {
            s.second(30, true);
        }
        assert!(s.given_up());
        s.reset();
        assert!(!s.given_up());
        assert_eq!(s.second(30, true), Stay);
    }
}

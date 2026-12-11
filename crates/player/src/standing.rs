//! Why a film stands still: because it was paused, or because it is held.
//!
//! A pause is the user's: asked for with a key, a step by one picture, the sleep timer. A
//! hold is the player's own, for as long as the display is changing its refresh rate and
//! shows nothing (see `refresh::Held`). The two are kept apart, and the film stands while
//! either is so. Neither is ever worked out from the other: a pause asked for a moment
//! before a hold, during it or as it ends is still there when the hold is over, and a hold
//! set twice or let go twice is set or let go once. So nobody who holds the film has to
//! know first whether it is paused, which they could only know late.

/// What a change to [`Standing`] means for the film's time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Turn {
    /// It stood before and stands still, or ran and runs still.
    Same,
    /// It ran, and now stands.
    Stops,
    /// It stood, and may now run.
    Goes,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Standing {
    paused: bool,
    held: bool,
}

impl Standing {
    /// The user has it paused.
    pub fn paused(&self) -> bool {
        self.paused
    }

    /// It is held for the display.
    pub fn held(&self) -> bool {
        self.held
    }

    /// Time does not run, for the one reason or the other.
    pub fn stands(&self) -> bool {
        self.paused || self.held
    }

    /// The key that pauses and plays: the user's pause, and nothing of the hold.
    pub fn toggle_pause(&mut self) -> Turn {
        self.change(|s| s.paused = !s.paused)
    }

    /// Paused, whatever it was: a step by one picture is taken from a pause.
    pub fn pause(&mut self) -> Turn {
        self.change(|s| s.paused = true)
    }

    /// Held for the display, or let go by it. Saying the same twice changes nothing.
    pub fn hold(&mut self, held: bool) -> Turn {
        self.change(|s| s.held = held)
    }

    fn change(&mut self, change: impl FnOnce(&mut Self)) -> Turn {
        let stood = self.stands();
        change(self);
        match (stood, self.stands()) {
            (false, true) => Turn::Stops,
            (true, false) => Turn::Goes,
            _ => Turn::Same,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_film_that_played_plays_on_when_the_display_lets_it_go() {
        let mut film = Standing::default();
        assert!(!film.stands());
        assert_eq!(film.hold(true), Turn::Stops);
        assert!(film.stands() && !film.paused());
        assert_eq!(film.hold(false), Turn::Goes);
        assert!(!film.stands());
    }

    #[test]
    fn a_film_that_was_paused_stays_paused() {
        let mut film = Standing::default();
        assert_eq!(film.toggle_pause(), Turn::Stops);
        assert_eq!(film.hold(true), Turn::Same);
        assert_eq!(film.hold(false), Turn::Same);
        assert!(film.stands() && film.paused());
        assert_eq!(film.toggle_pause(), Turn::Goes);
    }

    #[test]
    fn a_pause_asked_for_during_the_hold_is_there_after_it() {
        let mut film = Standing::default();
        film.hold(true);
        assert_eq!(film.toggle_pause(), Turn::Same);
        assert!(film.paused());
        assert_eq!(film.hold(false), Turn::Same);
        assert!(film.stands());
        // And pressed twice it is a film that plays on, as it would have.
        let mut film = Standing::default();
        film.hold(true);
        film.toggle_pause();
        assert_eq!(film.toggle_pause(), Turn::Same);
        assert_eq!(film.hold(false), Turn::Goes);
    }

    #[test]
    fn a_film_set_playing_during_the_hold_waits_for_the_display() {
        let mut film = Standing::default();
        film.toggle_pause();
        film.hold(true);
        assert_eq!(film.toggle_pause(), Turn::Same);
        assert!(film.stands() && !film.paused());
        assert_eq!(film.hold(false), Turn::Goes);
    }

    #[test]
    fn a_step_during_the_hold_leaves_the_film_paused() {
        let mut film = Standing::default();
        film.hold(true);
        assert_eq!(film.pause(), Turn::Same);
        assert_eq!(film.hold(false), Turn::Same);
        assert!(film.paused());
        // From a film that plays, a step stops it; from a pause it changes nothing.
        let mut film = Standing::default();
        assert_eq!(film.pause(), Turn::Stops);
        assert_eq!(film.pause(), Turn::Same);
    }

    /// The sleep timer's time is up a moment after the user's own press of the pause key,
    /// of which it has not heard: the film is paused once, not set playing again.
    #[test]
    fn a_pause_that_comes_by_itself_does_not_undo_the_users() {
        let mut film = Standing::default();
        assert_eq!(film.toggle_pause(), Turn::Stops);
        assert_eq!(film.pause(), Turn::Same);
        assert!(film.paused());
        // The same while the film is held, and after a step by one picture.
        let mut film = Standing::default();
        film.hold(true);
        film.pause();
        assert_eq!(film.pause(), Turn::Same);
        assert_eq!(film.hold(false), Turn::Same);
        assert!(film.paused());
    }

    #[test]
    fn a_hold_said_twice_is_one_hold() {
        let mut film = Standing::default();
        assert_eq!(film.hold(true), Turn::Stops);
        assert_eq!(film.hold(true), Turn::Same);
        assert_eq!(film.hold(false), Turn::Goes);
        assert_eq!(film.hold(false), Turn::Same);
        assert!(!film.stands());
    }

    /// The order a pause and a hold reach the player in makes no difference to what is
    /// left when the hold is over: the pause the user asked for, and nothing else. This
    /// is what a hold made of a second press of the pause key could not promise.
    #[test]
    fn whichever_comes_first_the_users_pause_is_what_is_left() {
        let presses = [0, 1, 2, 3];
        let press = |film: &mut Standing, times: i32| {
            for _ in 0..times {
                film.toggle_pause();
            }
        };
        for before in presses {
            for during in presses {
                for after in presses {
                    let mut film = Standing::default();
                    press(&mut film, before);
                    film.hold(true);
                    assert!(film.stands());
                    press(&mut film, during);
                    assert!(film.stands());
                    film.hold(false);
                    press(&mut film, after);
                    let odd = (before + during + after) % 2 == 1;
                    assert_eq!(film.paused(), odd);
                    assert_eq!(film.stands(), odd);
                }
            }
        }
    }
}

//! The display's refresh rate kept in step with the film, for as long as one plays.
//!
//! Which rate suits which film is `bsv_display::rate`'s to say; changing the display and
//! putting it back is `bsv_display::RateSwitch`'s. Here is when: the window tells what it
//! wants at every look ([`Wanted`]), and each change of that is acted on once and said
//! once. The display is never left changed: whatever was asked for last, dropping this puts
//! it back, and so does the system itself should the program end without doing so.

use std::time::{Duration, Instant};

use bsv_display::rate::{choose, refreshes};
use bsv_display::{Display, Error, HdrStatus, RateSwitch, Restored};

/// What the window wants of the display's rate just now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wanted {
    /// This many pictures a second are shown, filling the screen (see [`shown`]).
    Rate(f64),
    /// Not known yet (a file is being opened): whatever is in force stays.
    Hold,
    /// The display as the user has it.
    Usual,
}

/// How many pictures a second a film of `fps` frames puts on the screen: played faster or
/// slower its frames come that much closer or further apart, and with a frame made
/// between every two there are twice as many. Film at 24 played at 1.25 times is 30
/// pictures a second, which a display run at 24 Hz for it could not show.
pub fn shown(fps: f64, speed: f64, doubled: bool) -> f64 {
    let speed = if speed.is_finite() && speed > 0.0 {
        speed
    } else {
        1.0
    };
    fps * speed * if doubled { 2.0 } else { 1.0 }
}

/// What the film is told of its display, by the `before` of [`Matching::tick`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Notice {
    /// It is about to change its rate, and goes dark as it does.
    Changing,
    /// The change just told of did not happen after all: the display is as it was.
    Unchanged,
}

/// A display whose rate can be changed and put back: [`RateSwitch`], or what stands in
/// for it where there is no display to change.
pub trait Switch: Sized {
    fn open(display: u64) -> Result<Self, Error>;
    fn display(&self) -> u64;
    fn usual(&self) -> f64;
    fn rates(&self) -> &[f64];
    fn now(&self) -> Option<f64>;
    /// See [`RateSwitch::mode`].
    fn mode(&self, rate: f64) -> Option<i64>;
    /// See [`RateSwitch::still_ours`].
    fn still_ours(&self) -> bool;
    fn set(&mut self, rate: f64) -> Result<f64, Error>;
    fn restore(&mut self) -> Restored;
}

impl Switch for RateSwitch {
    fn open(display: u64) -> Result<Self, Error> {
        RateSwitch::new(display)
    }
    fn display(&self) -> u64 {
        RateSwitch::display(self)
    }
    fn usual(&self) -> f64 {
        RateSwitch::usual(self)
    }
    fn rates(&self) -> &[f64] {
        RateSwitch::rates(self)
    }
    fn now(&self) -> Option<f64> {
        RateSwitch::now(self)
    }
    fn mode(&self, rate: f64) -> Option<i64> {
        RateSwitch::mode(self, rate)
    }
    fn still_ours(&self) -> bool {
        RateSwitch::still_ours(self)
    }
    fn set(&mut self, rate: f64) -> Result<f64, Error> {
        RateSwitch::set(self, rate)
    }
    fn restore(&mut self) -> Restored {
        RateSwitch::restore(self)
    }
}

/// How long after a change the display is looked at again for what else changed with it.
/// The system takes a moment to say whether HDR is still on.
const SETTLED_AFTER: Duration = Duration::from_secs(3);
/// How long a display that would not go back to its own rate is left before it is asked
/// again, the first time; twice as long after each refusal, up to sixteen times. Each
/// asking stops the film for a moment, lest the display go dark under it.
const ASKED_AGAIN_AFTER: Duration = Duration::from_secs(2);

fn asked_again_after(refusals: u32) -> Duration {
    ASKED_AGAIN_AFTER * 2u32.pow(refusals.saturating_sub(1).min(4))
}

/// A display and the pictures a second shown on it, in thousandths.
type Key = (u64, u64);

/// A display's mode as [`Matching`] remembers it: the system's own number for it, which
/// is another for each size and scaling, so that 100 Hz refused at one size is not held
/// against 100 Hz at another.
fn mode_of<S: Switch>(switch: &S, rate: f64) -> i64 {
    // A rate the switch has no number for is still to be told from the others.
    let nameless = || -(thousandths(rate) as i64) - 1;
    switch.mode(rate).unwrap_or_else(nameless)
}

fn thousandths(rate: f64) -> u64 {
    (rate * 1000.0).round() as u64
}

pub struct Matching<S: Switch = RateSwitch> {
    switch: Option<S>,
    /// What was last decided for, so that it is decided, and said, once.
    decided: Option<Key>,
    /// The modes that turned out not to be what they are called, took HDR away with them
    /// or would not be changed to: not used again in this run, whatever the film. Each is
    /// a display and its mode (see [`mode_of`]). The rate the display was found at is
    /// never held to be among them.
    refused: Vec<(u64, i64)>,
    /// When the display was last changed, until it has been looked at again.
    changed: Option<Instant>,
    /// The display's HDR as it was at its own rate, while it is away from it.
    hdr_usual: Option<HdrStatus>,
    /// When the display last refused to go back to its own rate, and how often it has.
    stuck: Option<(Instant, u32)>,
}

impl<S: Switch> Default for Matching<S> {
    fn default() -> Self {
        Self {
            switch: None,
            decided: None,
            refused: Vec::new(),
            changed: None,
            hdr_usual: None,
            stuck: None,
        }
    }
}

impl<S: Switch> Matching<S> {
    /// Act on what the window wants, on the display it is on. `before` is told each time
    /// the display is about to change its rate (it goes dark as it does), and again if
    /// it then did not. Returns what to tell the user, if anything: the display was
    /// changed, put back, or cannot be made to suit.
    pub fn tick(
        &mut self,
        wanted: Wanted,
        display: &Display,
        before: &mut dyn FnMut(Notice),
    ) -> Vec<String> {
        let fps = match wanted {
            Wanted::Hold => return Vec::new(),
            Wanted::Usual => return self.put_back(before).into_iter().collect(),
            Wanted::Rate(fps) => fps,
        };
        let key = (display.id, thousandths(fps));
        if self.decided == Some(key) {
            return Vec::new();
        }
        let mut said = Vec::new();
        // The window has gone to another display: the one it left is put back first.
        if self
            .switch
            .as_ref()
            .is_some_and(|s| s.display() != display.id)
        {
            said.extend(self.put_back(before));
            if self.switch.is_some() {
                // It would not go back: nothing is decided until it has.
                return said;
            }
        }
        self.decided = Some(key);
        if self.switch.is_none() {
            match S::open(display.id) {
                Ok(switch) => self.switch = Some(switch),
                Err(e) => {
                    said.push(format!("the display's rates cannot be read: {e}"));
                    return said;
                }
            }
        }
        let film = format!("{} pictures a second", hz(fps));
        // Each turn either settles it or refuses one more mode, so this ends.
        loop {
            let switch = self.switch.as_mut().expect("just made");
            let usual = switch.usual();
            let refused = &self.refused;
            let used = |r: f64| r == usual || !refused.contains(&(display.id, mode_of(switch, r)));
            let left: Vec<f64> = switch
                .rates()
                .iter()
                .copied()
                .filter(|r| used(*r))
                .collect();
            let chosen = choose(fps, &left, usual);
            if let Some(rate) = chosen.filter(|rate| *rate != usual) {
                if switch.now() == Some(rate) {
                    // Wanted where it is: a way back that was refused is no longer asked
                    // for, and the next one is a new matter.
                    self.stuck = None;
                    break;
                }
                before(Notice::Changing);
                let mode = mode_of(switch, rate);
                match switch.set(rate) {
                    Ok(runs_at) => {
                        self.stuck = None;
                        if let Some(each) = refreshes(fps, runs_at) {
                            self.changed = Some(Instant::now());
                            self.hdr_usual.get_or_insert(display.hdr);
                            said.push(format!(
                                "{} Hz for {film}, {each} refreshes each (the display was at {} Hz)",
                                hz(runs_at),
                                hz(usual)
                            ));
                            break;
                        }
                        said.push(format!(
                            "the mode called {} Hz runs at {} Hz, no whole multiple of {film}: \
                             not used again",
                            hz(rate),
                            hz(runs_at)
                        ));
                    }
                    // The display is where it was, which may be the last film's rate: the
                    // next turn takes it from there, to another mode or back to its own.
                    Err(e) => said.push(format!(
                        "the display would not change to {} Hz ({e}): not tried again",
                        hz(rate)
                    )),
                }
                self.refused.push((display.id, mode));
                continue;
            }
            // No rate suits, or the display's own does: it is to be at its own.
            let rates = looked_among(&left, switch.rates());
            match back(switch, &mut self.stuck, before) {
                Back::Untouched if chosen.is_none() => said.push(format!(
                    "no rate of this display ({rates}) is a whole multiple of {film}: \
                     left at {} Hz",
                    hz(usual)
                )),
                Back::Untouched => {
                    if let Some(each) = refreshes(fps, usual) {
                        said.push(format!(
                            "{} Hz suits {film} as it is, {each} refreshes each",
                            hz(usual)
                        ));
                    }
                }
                Back::Done => {
                    self.changed = None;
                    self.hdr_usual = None;
                    said.push(if chosen.is_none() {
                        format!(
                            "no rate of this display ({rates}) is a whole multiple of \
                             {film}: back to {} Hz",
                            hz(usual)
                        )
                    } else {
                        format!("back to {} Hz", hz(usual))
                    });
                }
                // Whatever it is at now is the user's own choice, and stays for as long
                // as the same is wanted: only another film, or speed, is decided for
                // afresh, from there.
                Back::Left => {
                    self.forget();
                    self.decided = Some(key);
                    said.push(LEFT.to_string());
                }
                Back::Failed(e) => {
                    self.decided = None;
                    said.push(would_not_go_back(usual, &e));
                }
                Back::Waiting => self.decided = None,
            }
            break;
        }
        said
    }

    /// The display has been asked about again: see that the change of rate changed nothing
    /// else. A mode at another rate can be one without HDR, which matters more to the
    /// picture than its rate does: such a mode is not used again, for this film or any
    /// other, and the next [`tick`](Self::tick) decides anew without it.
    pub fn check(&mut self, display: &Display) -> Option<String> {
        let at = self.changed?;
        let switch = self.switch.as_ref()?;
        if switch.display() != display.id || at.elapsed() < SETTLED_AFTER {
            return None;
        }
        self.changed = None;
        let (rate, was) = (switch.now()?, self.hdr_usual?);
        if display.hdr == was {
            return None;
        }
        // Someone else has put the display in another mode since: its HDR is that mode's
        // and no fault of ours, and the mode is theirs, to be left while the same film
        // plays.
        if !switch.still_ours() {
            let decided = self.decided;
            self.forget();
            self.decided = decided;
            return Some(LEFT.to_string());
        }
        self.refused.push((display.id, mode_of(switch, rate)));
        self.decided = None;
        Some(format!(
            "at {} Hz the display's HDR is {} where it was {}: that mode is not used again",
            hz(rate),
            hdr(display.hdr),
            hdr(was)
        ))
    }

    /// Whether the display is running at a rate of our choosing just now.
    pub fn changed(&self) -> bool {
        self.switch.as_ref().is_some_and(|s| s.now().is_some())
    }

    /// The display as it was found, and nothing remembered of what was decided: the next
    /// film is decided for afresh, from the rate the user has the display at then. A
    /// display that will not go back is kept hold of, and asked again by the next call.
    pub fn put_back(&mut self, before: &mut dyn FnMut(Notice)) -> Option<String> {
        self.decided = None;
        let switch = self.switch.as_mut()?;
        let usual = switch.usual();
        let said = match back(switch, &mut self.stuck, before) {
            Back::Untouched => None,
            Back::Done => Some(format!("back to {} Hz", hz(usual))),
            Back::Left => Some(LEFT.to_string()),
            Back::Failed(e) => return Some(would_not_go_back(usual, &e)),
            Back::Waiting => return None,
        };
        self.forget();
        said
    }

    /// Nothing of ours is on the display any more.
    fn forget(&mut self) {
        self.switch = None;
        self.decided = None;
        self.changed = None;
        self.hdr_usual = None;
        self.stuck = None;
    }
}

const LEFT: &str = "the display's rate has been changed by someone else meanwhile: left as it is";

fn would_not_go_back(usual: f64, why: &str) -> String {
    format!(
        "the display would not go back to {} Hz ({why}): it is asked again",
        hz(usual)
    )
}

/// What came of putting a display back at its own rate.
enum Back {
    /// It was there already.
    Untouched,
    Done,
    /// Someone else has changed it since: see [`Restored::Left`].
    Left,
    /// It would not go, and this is the first that is known of it.
    Failed(String),
    /// It would not go a moment ago, or again now: said already.
    Waiting,
}

/// The rates a film was looked for among, as they are said: all the display has at its
/// size, or those that are left with the ones no longer used named after them.
fn looked_among(left: &[f64], all: &[f64]) -> String {
    let unused: Vec<f64> = all.iter().copied().filter(|r| !left.contains(r)).collect();
    if unused.is_empty() {
        format!("{} Hz", list(left))
    } else {
        format!("{} Hz, with {} Hz not used", list(left), list(&unused))
    }
}

/// Put the display back, telling of it first (`before`) if that changes it, and again if
/// it then did not. One that will not go is asked again after a while (see
/// [`asked_again_after`]), with nothing said of it until it does. Each asking is told of
/// like the first: if it is the one that succeeds, the display goes dark as at any change.
fn back<S: Switch>(
    switch: &mut S,
    stuck: &mut Option<(Instant, u32)>,
    before: &mut dyn FnMut(Notice),
) -> Back {
    if switch.now().is_none() {
        *stuck = None;
        return Back::Untouched;
    }
    let refusals = match *stuck {
        Some((since, refusals)) if since.elapsed() < asked_again_after(refusals) => {
            return Back::Waiting;
        }
        Some((_, refusals)) => refusals,
        None => 0,
    };
    before(Notice::Changing);
    match switch.restore() {
        Restored::Untouched => {
            *stuck = None;
            before(Notice::Unchanged);
            Back::Untouched
        }
        Restored::Back => {
            *stuck = None;
            Back::Done
        }
        Restored::Left => {
            *stuck = None;
            before(Notice::Unchanged);
            Back::Left
        }
        Restored::Failed(e) => {
            *stuck = Some((Instant::now(), refusals + 1));
            before(Notice::Unchanged);
            if refusals == 0 {
                Back::Failed(e.to_string())
            } else {
                Back::Waiting
            }
        }
    }
}

fn hdr(status: HdrStatus) -> &'static str {
    match status {
        HdrStatus::Active => "on",
        HdrStatus::Disabled => "off",
        HdrStatus::Unsupported => "not there",
    }
}

/// A rate as it is written: "119.88", "23.976", "120".
pub fn hz(rate: f64) -> String {
    let text = format!("{rate:.3}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn list(rates: &[f64]) -> String {
    rates.iter().map(|r| hz(*r)).collect::<Vec<_>>().join(", ")
}

/// The frame rates films and television come in.
const FILM_RATES: [f64; 8] = [
    24000.0 / 1001.0,
    24.0,
    25.0,
    30000.0 / 1001.0,
    30.0,
    50.0,
    60000.0 / 1001.0,
    60.0,
];

/// What a display running at `usual`, which has `rates` at its present size, would be run
/// at for each of the usual frame rates: the lines `--displays` prints.
pub fn describe(usual: f64, rates: &[f64]) -> String {
    let and = |fps: &[f64]| {
        let names: Vec<String> = fps.iter().map(|f| hz(*f)).collect();
        match names.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
            _ => names.concat(),
        }
    };
    // Each rate the display would go to, with the films it would go there for.
    let mut changes: Vec<(f64, Vec<f64>)> = Vec::new();
    let (mut as_it_is, mut none) = (Vec::new(), Vec::new());
    for fps in FILM_RATES {
        match choose(fps, rates, usual) {
            Some(rate) if rate == usual => as_it_is.push(fps),
            Some(rate) => match changes.iter_mut().find(|(r, _)| *r == rate) {
                Some((_, films)) => films.push(fps),
                None => changes.push((rate, vec![fps])),
            },
            None => none.push(fps),
        }
    }
    let mut lines = Vec::new();
    for (rate, films) in &changes {
        lines.push(format!(
            "{} Hz for {} pictures a second",
            hz(*rate),
            and(films)
        ));
    }
    if !as_it_is.is_empty() {
        lines.push(format!("as it is for {}", and(&as_it_is)));
    }
    if !none.is_empty() {
        lines.push(format!(
            "as it is for {} too: no rate is a whole multiple",
            and(&none)
        ));
    }
    let mut out = format!(
        "  Refresh:    {} Hz, of {} Hz at this size\n",
        hz(usual),
        list(rates)
    );
    for (n, line) in lines.iter().enumerate() {
        let label = if n == 0 { "  For a film:" } else { "" };
        out += &format!("{label:<14}{line}\n");
    }
    out + "              (in full screen, where the settings say to)\n"
}

/// The same for the display with this id, read from the system; `None` where its rates
/// cannot be read or changed (anywhere but the Mac, so far).
pub fn describe_display(id: u64) -> Option<String> {
    let switch = RateSwitch::new(id).ok()?;
    Some(describe(switch.usual(), switch.rates()))
}

/// How long after the display has changed its rate a film held for it plays on. The system
/// says the change is made after 0.8 s, and pictures then go out one to a refresh at once
/// (measured on a 4K monitor); what cannot be measured is how long the display itself
/// stays dark over it, which for a monitor is a second or so and for a television more.
pub const PLAYS_ON_AFTER: Duration = Duration::from_secs(2);

/// A film paused while the display changes its rate: the screen is dark meanwhile, and a
/// film that played on would be heard and not seen.
#[derive(Debug)]
pub struct Held {
    since: Instant,
    /// Since when the display has been at its new rate, once it is known to be.
    back: Option<Instant>,
}

impl Held {
    /// The film was paused at `now`, and the display is about to change.
    pub fn new(now: Instant) -> Self {
        Self {
            since: now,
            back: None,
        }
    }

    /// The display is about to change again, the film still held: the wait starts over.
    pub fn changing(&mut self) {
        self.back = None;
    }

    /// Asked each time round once the change has been asked for (the system makes it
    /// before it answers, so the first asking is when the display took its new rate):
    /// how long the film has waited, once it may play on.
    pub fn plays_on(&mut self, now: Instant) -> Option<Duration> {
        let back = *self.back.get_or_insert(now);
        (now.saturating_duration_since(back) >= PLAYS_ON_AFTER)
            .then(|| now.saturating_duration_since(self.since))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_are_written_as_they_are_spoken() {
        assert_eq!(hz(120.0), "120");
        assert_eq!(hz(119.88), "119.88");
        assert_eq!(hz(24000.0 / 1001.0), "23.976");
        assert_eq!(hz(60000.0 / 1001.0), "59.94");
    }

    #[test]
    fn a_monitor_of_whole_rates_is_described() {
        let rates = [24.0, 25.0, 30.0, 50.0, 60.0, 100.0, 120.0, 240.0];
        assert_eq!(
            describe(120.0, &rates),
            "  Refresh:    120 Hz, of 24, 25, 30, 50, 60, 100, 120, 240 Hz at this size\n\
             \x20 For a film: 100 Hz for 25 and 50 pictures a second\n\
             \x20             as it is for 24, 30 and 60\n\
             \x20             as it is for 23.976, 29.97 and 59.94 too: no rate is a whole multiple\n\
             \x20             (in full screen, where the settings say to)\n"
        );
    }

    #[test]
    fn a_television_is_described() {
        let rates = [
            23.98, 24.0, 25.0, 29.97, 30.0, 50.0, 59.94, 60.0, 100.0, 119.88, 120.0,
        ];
        let text = describe(60.0, &rates);
        assert!(text.contains("23.98 Hz for 23.976 pictures a second\n"));
        assert!(text.contains("24 Hz for 24 pictures a second\n"));
        assert!(text.contains("50 Hz for 25 and 50 pictures a second\n"));
        assert!(text.contains("59.94 Hz for 29.97 and 59.94 pictures a second\n"));
        assert!(text.contains("as it is for 30 and 60\n"));
        assert!(!text.contains("no rate"));
    }

    #[test]
    fn a_held_film_plays_on_when_the_display_has_had_its_time() {
        let paused = Instant::now();
        let mut held = Held::new(paused);
        // The change itself took 0.8 s; the wait is counted from its end.
        let changed = paused + Duration::from_millis(800);
        assert_eq!(held.plays_on(changed), None);
        assert_eq!(held.plays_on(changed + PLAYS_ON_AFTER / 2), None);
        assert_eq!(
            held.plays_on(changed + PLAYS_ON_AFTER),
            Some(Duration::from_millis(800) + PLAYS_ON_AFTER)
        );
    }

    #[test]
    fn a_display_changed_again_is_waited_for_again() {
        let paused = Instant::now();
        let mut held = Held::new(paused);
        assert_eq!(held.plays_on(paused), None);
        // Out of full screen a second later: the display goes back, the film still held.
        held.changing();
        let again = paused + Duration::from_secs(1);
        assert_eq!(held.plays_on(again), None);
        assert_eq!(held.plays_on(paused + PLAYS_ON_AFTER), None);
        assert_eq!(
            held.plays_on(again + PLAYS_ON_AFTER),
            Some(Duration::from_secs(1) + PLAYS_ON_AFTER)
        );
    }

    /// A display with HDR in the state given, on which [`Fake`] stands in for the switch.
    fn display(hdr: HdrStatus) -> Display {
        Display {
            id: 7,
            name: "None".into(),
            builtin: false,
            connection: None,
            width: 0,
            height: 0,
            refresh_hz: 120.0,
            wide_gamut: false,
            hdr,
            luminance: bsv_display::Luminance {
                peak_nits: 100.0,
                min_nits: None,
                max_frame_avg_nits: None,
                source: bsv_display::LuminanceSource::Assumed,
            },
            edid: None,
            os: bsv_display::OsReport::Unknown,
        }
    }

    /// A display at 120 Hz that keeps what was asked of it and does as it is told to.
    struct Fake {
        rates: Vec<f64>,
        now: Option<f64>,
        /// Modes it will not change to.
        will_not: Vec<f64>,
        /// What comes of each restore in turn; once these are used up, it goes back.
        restores: Vec<Restored>,
        asked: Vec<String>,
        /// Which of its sizes it is at: the modes of each have numbers of their own.
        size: i64,
        /// Cleared: someone else has put it in a mode of their own.
        ours: bool,
    }

    impl Fake {
        fn with(rates: &[f64]) -> Matching<Fake> {
            Matching {
                switch: Some(Fake {
                    rates: rates.to_vec(),
                    now: None,
                    will_not: Vec::new(),
                    restores: Vec::new(),
                    asked: Vec::new(),
                    size: 1,
                    ours: true,
                }),
                ..Matching::default()
            }
        }
    }

    impl Switch for Fake {
        fn open(_: u64) -> Result<Self, Error> {
            Err(Error::Unsupported)
        }
        fn display(&self) -> u64 {
            7
        }
        fn usual(&self) -> f64 {
            120.0
        }
        fn rates(&self) -> &[f64] {
            &self.rates
        }
        fn now(&self) -> Option<f64> {
            self.now
        }
        fn mode(&self, rate: f64) -> Option<i64> {
            Some(self.size * 1_000_000 + thousandths(rate) as i64)
        }
        fn still_ours(&self) -> bool {
            self.now.is_some() && self.ours
        }
        fn set(&mut self, rate: f64) -> Result<f64, Error> {
            if self.will_not.contains(&rate) {
                self.asked.push(format!("{} refused", hz(rate)));
                return Err(Error::Os("no".into()));
            }
            self.asked.push(hz(rate));
            self.now = Some(rate);
            Ok(rate)
        }
        fn restore(&mut self) -> Restored {
            let outcome = if self.restores.is_empty() {
                Restored::Back
            } else {
                self.restores.remove(0)
            };
            self.asked.push(format!("back: {outcome:?}"));
            if !matches!(outcome, Restored::Failed(_)) {
                self.now = None;
            }
            outcome
        }
    }

    fn asked(matching: &Matching<Fake>) -> Vec<&str> {
        let fake = matching.switch.as_ref().expect("the display is still held");
        fake.asked.iter().map(String::as_str).collect()
    }

    /// As if the display had been changed long enough ago to be looked at again.
    fn settled(matching: &mut Matching<Fake>) {
        let long_ago = Instant::now().checked_sub(SETTLED_AFTER * 2);
        matching.changed = Some(long_ago.expect("the clock has run that long"));
    }

    #[test]
    fn the_pictures_shown_are_the_frames_at_the_speed_played() {
        assert_eq!(shown(24.0, 1.0, false), 24.0);
        // Film at 24 a quarter faster is 30 pictures a second: no business of a 24 Hz mode.
        assert_eq!(shown(24.0, 1.25, false), 30.0);
        assert_eq!(shown(25.0, 2.0, false), 50.0);
        assert_eq!(shown(50.0, 0.5, false), 25.0);
        assert_eq!(shown(25.0, 1.0, true), 50.0);
        assert_eq!(shown(24.0, 1.25, true), 60.0);
        assert_eq!(shown(24.0, 0.0, false), 24.0);
        assert_eq!(shown(24.0, f64::NAN, false), 24.0);
    }

    #[test]
    fn a_change_of_speed_is_decided_for_again() {
        let mut matching = Fake::with(&[24.0, 25.0, 30.0, 50.0, 60.0, 100.0, 120.0]);
        let on = display(HdrStatus::Active);
        let mut before = |_| {};
        // 25 frames a second as made, then at twice the speed, then a little faster than
        // made, which no rate suits.
        let made = Wanted::Rate(shown(25.0, 1.0, false));
        assert_eq!(matching.tick(made, &on, &mut before).len(), 1);
        assert!(matching.tick(made, &on, &mut before).is_empty());
        let twice = Wanted::Rate(shown(25.0, 2.0, false));
        assert!(matching.tick(twice, &on, &mut before).is_empty());
        let faster = Wanted::Rate(shown(25.0, 1.1, false));
        let said = matching.tick(faster, &on, &mut before);
        assert_eq!(said.len(), 1);
        assert!(said[0].ends_with("of 27.5 pictures a second: back to 120 Hz"));
        assert_eq!(asked(&matching), ["100", "back: Back"]);
    }

    #[test]
    fn a_mode_that_takes_hdr_away_is_refused_to_every_film_and_the_others_still_tried() {
        let mut matching = Fake::with(&[24.0, 25.0, 30.0, 50.0, 60.0, 100.0, 120.0]);
        let (on, off) = (display(HdrStatus::Active), display(HdrStatus::Disabled));
        let mut before = |_| {};
        let said = matching.tick(Wanted::Rate(25.0), &on, &mut before);
        assert!(said[0].starts_with("100 Hz for 25 pictures a second, 4 refreshes each"));

        // Three seconds on HDR is found off: 100 Hz is refused, and 50 Hz taken directly.
        settled(&mut matching);
        let found = matching.check(&off).expect("HDR went with the mode");
        assert!(found.starts_with("at 100 Hz the display's HDR is off where it was on"));
        let said = matching.tick(Wanted::Rate(25.0), &off, &mut before);
        assert!(said[0].starts_with("50 Hz for 25 pictures a second, 2 refreshes each"));
        // There HDR is as it was before the first change, which is what it is held to.
        settled(&mut matching);
        assert_eq!(matching.check(&on), None);

        // A film at 50 does not send the display to 100 Hz again: it suits it as it is.
        assert!(
            matching
                .tick(Wanted::Rate(50.0), &on, &mut before)
                .is_empty()
        );
        assert_eq!(asked(&matching), ["100", "50"]);

        // With 50 Hz gone the same way nothing is left for it but the display's own rate.
        settled(&mut matching);
        assert!(matching.check(&off).is_some());
        let said = matching.tick(Wanted::Rate(50.0), &off, &mut before);
        // What is said names the rates that were looked among, and those that were not.
        assert_eq!(
            said,
            [
                "no rate of this display (24, 25, 30, 60, 120 Hz, with 50, 100 Hz not used) \
              is a whole multiple of 50 pictures a second: back to 120 Hz"
            ]
        );
        assert_eq!(asked(&matching), ["100", "50", "back: Back"]);
        // The same of a display that is at its own rate already.
        assert_eq!(
            matching.tick(Wanted::Rate(100.0), &on, &mut before),
            [
                "no rate of this display (24, 25, 30, 60, 120 Hz, with 50, 100 Hz not used) \
              is a whole multiple of 100 pictures a second: left at 120 Hz"
            ]
        );
    }

    #[test]
    fn a_mode_refused_at_one_size_is_not_held_against_another_size() {
        let rates = [25.0, 50.0, 100.0, 120.0];
        let mut matching = Fake::with(&rates);
        let (on, off) = (display(HdrStatus::Active), display(HdrStatus::Disabled));
        let mut before = |_| {};
        matching.tick(Wanted::Rate(25.0), &on, &mut before);
        settled(&mut matching);
        assert!(matching.check(&off).is_some());
        assert_eq!(matching.tick(Wanted::Usual, &on, &mut before).len(), 1);
        assert!(matching.switch.is_none());

        // The display read again at the same size: 100 Hz is still not used.
        let again = Fake::with(&rates).switch;
        matching.switch = again;
        let said = matching.tick(Wanted::Rate(25.0), &on, &mut before);
        assert!(said[0].starts_with("50 Hz for 25 pictures a second"));
        matching.tick(Wanted::Usual, &on, &mut before);

        // At another size its 100 Hz is another mode, with nothing known against it.
        let mut resized = Fake::with(&rates).switch;
        resized.as_mut().unwrap().size = 2;
        matching.switch = resized;
        let said = matching.tick(Wanted::Rate(25.0), &on, &mut before);
        assert!(said[0].starts_with("100 Hz for 25 pictures a second"));
    }

    #[test]
    fn hdr_that_changed_with_someone_elses_mode_is_not_held_against_ours() {
        let mut matching = Fake::with(&[25.0, 50.0, 100.0, 120.0]);
        let (on, off) = (display(HdrStatus::Active), display(HdrStatus::Disabled));
        let mut before = |_| {};
        matching.tick(Wanted::Rate(25.0), &on, &mut before);
        // Within the three seconds the user puts the display in a mode without HDR.
        matching.switch.as_mut().unwrap().ours = false;
        settled(&mut matching);
        assert_eq!(matching.check(&off).as_deref(), Some(LEFT));
        assert!(matching.refused.is_empty());
        assert!(matching.switch.is_none());
        // Their mode is left for as long as the same film plays: the display is not even
        // read again (which here would be said, as it cannot be).
        assert!(
            matching
                .tick(Wanted::Rate(25.0), &off, &mut before)
                .is_empty()
        );
    }

    #[test]
    fn the_rate_the_display_was_found_at_is_never_refused() {
        let mut matching = Fake::with(&[60.0, 120.0]);
        let on = display(HdrStatus::Active);
        let its_own = mode_of(matching.switch.as_ref().unwrap(), 120.0);
        matching.refused.push((7, its_own));
        let said = matching.tick(Wanted::Rate(24.0), &on, &mut |_| {});
        assert_eq!(
            said,
            ["120 Hz suits 24 pictures a second as it is, 5 refreshes each"]
        );
        assert!(asked(&matching).is_empty());
    }

    #[test]
    fn a_change_that_fails_from_one_film_to_the_next_puts_the_display_back() {
        let mut matching = Fake::with(&[25.0, 50.0, 100.0, 119.88, 120.0]);
        matching.switch.as_mut().unwrap().will_not = vec![119.88];
        let on = display(HdrStatus::Active);
        let mut told = 0;
        let mut before = |notice| told += u32::from(notice == Notice::Changing);
        matching.tick(Wanted::Rate(50.0), &on, &mut before);
        assert!(matching.changed());

        // The next film is at 23.976, for which this display has 119.88 Hz, and will not
        // go there: it is not left at 100 Hz, the last film's rate.
        let film = 24000.0 / 1001.0;
        let said = matching.tick(Wanted::Rate(film), &on, &mut before);
        assert_eq!(said.len(), 2);
        assert!(said[0].starts_with("the display would not change to 119.88 Hz (no)"));
        assert!(said[1].ends_with("of 23.976 pictures a second: back to 120 Hz"));
        assert!(!matching.changed());
        assert_eq!(asked(&matching), ["100", "119.88 refused", "back: Back"]);
        // Nor is it asked for 119.88 Hz again, by this film or another like it.
        assert!(
            matching
                .tick(Wanted::Rate(film * 2.0), &on, &mut before)
                .len()
                == 1
        );
        assert_eq!(asked(&matching).len(), 3);
        // Told before each of the three: the change, the one refused, the way back.
        assert_eq!(told, 3);
    }

    #[test]
    fn a_mode_that_is_not_what_it_is_called_gives_way_to_the_next() {
        struct Miscalled(Fake);
        impl Switch for Miscalled {
            fn open(_: u64) -> Result<Self, Error> {
                Err(Error::Unsupported)
            }
            fn display(&self) -> u64 {
                7
            }
            fn usual(&self) -> f64 {
                60.0
            }
            fn rates(&self) -> &[f64] {
                &self.0.rates
            }
            fn now(&self) -> Option<f64> {
                self.0.now
            }
            fn mode(&self, rate: f64) -> Option<i64> {
                self.0.mode(rate)
            }
            fn still_ours(&self) -> bool {
                self.0.still_ours()
            }
            // The mode called 47.95 Hz runs at 48.
            fn set(&mut self, rate: f64) -> Result<f64, Error> {
                let runs_at = if rate == 47.95 { 48.0 } else { rate };
                self.0.set(rate).map(|_| runs_at)
            }
            fn restore(&mut self) -> Restored {
                self.0.restore()
            }
        }
        let fake = Fake::with(&[23.98, 47.95, 60.0, 119.88]).switch.take();
        let mut matching = Matching {
            switch: fake.map(Miscalled),
            ..Matching::default()
        };
        let said = matching.tick(
            Wanted::Rate(24000.0 / 1001.0),
            &display(HdrStatus::Active),
            &mut |_| {},
        );
        assert_eq!(said.len(), 2);
        assert!(said[0].starts_with("the mode called 47.95 Hz runs at 48 Hz"));
        assert!(said[1].starts_with("23.98 Hz for 23.976 pictures a second, 1 refreshes"));
        assert_eq!(matching.switch.unwrap().0.asked, ["47.95", "23.98"]);
    }

    /// As if the display had last refused to go back this long ago, for the `n`th time.
    fn refused_ago(matching: &mut Matching<Fake>, ago: Duration, n: u32) {
        let then = Instant::now().checked_sub(ago);
        matching.stuck = Some((then.expect("the clock has run that long"), n));
    }

    #[test]
    fn a_display_that_will_not_go_back_is_not_said_to_be_back_and_is_asked_again() {
        let mut matching = Fake::with(&[50.0, 100.0, 120.0]);
        matching.switch.as_mut().unwrap().restores = vec![
            Restored::Failed(Error::Os("busy".into())),
            Restored::Failed(Error::Os("busy".into())),
        ];
        let on = display(HdrStatus::Active);
        let mut told = Vec::new();
        let mut before = |notice| told.push(notice);
        matching.tick(Wanted::Rate(50.0), &on, &mut before);

        // The window leaves full screen: the display refuses, and that is what is said.
        let said = matching.tick(Wanted::Usual, &on, &mut before);
        assert_eq!(
            said,
            ["the display would not go back to 120 Hz (busy): it is asked again"]
        );
        assert!(matching.changed());
        // Not at every look, though:
        assert!(matching.tick(Wanted::Usual, &on, &mut before).is_empty());
        assert_eq!(asked(&matching).len(), 2);
        // but a while later, quietly while it still refuses,
        refused_ago(&mut matching, ASKED_AGAIN_AFTER, 1);
        assert!(matching.tick(Wanted::Usual, &on, &mut before).is_empty());
        assert_eq!(asked(&matching).len(), 3);
        assert!(matching.changed());
        // then after twice as long, not before,
        refused_ago(&mut matching, ASKED_AGAIN_AFTER, 2);
        assert!(matching.tick(Wanted::Usual, &on, &mut before).is_empty());
        assert_eq!(asked(&matching).len(), 3);
        // and said once it has gone.
        refused_ago(&mut matching, ASKED_AGAIN_AFTER * 2, 2);
        assert_eq!(
            matching.tick(Wanted::Usual, &on, &mut before),
            ["back to 120 Hz"]
        );
        assert!(!matching.changed());
        assert!(matching.switch.is_none());
        // The film is told before every asking, the one that goes through as well, and
        // told at once of each that came to nothing.
        use Notice::{Changing, Unchanged};
        assert_eq!(
            told,
            [Changing, Changing, Unchanged, Changing, Unchanged, Changing]
        );
    }

    #[test]
    fn a_way_back_refused_is_forgotten_once_the_display_is_wanted_where_it_is() {
        let mut matching = Fake::with(&[50.0, 59.94, 100.0, 120.0]);
        let busy = || Restored::Failed(Error::Os("busy".into()));
        matching.switch.as_mut().unwrap().restores = vec![busy(), busy(), busy()];
        let on = display(HdrStatus::Active);
        let mut before = |_| {};
        matching.tick(Wanted::Rate(50.0), &on, &mut before);
        assert_eq!(matching.tick(Wanted::Usual, &on, &mut before).len(), 1);

        // Back in full screen with the same film, which wants the display where it is;
        // out again at once. That is a new way back: asked for now, and said if refused.
        assert!(
            matching
                .tick(Wanted::Rate(50.0), &on, &mut before)
                .is_empty()
        );
        assert_eq!(
            matching.tick(Wanted::Usual, &on, &mut before),
            ["the display would not go back to 120 Hz (busy): it is asked again"]
        );
        // The same after a change to another rate that went through.
        assert!(
            matching.tick(Wanted::Rate(59.94), &on, &mut before)[0]
                .starts_with("59.94 Hz for 59.94 pictures a second")
        );
        assert_eq!(
            matching.tick(Wanted::Usual, &on, &mut before),
            ["the display would not go back to 120 Hz (busy): it is asked again"]
        );
    }

    #[test]
    fn a_film_does_not_take_a_display_that_will_not_go_back_for_put_back() {
        let mut matching = Fake::with(&[50.0, 100.0, 120.0]);
        matching.switch.as_mut().unwrap().restores =
            vec![Restored::Failed(Error::Os("busy".into()))];
        let on = display(HdrStatus::Active);
        let mut before = |_| {};
        matching.tick(Wanted::Rate(50.0), &on, &mut before);
        // A film at 24 follows, which 120 Hz suits: the display is to go back, and does
        // not; the film is decided for again once it may be asked.
        let said = matching.tick(Wanted::Rate(24.0), &on, &mut before);
        assert_eq!(
            said,
            ["the display would not go back to 120 Hz (busy): it is asked again"]
        );
        assert!(
            matching
                .tick(Wanted::Rate(24.0), &on, &mut before)
                .is_empty()
        );
        refused_ago(&mut matching, ASKED_AGAIN_AFTER, 1);
        assert_eq!(
            matching.tick(Wanted::Rate(24.0), &on, &mut before),
            ["back to 120 Hz"]
        );
        assert!(
            matching
                .tick(Wanted::Rate(24.0), &on, &mut before)
                .is_empty()
        );
    }

    #[test]
    fn a_display_someone_else_has_changed_is_let_go() {
        let mut matching = Fake::with(&[50.0, 100.0, 120.0]);
        matching.switch.as_mut().unwrap().restores = vec![Restored::Left];
        let on = display(HdrStatus::Active);
        let mut before = |_| {};
        matching.tick(Wanted::Rate(50.0), &on, &mut before);
        let said = matching.tick(Wanted::Usual, &on, &mut before);
        assert_eq!(said, [LEFT]);
        assert!(matching.switch.is_none());
        assert!(matching.tick(Wanted::Usual, &on, &mut before).is_empty());
    }

    #[test]
    fn a_display_let_go_is_left_alone_for_as_long_as_the_same_is_wanted() {
        let mut matching = Fake::with(&[24.0, 48.0, 50.0, 100.0, 120.0]);
        matching.switch.as_mut().unwrap().restores = vec![Restored::Left];
        let on = display(HdrStatus::Active);
        let mut told = Vec::new();
        let mut before = |notice| told.push(notice);
        matching.tick(Wanted::Rate(50.0), &on, &mut before);
        // A film at 24 follows, for which the display is to go back to 120 Hz; the user
        // has put it at 60 meanwhile. That is left,
        assert_eq!(matching.tick(Wanted::Rate(24.0), &on, &mut before), [LEFT]);
        assert!(matching.switch.is_none());
        // and stays left: the display is not read again for the same film, to be put at
        // 48 or 24 Hz from where the user has it (reading it would be said, here).
        assert!(
            matching
                .tick(Wanted::Rate(24.0), &on, &mut before)
                .is_empty()
        );
        assert!(matching.switch.is_none());
        // Another film is another matter.
        assert_eq!(
            matching.tick(Wanted::Rate(25.0), &on, &mut before),
            [
                "the display's rates cannot be read: display detection is not available on \
              this system"
            ]
        );
        // The film was told that the change it was last stopped for did not happen.
        assert_eq!(told.last(), Some(&Notice::Unchanged));
    }

    #[test]
    fn nothing_is_done_while_nothing_is_wanted() {
        let mut matching = Matching::<RateSwitch>::default();
        let display = display(HdrStatus::Unsupported);
        let mut told = 0;
        let mut before = |notice| told += u32::from(notice == Notice::Changing);
        assert!(
            matching
                .tick(Wanted::Hold, &display, &mut before)
                .is_empty()
        );
        assert!(
            matching
                .tick(Wanted::Usual, &display, &mut before)
                .is_empty()
        );
        assert!(!matching.changed());
        assert_eq!(matching.check(&display), None);
        assert_eq!(told, 0);
    }
}

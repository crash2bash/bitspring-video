//! The display's refresh rate kept in step with the film, for as long as one plays.
//!
//! Which rate suits which film is `bsv_display::rate`'s to say; changing the display and
//! putting it back is `bsv_display::RateSwitch`'s. Here is when: the window tells what it
//! wants at every look ([`Wanted`]), and each change of that is acted on once and said
//! once. The display is never left changed: whatever was asked for last, dropping this puts
//! it back, and so does the system itself should the program end without doing so.

use std::time::{Duration, Instant};

use bsv_display::rate::{choose, refreshes};
use bsv_display::{Display, HdrStatus, RateSwitch};

/// What the window wants of the display's rate just now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wanted {
    /// A film of this many pictures a second fills the screen.
    Rate(f64),
    /// Not known yet (a file is being opened): whatever is in force stays.
    Hold,
    /// The display as the user has it.
    Usual,
}

/// How long after a change the display is looked at again for what else changed with it.
/// The system takes a moment to say whether HDR is still on.
const SETTLED_AFTER: Duration = Duration::from_secs(3);

/// A display and a film's rate, in thousandths of a picture a second.
type Key = (u64, u64);

#[derive(Default)]
pub struct Matching {
    switch: Option<RateSwitch>,
    /// What was last decided for, so that it is decided, and said, once.
    decided: Option<Key>,
    /// Where a mode turned out not to be what it was called, or took HDR away with it:
    /// not tried again in this run.
    refused: Vec<Key>,
    /// When the display was last changed, and what its HDR was before.
    changed: Option<(Instant, HdrStatus)>,
}

impl Matching {
    /// Act on what the window wants, on the display it is on. `before` is called each
    /// time the display is about to change its rate (it goes dark as it does). Returns
    /// what to tell the user, if anything: the display was changed, put back, or cannot
    /// be made to suit.
    pub fn tick(
        &mut self,
        wanted: Wanted,
        display: &Display,
        before: &mut dyn FnMut(),
    ) -> Vec<String> {
        let fps = match wanted {
            Wanted::Hold => return Vec::new(),
            Wanted::Usual => return self.put_back(before).into_iter().collect(),
            Wanted::Rate(fps) => fps,
        };
        let key = (display.id, (fps * 1000.0).round() as u64);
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
        }
        self.decided = Some(key);
        if self.switch.is_none() {
            match RateSwitch::new(display.id) {
                Ok(switch) => self.switch = Some(switch),
                Err(e) => {
                    said.push(format!("the display's rates cannot be read: {e}"));
                    return said;
                }
            }
        }
        let switch = self.switch.as_mut().expect("just made");
        let usual = switch.usual();
        let film = format!("{} pictures a second", hz(fps));
        let chosen = if self.refused.contains(&key) {
            Some(usual)
        } else {
            choose(fps, switch.rates(), usual)
        };
        match chosen {
            None => {
                let was = if restore(switch, before) {
                    "back to"
                } else {
                    "left at"
                };
                self.changed = None;
                said.push(format!(
                    "no rate of this display ({} Hz) is a whole multiple of {film}: {was} {} Hz",
                    list(switch.rates()),
                    hz(usual)
                ));
            }
            Some(rate) if rate == usual => {
                self.changed = None;
                if restore(switch, before) {
                    said.push(format!("back to {} Hz", hz(usual)));
                } else if let Some(each) = refreshes(fps, usual) {
                    said.push(format!(
                        "{} Hz suits {film} as it is, {each} refreshes each",
                        hz(usual)
                    ));
                }
            }
            Some(rate) if switch.now() == Some(rate) => {}
            Some(rate) => {
                before();
                match switch.set(rate) {
                    Ok(runs_at) => match refreshes(fps, runs_at) {
                        Some(each) => {
                            self.changed = Some((Instant::now(), display.hdr));
                            said.push(format!(
                            "{} Hz for {film}, {each} refreshes each (the display was at {} Hz)",
                            hz(runs_at),
                            hz(usual)
                        ));
                        }
                        None => {
                            restore(switch, before);
                            self.changed = None;
                            self.refused.push(key);
                            said.push(format!(
                            "the mode called {} Hz runs at {} Hz, no whole multiple of {film}: back to {} Hz",
                            hz(rate),
                            hz(runs_at),
                            hz(usual)
                        ));
                        }
                    },
                    Err(e) => {
                        self.refused.push(key);
                        said.push(format!(
                            "the display would not change to {} Hz: {e}",
                            hz(rate)
                        ));
                    }
                }
            }
        }
        said
    }

    /// The display has been asked about again: see that the change of rate changed nothing
    /// else. A mode at another rate can be one without HDR, which matters more to the
    /// picture than its rate does.
    pub fn check(&mut self, display: &Display, before: &mut dyn FnMut()) -> Option<String> {
        let (at, hdr_before) = self.changed?;
        let switch = self.switch.as_mut()?;
        if switch.display() != display.id || at.elapsed() < SETTLED_AFTER {
            return None;
        }
        self.changed = None;
        if display.hdr == hdr_before {
            return None;
        }
        let at_rate = switch.now().unwrap_or(switch.usual());
        restore(switch, before);
        self.refused.extend(self.decided);
        Some(format!(
            "at {} Hz the display's HDR is {} where it was {}: back to {} Hz",
            hz(at_rate),
            hdr(display.hdr),
            hdr(hdr_before),
            hz(switch.usual())
        ))
    }

    /// Whether the display is running at a rate of our choosing just now.
    pub fn changed(&self) -> bool {
        self.switch.as_ref().is_some_and(|s| s.now().is_some())
    }

    /// The display as it was found, and nothing remembered of what was decided: the next
    /// film is decided for afresh, from the rate the user has the display at then.
    pub fn put_back(&mut self, before: &mut dyn FnMut()) -> Option<String> {
        self.decided = None;
        self.changed = None;
        let mut switch = self.switch.take()?;
        restore(&mut switch, before).then(|| format!("back to {} Hz", hz(switch.usual())))
    }
}

/// Put the display back, saying so first if that changes it. Returns whether it did.
fn restore(switch: &mut RateSwitch, before: &mut dyn FnMut()) -> bool {
    if switch.now().is_some() {
        before();
    }
    switch.restore()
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

    #[test]
    fn nothing_is_done_while_nothing_is_wanted() {
        let mut matching = Matching::default();
        let display = Display {
            id: 0,
            name: "None".into(),
            builtin: false,
            connection: None,
            width: 0,
            height: 0,
            refresh_hz: 60.0,
            wide_gamut: false,
            hdr: HdrStatus::Unsupported,
            luminance: bsv_display::Luminance {
                peak_nits: 100.0,
                min_nits: None,
                max_frame_avg_nits: None,
                source: bsv_display::LuminanceSource::Assumed,
            },
            edid: None,
            os: bsv_display::OsReport::Unknown,
        };
        let mut told = 0;
        let mut before = || told += 1;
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
        assert_eq!(matching.check(&display, &mut before), None);
        assert_eq!(told, 0);
    }
}

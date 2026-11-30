//! Sharing films with the person's television, as a window's interface runs it: a switch,
//! the folders, the televisions let in, and the question a television puts when it asks to
//! be let in. The serving itself is [`Share`]; this keeps it in step with the preferences and
//! carries the question to the interface and the answer back.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::prefs::Preferences;
use crate::share::{Seen, Share};

/// How long a television's question waits for the person: a little less than the server
/// holds it open for, so that the answer given at the last moment still counts.
const QUESTION_STANDS: Duration = Duration::from_secs(110);
/// How long after a television last read a film the computer is kept from going to sleep:
/// long enough for a pause to fetch something from the kitchen, not for a night.
const AWAKE_AFTER: Duration = Duration::from_secs(600);
/// How often it is looked whether the folders are still there (a disk may be unplugged).
const FOLDERS_LOOKED_AT: Duration = Duration::from_secs(5);

/// A television asking to be let in, and what the person said, once they have.
struct Question {
    name: String,
    code: String,
    answer: Option<bool>,
}

/// Where the server's thread leaves a question and waits for the answer.
#[derive(Default)]
struct Desk {
    question: Mutex<Option<Question>>,
    changed: Condvar,
}

pub struct Sharing {
    /// The file the televisions let in are kept in, beside the preferences.
    store: PathBuf,
    share: Option<Share>,
    desk: Arc<Desk>,
    /// Why it is on and yet not serving.
    error: Option<String>,
    /// Which of the folders are not there, and when that was looked at.
    missing: Vec<bool>,
    looked: Option<Instant>,
}

/// What the interface shows of it (see `Sharing` in `macos/Model.swift`).
#[derive(Clone, Serialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SharingState {
    /// The person wants it on; `serving` says whether it is.
    on: bool,
    serving: bool,
    /// What this computer is listed as on a television.
    name: String,
    folders: Vec<FolderState>,
    televisions: Vec<Seen>,
    /// A television is asking to be let in.
    asking: Option<AskingState>,
    /// A television is reading a film, or was a little while ago: do not go to sleep.
    keep_awake: bool,
    error: Option<String>,
}

#[derive(Clone, Serialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
struct FolderState {
    /// Its last part: what the television lists it as.
    name: String,
    path: String,
    /// It is not there now (a disk not plugged in), so it is not served.
    missing: bool,
}

#[derive(Clone, Serialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
struct AskingState {
    name: String,
    code: String,
}

impl Sharing {
    /// `preferences` is the preferences' file: the televisions are kept beside it.
    pub fn new(preferences: &Path, prefs: &Preferences) -> Sharing {
        let mut sharing = Sharing {
            store: preferences.with_file_name("shared.json"),
            share: None,
            desk: Arc::default(),
            error: None,
            missing: Vec::new(),
            looked: None,
        };
        sharing.apply(prefs);
        sharing
    }

    /// The preferences changed (the switch, a folder added or taken away): serve accordingly.
    pub fn apply(&mut self, prefs: &Preferences) {
        self.looked = None;
        if !prefs.share_on {
            self.stop();
            return;
        }
        let folders: Vec<PathBuf> = prefs.share_folders.iter().map(PathBuf::from).collect();
        if let Some(share) = &self.share {
            share.set_folders(&folders);
            return;
        }
        let desk = self.desk.clone();
        let approve = Box::new(move |name: &str, code: &str| ask(&desk, name, code));
        match Share::start(
            &crate::share::computer_name(),
            &folders,
            &self.store,
            approve,
        ) {
            Ok(share) => {
                println!(
                    "Sharing: on, as \"{}\", {} folder(s), port {}",
                    share.name(),
                    share.folders().len(),
                    share.port()
                );
                self.share = Some(share);
                self.error = None;
            }
            Err(e) => {
                eprintln!("[warn] cannot share films with the television: {e}");
                self.error = Some(e.to_string());
            }
        }
    }

    fn stop(&mut self) {
        self.error = None;
        // A television waiting for an answer is refused: nobody is serving it any more.
        *self.desk.question.lock().unwrap() = None;
        self.desk.changed.notify_all();
        if self.share.take().is_some() {
            println!("Sharing: off");
        }
    }

    /// The person answered the television that is asking.
    pub fn answer(&mut self, yes: bool) {
        if let Some(question) = self.desk.question.lock().unwrap().as_mut() {
            println!(
                "Sharing: \"{}\" {}",
                question.name,
                if yes { "let in" } else { "refused" }
            );
            question.answer = Some(yes);
        }
        self.desk.changed.notify_all();
    }

    /// No longer let in the television known by `id`.
    pub fn forget(&mut self, id: &str) {
        if let Some(share) = &self.share {
            share.forget(id);
            println!("Sharing: a television was forgotten");
        }
    }

    pub fn state(&mut self, prefs: &Preferences) -> SharingState {
        // Whether a folder is there is asked of the disk: not at every drawing of the state.
        if self.missing.len() != prefs.share_folders.len()
            || self
                .looked
                .is_none_or(|at| at.elapsed() > FOLDERS_LOOKED_AT)
        {
            self.missing = prefs
                .share_folders
                .iter()
                .map(|folder| !Path::new(folder).is_dir())
                .collect();
            self.looked = Some(Instant::now());
        }
        let folders = prefs
            .share_folders
            .iter()
            .zip(&self.missing)
            .map(|(folder, missing)| FolderState {
                name: Path::new(folder)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| folder.clone()),
                path: folder.clone(),
                missing: *missing,
            })
            .collect();
        let asking = self
            .desk
            .question
            .lock()
            .unwrap()
            .as_ref()
            .filter(|question| question.answer.is_none())
            .map(|question| AskingState {
                name: question.name.clone(),
                code: question.code.clone(),
            });
        SharingState {
            on: prefs.share_on,
            serving: self.share.is_some(),
            name: self
                .share
                .as_ref()
                .map(|share| share.name().to_string())
                .unwrap_or_default(),
            folders,
            televisions: self
                .share
                .as_ref()
                .map(|share| share.televisions())
                .unwrap_or_default(),
            asking,
            keep_awake: self
                .share
                .as_ref()
                .is_some_and(|share| share.read_within(AWAKE_AFTER)),
            error: self.error.clone(),
        }
    }
}

impl Drop for Sharing {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Put a television's question on the desk and wait for the person: on the server's thread.
/// No answer in time, or sharing switched off meanwhile, is a no.
fn ask(desk: &Desk, name: &str, code: &str) -> bool {
    let mut question = desk.question.lock().unwrap();
    *question = Some(Question {
        name: name.to_string(),
        code: code.to_string(),
        answer: None,
    });
    println!("Sharing: \"{name}\" asks to be let in, showing the code {code}");
    let until = Instant::now() + QUESTION_STANDS;
    loop {
        let Some(asked) = question.as_ref() else {
            return false;
        };
        if let Some(answer) = asked.answer {
            *question = None;
            return answer;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            *question = None;
            return false;
        }
        question = desk.changed.wait_timeout(question, left).unwrap().0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    /// The question as the interface would be shown it.
    fn shown(desk: &Desk) -> Option<(String, String)> {
        let question = desk.question.lock().unwrap();
        question
            .as_ref()
            .filter(|q| q.answer.is_none())
            .map(|q| (q.name.clone(), q.code.clone()))
    }

    fn until_shown(desk: &Desk) -> (String, String) {
        for _ in 0..200 {
            if let Some(found) = shown(desk) {
                return found;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("the question never came");
    }

    #[test]
    fn a_question_waits_for_its_answer() {
        for yes in [true, false] {
            let desk = Arc::new(Desk::default());
            let asking = {
                let desk = desk.clone();
                thread::spawn(move || ask(&desk, "Living room", "4821"))
            };
            assert_eq!(
                until_shown(&desk),
                ("Living room".to_string(), "4821".to_string())
            );
            desk.question.lock().unwrap().as_mut().unwrap().answer = Some(yes);
            desk.changed.notify_all();
            assert_eq!(asking.join().unwrap(), yes);
            assert_eq!(shown(&desk), None, "an answered question is put away");
        }
    }

    #[test]
    fn switching_off_refuses_whoever_is_asking() {
        let desk = Arc::new(Desk::default());
        let asking = {
            let desk = desk.clone();
            thread::spawn(move || ask(&desk, "Living room", "4821"))
        };
        until_shown(&desk);
        *desk.question.lock().unwrap() = None;
        desk.changed.notify_all();
        assert!(!asking.join().unwrap());
    }

    #[test]
    fn the_state_follows_the_preferences() {
        let base = std::env::temp_dir().join(format!("bsv-sharing-test-{}", std::process::id()));
        let films = base.join("Films");
        std::fs::create_dir_all(&films).unwrap();
        let mut prefs = Preferences::default();
        let mut sharing = Sharing::new(&base.join("settings.json"), &prefs);
        let off = sharing.state(&prefs);
        assert!(!off.on && !off.serving && off.folders.is_empty());

        prefs.set("shareAdd", &films.to_string_lossy());
        prefs.set("shareAdd", &base.join("Gone").to_string_lossy());
        prefs.set("shareOn", "1");
        sharing.apply(&prefs);
        let on = sharing.state(&prefs);
        assert!(on.on && on.serving, "{:?}", on.error);
        assert_eq!(on.folders.len(), 2);
        assert_eq!(on.folders[0].name, "Films");
        assert!(!on.folders[0].missing && on.folders[1].missing);
        assert!(on.televisions.is_empty() && on.asking.is_none() && !on.keep_awake);
        assert!(!on.name.is_empty());

        prefs.set("shareOn", "0");
        sharing.apply(&prefs);
        assert!(!sharing.state(&prefs).serving);
        let _ = std::fs::remove_dir_all(base);
    }
}

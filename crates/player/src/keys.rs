//! Which key does what. Each interface reads a key by its place on the keyboard and names it
//! (`Space`, `Left`, `F`, `Comma`...), so that a key is the same whatever the keyboard's
//! language; it then looks the name up here. The user can give an action another key; only
//! what they changed is kept in the settings.
//!
//! Some keys are not here and stay as they are: Escape, everything with Command or Ctrl, and
//! Shift, which makes a step longer (a minute instead of five seconds, a second instead of a
//! tenth).

use std::collections::BTreeMap;

use serde::Serialize;

/// Every action a key can do, with its key unless the user chose another. In the order the
/// settings list them.
pub const ACTIONS: [(&str, &str); 24] = [
    ("pause", "Space"),
    ("seek-back", "Left"),
    ("seek-forward", "Right"),
    ("volume-up", "Up"),
    ("volume-down", "Down"),
    ("mute", "M"),
    ("fullscreen", "F"),
    ("next", "N"),
    ("previous", "P"),
    ("chapter-next", "PageDown"),
    ("chapter-previous", "PageUp"),
    ("skip", "G"),
    ("subtitles", "S"),
    ("sound", "A"),
    ("subtitles-earlier", "Z"),
    ("subtitles-later", "X"),
    ("slower", "BracketLeft"),
    ("faster", "BracketRight"),
    ("normal-speed", "Delete"),
    ("frame-back", "Comma"),
    ("frame-forward", "Period"),
    ("queue", "L"),
    ("signal", "I"),
    ("sleep", "T"),
];

/// The names a key can have.
pub const NAMES: [&str; 72] = [
    "A",
    "B",
    "C",
    "D",
    "E",
    "F",
    "G",
    "H",
    "I",
    "J",
    "K",
    "L",
    "M",
    "N",
    "O",
    "P",
    "Q",
    "R",
    "S",
    "T",
    "U",
    "V",
    "W",
    "X",
    "Y",
    "Z",
    "0",
    "1",
    "2",
    "3",
    "4",
    "5",
    "6",
    "7",
    "8",
    "9",
    "Space",
    "Left",
    "Right",
    "Up",
    "Down",
    "PageUp",
    "PageDown",
    "Home",
    "End",
    "Return",
    "Tab",
    "Delete",
    "ForwardDelete",
    "Comma",
    "Period",
    "Slash",
    "Semicolon",
    "Quote",
    "BracketLeft",
    "BracketRight",
    "Minus",
    "Equal",
    "Backquote",
    "Backslash",
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "F11",
    "F12",
];

fn is_action(name: &str) -> bool {
    ACTIONS.iter().any(|(action, _)| *action == name)
}

fn is_key(name: &str) -> bool {
    NAMES.contains(&name)
}

/// An action and its key, as the interface is told; `key` is empty for none.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Binding {
    pub action: &'static str,
    pub key: String,
    /// The key it has unless changed.
    pub usual: &'static str,
}

/// The key of every action: the usual one unless `changed` says otherwise.
pub fn bindings(changed: &BTreeMap<String, String>) -> Vec<Binding> {
    ACTIONS
        .iter()
        .map(|&(action, usual)| Binding {
            action,
            key: changed
                .get(action)
                .cloned()
                .unwrap_or_else(|| usual.to_string()),
            usual,
        })
        .collect()
}

/// Give `action` the key `key` (empty for none). An action that had that key loses it: one
/// key does one thing. Returns whether anything changed.
pub fn assign(changed: &mut BTreeMap<String, String>, action: &str, key: &str) -> bool {
    if !is_action(action) || !(key.is_empty() || is_key(key)) {
        return false;
    }
    let before = changed.clone();
    if !key.is_empty() {
        for binding in bindings(changed) {
            if binding.key == key && binding.action != action {
                changed.insert(binding.action.to_string(), String::new());
            }
        }
    }
    changed.insert(action.to_string(), key.to_string());
    // What is the usual again is not kept.
    for (action, usual) in ACTIONS {
        if changed.get(action).is_some_and(|key| key == usual) {
            changed.remove(action);
        }
    }
    *changed != before
}

/// Drop anything a settings file holds that is not an action and a key.
pub fn tidy(changed: &mut BTreeMap<String, String>) {
    changed.retain(|action, key| is_action(action) && (key.is_empty() || is_key(key)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_of(changed: &BTreeMap<String, String>, action: &str) -> String {
        bindings(changed)
            .into_iter()
            .find(|b| b.action == action)
            .unwrap()
            .key
    }

    #[test]
    fn a_key_given_to_one_action_is_taken_from_another() {
        let mut changed = BTreeMap::new();
        assert!(assign(&mut changed, "skip", "Return"));
        assert_eq!(key_of(&changed, "skip"), "Return");
        // S belongs to the subtitles: given to pause, the subtitles have none.
        assert!(assign(&mut changed, "pause", "S"));
        assert_eq!(key_of(&changed, "pause"), "S");
        assert_eq!(key_of(&changed, "subtitles"), "");
        // Back to the usual key: nothing kept for it.
        assert!(assign(&mut changed, "skip", "G"));
        assert!(!changed.contains_key("skip"));
    }

    #[test]
    fn only_actions_and_keys_are_taken() {
        let mut changed = BTreeMap::new();
        assert!(!assign(&mut changed, "launch", "Space"));
        assert!(!assign(&mut changed, "pause", "Hyper"));
        changed.insert("nothing".into(), "Space".into());
        changed.insert("mute".into(), "F12".into());
        tidy(&mut changed);
        assert_eq!(changed.len(), 1);
    }
}

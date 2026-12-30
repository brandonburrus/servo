//! Which shortcuts the quick window can have. The owner chooses it, since every likely one is taken by
//! macOS or by another app.

use serde::Serialize;
use serde_json::Value;
use std::process::{Command, Stdio};
use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut};

/// Why a shortcut can't be taken. The page has the words.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Refusal {
    /// It would take the keys that text is written with.
    Bare,
    /// macOS uses it.
    System,
    /// Every app has it, or may.
    Apps,
    Other,
}

const CTRL: Modifiers = Modifiers::CONTROL;
const ALT: Modifiers = Modifiers::ALT;
const SHIFT: Modifiers = Modifiers::SHIFT;
const CMD: Modifiers = Modifiers::SUPER;

/// What macOS has by itself, with the number that its settings know it by. The owner can turn those off
/// or change them.
const USUAL: [(&str, Modifiers, Code); 16] = [
    ("27", CMD, Code::Backquote),
    ("28", CMD.union(SHIFT), Code::Digit3),
    ("29", CMD.union(SHIFT).union(CTRL), Code::Digit3),
    ("30", CMD.union(SHIFT), Code::Digit4),
    ("31", CMD.union(SHIFT).union(CTRL), Code::Digit4),
    ("32", CTRL, Code::ArrowUp),
    ("33", CTRL, Code::ArrowDown),
    ("52", ALT.union(CMD), Code::KeyD),
    ("60", CTRL, Code::Space),
    ("61", CTRL.union(ALT), Code::Space),
    ("64", CMD, Code::Space),
    ("65", ALT.union(CMD), Code::Space),
    ("79", CTRL, Code::ArrowLeft),
    ("81", CTRL, Code::ArrowRight),
    ("98", CMD.union(SHIFT), Code::Slash),
    ("184", CMD.union(SHIFT), Code::Digit5),
];

/// What macOS has and nobody can change: the apps, quitting by force, locking, emoji, and VoiceOver.
const FIXED: [(Modifiers, Code); 10] = [
    (CMD, Code::Tab),
    (CMD.union(SHIFT), Code::Tab),
    (CTRL, Code::Tab),
    (CTRL.union(SHIFT), Code::Tab),
    (ALT.union(CMD), Code::Escape),
    (CTRL.union(CMD), Code::KeyQ),
    (CMD.union(SHIFT), Code::KeyQ),
    (CTRL.union(CMD), Code::Space),
    (CMD, Code::F5),
    (ALT.union(CMD), Code::F5),
];

/// The keys as macOS numbers them, for what the owner changed in its settings.
const NUMBERS: [(u64, Code); 65] = [
    (0, Code::KeyA),
    (1, Code::KeyS),
    (2, Code::KeyD),
    (3, Code::KeyF),
    (4, Code::KeyH),
    (5, Code::KeyG),
    (6, Code::KeyZ),
    (7, Code::KeyX),
    (8, Code::KeyC),
    (9, Code::KeyV),
    (11, Code::KeyB),
    (12, Code::KeyQ),
    (13, Code::KeyW),
    (14, Code::KeyE),
    (15, Code::KeyR),
    (16, Code::KeyY),
    (17, Code::KeyT),
    (18, Code::Digit1),
    (19, Code::Digit2),
    (20, Code::Digit3),
    (21, Code::Digit4),
    (22, Code::Digit6),
    (23, Code::Digit5),
    (24, Code::Equal),
    (25, Code::Digit9),
    (26, Code::Digit7),
    (27, Code::Minus),
    (28, Code::Digit8),
    (29, Code::Digit0),
    (30, Code::BracketRight),
    (31, Code::KeyO),
    (32, Code::KeyU),
    (33, Code::BracketLeft),
    (34, Code::KeyI),
    (35, Code::KeyP),
    (36, Code::Enter),
    (37, Code::KeyL),
    (38, Code::KeyJ),
    (39, Code::Quote),
    (40, Code::KeyK),
    (41, Code::Semicolon),
    (42, Code::Backslash),
    (43, Code::Comma),
    (44, Code::Slash),
    (45, Code::KeyN),
    (46, Code::KeyM),
    (47, Code::Period),
    (48, Code::Tab),
    (49, Code::Space),
    (50, Code::Backquote),
    (51, Code::Backspace),
    (53, Code::Escape),
    (96, Code::F5),
    (97, Code::F6),
    (98, Code::F7),
    (99, Code::F3),
    (100, Code::F8),
    (101, Code::F9),
    (103, Code::F11),
    (109, Code::F10),
    (111, Code::F12),
    (118, Code::F4),
    (120, Code::F2),
    (122, Code::F1),
    (123, Code::ArrowLeft),
];

pub type Taken = Vec<(Modifiers, Code)>;

/// Why `key` can't open the quick window, where macOS has `taken`.
pub fn refusal(key: &str, taken: &[(Modifiers, Code)]) -> Option<Refusal> {
    let Ok(Shortcut { mods, key, .. }) = key.parse::<Shortcut>() else {
        return Some(Refusal::Other);
    };
    if mods.difference(SHIFT).is_empty() {
        return Some(Refusal::Bare);
    }
    if taken.contains(&(mods, key)) || FIXED.contains(&(mods, key)) {
        return Some(Refusal::System);
    }
    // `⌘` with a key, and with `⇧`, are the menus of every app. `⌥` and a key write a character.
    let is_common = mods.difference(SHIFT) == CMD || mods.difference(SHIFT) == ALT;
    (is_common && !is_function(key)).then_some(Refusal::Apps)
}

fn is_function(key: Code) -> bool {
    let name = key.to_string();
    name.strip_prefix('F')
        .is_some_and(|it| it.parse::<u8>().is_ok())
}

/// What macOS uses on this Mac.
pub fn of_macos() -> Taken {
    changed(&settings().unwrap_or_default())
}

/// The part of macOS's settings with its shortcuts. It only has those that were ever changed.
fn settings() -> Option<Value> {
    let read = Command::new("/usr/bin/defaults")
        .args(["export", "com.apple.symbolichotkeys", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let json = Command::new("/usr/bin/plutil")
        .args(["-convert", "json", "-o", "-", "-"])
        .stdin(read.stdout?)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    serde_json::from_slice(&json.stdout).ok()
}

/// What macOS has by itself, with what `settings` say of it.
fn changed(settings: &Value) -> Taken {
    let all = settings
        .get("AppleSymbolicHotKeys")
        .and_then(Value::as_object);
    let of = |id: &str| all.and_then(|it| it.get(id));
    let mut taken: Taken = USUAL
        .iter()
        .filter(|(id, ..)| of(id).is_none())
        .map(|(_, mods, key)| (*mods, *key))
        .collect();
    for one in all.into_iter().flat_map(|it| it.values()) {
        let is_on = one.get("enabled").is_some_and(|it| {
            it.as_bool().unwrap_or_default() || it.as_u64().is_some_and(|it| it != 0)
        });
        if !is_on {
            continue;
        }
        // Its character, its key, and what is held with it.
        let numbers = one.pointer("/value/parameters");
        let number = |at: usize| numbers.and_then(|it| it.get(at)).and_then(Value::as_u64);
        let key = NUMBERS.iter().find(|(it, _)| Some(*it) == number(1));
        if let (Some((_, key)), Some(held)) = (key, number(2)) {
            let mut mods = Modifiers::empty();
            for (bit, it) in [(17, SHIFT), (18, CTRL), (19, ALT), (20, CMD)] {
                mods.set(it, held >> bit & 1 == 1);
            }
            taken.push((mods, *key));
        }
    }
    taken
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn takes_only_what_is_free() {
        let of = |key| refusal(key, &changed(&Value::Null));
        assert_eq!(of("Alt+Cmd+KeyS"), None);
        assert_eq!(of("Ctrl+Shift+Space"), None);
        assert_eq!(of("Cmd+F6"), None);
        assert_eq!(of("KeyS"), Some(Refusal::Bare));
        assert_eq!(of("Shift+KeyS"), Some(Refusal::Bare));
        assert_eq!(of("Cmd+Space"), Some(Refusal::System));
        assert_eq!(of("Ctrl+Alt+Space"), Some(Refusal::System));
        assert_eq!(of("Cmd+Tab"), Some(Refusal::System));
        assert_eq!(of("Cmd+KeyC"), Some(Refusal::Apps));
        assert_eq!(of("Shift+Cmd+KeyZ"), Some(Refusal::Apps));
        assert_eq!(of("Alt+KeyE"), Some(Refusal::Apps));
        assert_eq!(of("Alt+Cmd+Nothing"), Some(Refusal::Other));
    }

    #[test]
    fn follows_what_the_owner_changed_in_macos() {
        let taken = changed(&json!({ "AppleSymbolicHotKeys": {
            // Spotlight is off, and the keyboards change with ⌥⌘S.
            "64": { "enabled": false, "value": { "parameters": [32, 49, 1_048_576], "type": "standard" } },
            "60": { "enabled": true, "value": { "parameters": [115, 1, 1_572_864], "type": "standard" } },
        }}));
        assert_eq!(refusal("Ctrl+Space", &taken), None);
        assert_eq!(refusal("Alt+Cmd+KeyS", &taken), Some(Refusal::System));
        assert!(!taken.contains(&(CMD, Code::Space)));
        assert!(taken.contains(&(CTRL, Code::ArrowUp)));
    }
}

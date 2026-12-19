//! Reading `keybinds.json`: a person's keys laid over the defaults.
//!
//! The file is context, then action, then the key or keys that run it:
//!
//! ```json
//! { "prompt": { "newline": ["shift+enter", "alt+j"] }, "transcript": { "top": [] } }
//! ```
//!
//! An entry replaces what the action had, and `[]` leaves it with no key. What a
//! file gets wrong is a warning and never a refusal to start: the entry is dropped
//! and the action keeps what it had, because a surface that will not open over a
//! typo is a surface the typo cannot be fixed from.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use jsonc_parser::{JsonValue, ParseOptions, parse_to_value};

use crate::keymap::{Context, DEFS, Key, KeyAction, Keymap};

const FILE: &str = "keybinds.json";

/// The keys in `home/keybinds.json`, and what to say about the parts of it that
/// could not be used. No home and no file are both the defaults, said nowhere.
pub(crate) fn load(home: Option<&Path>) -> (Keymap, Vec<String>) {
    let Some(home) = home else {
        return (Keymap::default(), Vec::new());
    };
    let path = home.join(FILE);
    match fs::read_to_string(&path) {
        Ok(text) => from_text(&text),
        Err(error) if error.kind() == ErrorKind::NotFound => (Keymap::default(), Vec::new()),
        Err(error) => (
            Keymap::default(),
            vec![format!(
                "{FILE}: could not read {}: {error}; using the default keys",
                path.display()
            )],
        ),
    }
}

/// The keys a file's text says, with a warning for each thing it got wrong.
pub(crate) fn from_text(text: &str) -> (Keymap, Vec<String>) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut warnings = Vec::new();
    let contexts = match parse_to_value(text, &strict()) {
        Ok(Some(JsonValue::Object(contexts))) => contexts,
        // A file of nothing but comments is a file that sets nothing.
        Ok(None) => return (Keymap::default(), warnings),
        Ok(Some(_)) => {
            warnings.push(format!(
                "{FILE}: the file must be an object of contexts; using the default keys"
            ));
            return (Keymap::default(), warnings);
        }
        Err(error) => {
            warnings.push(format!("{FILE}: {error}; using the default keys"));
            return (Keymap::default(), warnings);
        }
    };
    let overrides = read(contexts, &mut warnings);
    let keys = apply(overrides, &mut warnings);
    (Keymap::from_keys(keys), warnings)
}

/// The same strictness the config files are read with (`core/src/config/files.rs`):
/// comments and trailing commas, and none of the other JSON5 extensions. The two
/// are the same dialect so a person never has to remember which file takes what.
fn strict() -> ParseOptions {
    ParseOptions {
        allow_comments: true,
        allow_loose_object_property_names: false,
        allow_trailing_commas: true,
        allow_missing_commas: false,
        allow_single_quoted_strings: false,
        allow_hexadecimal_numbers: false,
        allow_unary_plus_numbers: false,
        allow_bare_decimal_point_numbers: false,
        allow_non_finite_numbers: false,
        allow_extended_string_escapes: false,
    }
}

/// One action a file moves, and the keys it moves it to.
struct Override {
    action: KeyAction,
    keys: Vec<Key>,
    /// Whether the file said `[]`: the one way to leave an action with no key.
    unbinds: bool,
}

/// The entries of a file that name an action a person may move, in a fixed order
/// whatever order the file wrote them in.
fn read(contexts: jsonc_parser::JsonObject<'_>, warnings: &mut Vec<String>) -> Vec<Override> {
    let mut overrides = Vec::new();
    for (name, value) in sorted(contexts) {
        let Some(context) = Context::from_id(&name) else {
            warnings.push(format!("{FILE}: `{name}` is not a context; ignored"));
            continue;
        };
        let JsonValue::Object(actions) = value else {
            warnings.push(format!("{FILE}: `{name}` must be an object of actions"));
            continue;
        };
        for (id, value) in sorted(actions) {
            let label = format!("{name}.{id}");
            let Some(action) = KeyAction::named(context, &id) else {
                warnings.push(format!("{FILE}: `{label}` is not an action; ignored"));
                continue;
            };
            if action.def().fixed {
                warnings.push(format!("{FILE}: `{label}` is fixed and cannot be changed"));
                continue;
            }
            let Some((texts, unbinds)) = texts(value, &label, warnings) else {
                continue;
            };
            let mut keys = Vec::new();
            for text in &texts {
                match Key::parse(text).and_then(|key| usable(key, context)) {
                    Ok(key) if !keys.contains(&key) => keys.push(key),
                    Ok(_) => {}
                    Err(why) => warnings.push(format!("{FILE}: `{label}`: {why}")),
                }
            }
            // A line whose every key was refused is a typo, not a wish to lose the
            // action: it keeps what it had.
            if keys.is_empty() && !unbinds {
                continue;
            }
            overrides.push(Override {
                action,
                keys,
                unbinds,
            });
        }
    }
    overrides.sort_by_key(|moved| moved.action as usize);
    overrides
}

/// An object's entries by name, so what is said about a file does not depend on
/// the order a parser happened to hand them over in.
fn sorted<'a>(object: jsonc_parser::JsonObject<'a>) -> BTreeMap<String, JsonValue<'a>> {
    object
        .into_iter()
        .map(|(name, value)| (name.into_owned(), value))
        .collect()
}

/// The key texts an entry holds, and whether it said `[]`: one string, or a list of
/// them. Only an empty list unbinds. A list of things that are not keys is a typo,
/// and the action keeps what it had.
fn texts(
    value: JsonValue<'_>,
    label: &str,
    warnings: &mut Vec<String>,
) -> Option<(Vec<String>, bool)> {
    match value {
        JsonValue::String(text) => Some((vec![text.into_owned()], false)),
        JsonValue::Array(items) => {
            let items: Vec<_> = items.into_iter().collect();
            let unbinds = items.is_empty();
            let mut texts = Vec::new();
            for item in items {
                match item {
                    JsonValue::String(text) => texts.push(text.into_owned()),
                    _ => warnings.push(format!(
                        "{FILE}: `{label}` lists something that is not a key"
                    )),
                }
            }
            Some((texts, unbinds))
        }
        _ => {
            warnings.push(format!("{FILE}: `{label}` must be a key or a list of keys"));
            None
        }
    }
}

/// Whether `key` can be given to an action of `context`.
///
/// Three things are not up for giving: the keys that always get a person out of
/// whatever has the keyboard, the keys another action that cannot move already
/// holds, and the characters a line is typed with wherever one is.
fn usable(key: Key, context: Context) -> Result<Key, String> {
    // `Esc` however it is held, because it cancels or denies however it is held.
    let interrupt = Key::parse("ctrl+c").is_ok_and(|held| held == key);
    if key.is_escape() || interrupt {
        return Err(format!(
            "`{key}` always interrupts or cancels, so it is not for another action"
        ));
    }
    if key.is_typing() && !context.binds_characters() {
        return Err(format!(
            "`{key}` types a character here; hold ctrl or alt with it"
        ));
    }
    let holder = DEFS.iter().find(|def| {
        def.fixed
            && def.context.competes_with(context)
            && def
                .keys
                .iter()
                .any(|text| Key::parse(text).is_ok_and(|held| held == key))
    });
    match holder {
        Some(def) => Err(format!(
            "`{key}` belongs to `{}`, which is fixed",
            def.action
        )),
        None => Ok(key),
    }
}

/// The keys every action ends on once `overrides` are laid over the defaults.
///
/// A key is one action's in a set. When two overrides ask for it, neither gets it.
/// When one asks for a key a default holds, the override wins and the action that
/// held it loses that key alone. Every one of those is a warning that names both
/// sides, because the person wrote one of them and did not write the other.
fn apply(mut overrides: Vec<Override>, warnings: &mut Vec<String>) -> Vec<Vec<Key>> {
    let mut claims: HashMap<(Context, Key), Vec<KeyAction>> = HashMap::new();
    for moved in &overrides {
        for key in &moved.keys {
            claims
                .entry((moved.action.context().set(), *key))
                .or_default()
                .push(moved.action);
        }
    }
    let mut contested: Vec<_> = claims.iter().filter(|(_, held)| held.len() > 1).collect();
    contested.sort_by_key(|((set, key), _)| (*set as usize, key.to_string()));
    for ((set, key), held) in contested {
        let names: Vec<String> = held.iter().map(|action| format!("`{action}`")).collect();
        warnings.push(format!(
            "{FILE}: {} all claim `{key}`; none of them gets it",
            names.join(", ")
        ));
        for moved in &mut overrides {
            if moved.action.context().set() == *set {
                moved.keys.retain(|other| other != key);
            }
        }
    }
    // An override that lost every key to a contest keeps what it had, as one that
    // never had a usable key does.
    overrides.retain(|moved| !moved.keys.is_empty() || moved.unbinds);

    let mut keys = Keymap::default_keys();
    let moved_actions: Vec<KeyAction> = overrides.iter().map(|moved| moved.action).collect();
    for moved in &overrides {
        keys[moved.action as usize].clone_from(&moved.keys);
    }
    for moved in &overrides {
        for key in &moved.keys {
            for def in DEFS {
                let held = &mut keys[def.action as usize];
                let takes = def.context.competes_with(moved.action.context())
                    && def.action != moved.action
                    && !moved_actions.contains(&def.action)
                    && held.contains(key);
                if !takes {
                    continue;
                }
                held.retain(|other| other != key);
                let left = if held.is_empty() {
                    " and has no key left"
                } else {
                    ""
                };
                warnings.push(format!(
                    "{FILE}: `{key}` now runs `{}`, so `{}` no longer has it{left}",
                    moved.action, def.action
                ));
            }
        }
    }
    keys
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use super::*;

    fn press(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    fn key(text: &str) -> Key {
        Key::parse(text).unwrap_or_else(|error| panic!("{text}: {error}"))
    }

    /// The keys the file leaves an action, written the way a file writes them.
    fn written(keymap: &Keymap, action: KeyAction) -> Vec<String> {
        keymap.keys(action).iter().map(Key::to_string).collect()
    }

    fn one_warning(warnings: &[String]) -> &str {
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        &warnings[0]
    }

    /// A directory of its own for one test, cleared if an earlier run left it.
    fn temporary() -> std::path::PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "servo-agent-tui-keymap-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn nothing_to_read_is_the_defaults_and_says_nothing() {
        for text in ["", "  // only a note\n", "{}", r#"{ "prompt": {} }"#] {
            let (keymap, warnings) = from_text(text);
            assert!(warnings.is_empty(), "{text:?}: {warnings:?}");
            assert_eq!(
                written(&keymap, KeyAction::Newline),
                ["shift+enter"],
                "{text:?}"
            );
        }
    }

    #[test]
    fn an_entry_replaces_the_keys_an_action_had() {
        let (keymap, warnings) = from_text(
            r#"{
                // a note, and a comma left trailing
                "prompt": { "newline": ["shift+enter", "Alt+J"], "line_start": "ctrl+a", },
                "transcript": { "top": [] },
            }"#,
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            written(&keymap, KeyAction::Newline),
            ["shift+enter", "alt+j"]
        );
        assert_eq!(
            written(&keymap, KeyAction::LineStart),
            ["ctrl+a"],
            "a string is one key, and it replaces `home`"
        );
        assert!(
            keymap.keys(KeyAction::Top).is_empty(),
            "an empty list unbinds"
        );
        assert_eq!(
            written(&keymap, KeyAction::LineEnd),
            ["end", "ctrl+e"],
            "an action the file does not name keeps its keys"
        );
        assert_eq!(
            keymap.focus(&press(KeyCode::Char('j'), KeyModifiers::ALT)),
            Some(KeyAction::Newline)
        );
        assert_eq!(
            keymap.focus(&press(KeyCode::Home, KeyModifiers::NONE)),
            None,
            "the entry replaced `home`, which is not an alias that survives it"
        );
    }

    #[test]
    fn the_same_key_twice_in_a_list_is_one_key() {
        let (keymap, warnings) = from_text(r#"{ "prompt": { "newline": ["alt+j", "ALT+J"] } }"#);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(written(&keymap, KeyAction::Newline), ["alt+j"]);
    }

    #[test]
    fn a_picker_takes_a_letter_where_the_field_cannot() {
        let (keymap, warnings) = from_text(r#"{ "picker": { "next": ["n"] } }"#);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            keymap.picker(&press(KeyCode::Char('n'), KeyModifiers::NONE)),
            Some(KeyAction::PickerNext)
        );
        assert_eq!(
            keymap.picker(&press(KeyCode::Char('j'), KeyModifiers::NONE)),
            None,
            "the entry replaced `j`, which no longer moves the pick"
        );
        assert_eq!(
            keymap.picker(&press(KeyCode::Down, KeyModifiers::NONE)),
            None,
            "and so did the arrow"
        );
    }

    #[test]
    fn a_file_that_cannot_be_read_leaves_the_defaults_and_says_where() {
        for text in [
            "{ \"prompt\": ",
            "[]",
            "{ 'prompt': {} }",
            "{ \"prompt\": {} } }",
        ] {
            let (keymap, warnings) = from_text(text);
            let said = one_warning(&warnings);
            assert!(said.starts_with("keybinds.json: "), "{said}");
            assert!(said.ends_with("using the default keys"), "{said}");
            assert_eq!(written(&keymap, KeyAction::Newline), ["shift+enter"]);
        }
        let (_, warnings) = from_text("{\n  \"prompt\": {\n    \"newline\" 1 }\n}");
        assert!(
            one_warning(&warnings).contains("line 3"),
            "the position is named: {warnings:?}"
        );
    }

    #[test]
    fn what_names_nothing_is_ignored_with_the_name_it_used() {
        let (keymap, warnings) = from_text(
            r#"{ "promt": {}, "prompt": { "newlin": "alt+j", "newline": "alt+k" }, "picker": [] }"#,
        );
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert!(
            warnings
                .iter()
                .any(|said| said.contains("`promt` is not a context"))
        );
        assert!(
            warnings
                .iter()
                .any(|said| said.contains("`prompt.newlin` is not an action"))
        );
        assert!(
            warnings
                .iter()
                .any(|said| said.contains("`picker` must be an object"))
        );
        assert_eq!(
            written(&keymap, KeyAction::Newline),
            ["alt+k"],
            "the rest of the file is read"
        );
    }

    #[test]
    fn an_entry_that_is_not_a_key_keeps_what_the_action_had() {
        let (keymap, warnings) = from_text(
            r#"{ "prompt": { "newline": 3, "submit": ["ctrl+shift+a", 4], "delete_word": [] } }"#,
        );
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert!(
            warnings
                .iter()
                .any(|said| said.contains("`prompt.newline` must be a key"))
        );
        assert!(
            warnings
                .iter()
                .any(|said| said.contains("`prompt.submit`: ") && said.contains("character"))
        );
        assert!(
            warnings
                .iter()
                .any(|said| said.contains("`prompt.submit` lists something that is not a key"))
        );
        assert_eq!(written(&keymap, KeyAction::Newline), ["shift+enter"]);
        assert_eq!(
            written(&keymap, KeyAction::Submit),
            ["enter"],
            "an entry with no usable key is a typo, not a wish to lose Enter"
        );
        assert!(
            keymap.keys(KeyAction::DeleteWord).is_empty(),
            "an empty list is the wish"
        );
    }

    /// Only `[]` is a wish to lose the key: a list with nothing in it that is a key
    /// is a typo, and the action keeps what it had.
    #[test]
    fn a_list_of_things_that_are_not_keys_does_not_unbind() {
        for text in [
            r#"{ "prompt": { "submit": [null] } }"#,
            r#"{ "prompt": { "submit": [4] } }"#,
            r#"{ "prompt": { "submit": [["enter"]] } }"#,
        ] {
            let (keymap, warnings) = from_text(text);
            assert_eq!(warnings.len(), 1, "{text}: {warnings:?}");
            assert!(warnings[0].contains("not a key"), "{warnings:?}");
            assert_eq!(written(&keymap, KeyAction::Submit), ["enter"], "{text}");
        }
    }

    /// `Esc` cancels and denies however it is held, so no action can be given a held
    /// `Esc`: the claim is the surface's, not a default of a table.
    #[test]
    fn esc_is_not_for_giving_however_it_is_held() {
        for text in [
            r#"{ "approval": { "next": "shift+esc" } }"#,
            r#"{ "prompt": { "newline": "ctrl+alt+esc" } }"#,
        ] {
            let (keymap, warnings) = from_text(text);
            assert!(
                one_warning(&warnings).contains("always interrupts or cancels"),
                "{text}: {warnings:?}"
            );
            assert_eq!(written(&keymap, KeyAction::ApprovalNext), ["down"]);
            assert_eq!(written(&keymap, KeyAction::Newline), ["shift+enter"]);
        }
    }

    #[test]
    fn the_keys_that_leave_cannot_be_given_away() {
        let (keymap, warnings) = from_text(
            r#"{ "prompt": { "newline": ["esc", "ctrl+c"], "interrupt": "ctrl+k" },
                 "completion": { "next": "ctrl+c" } }"#,
        );
        assert_eq!(warnings.len(), 4, "{warnings:?}");
        assert!(
            warnings
                .iter()
                .any(|said| said.contains("`prompt.interrupt` is fixed"))
        );
        assert_eq!(written(&keymap, KeyAction::Newline), ["shift+enter"]);
        assert_eq!(written(&keymap, KeyAction::CompletionNext), ["down"]);
        assert_eq!(
            keymap.focus(&press(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Some(KeyAction::Interrupt)
        );
    }

    #[test]
    fn a_key_a_fixed_action_holds_is_not_for_giving() {
        let (keymap, warnings) = from_text(r#"{ "picker": { "next": ["enter"] } }"#);
        let said = one_warning(&warnings);
        assert!(
            said.contains("`enter` belongs to `picker.choose`, which is fixed"),
            "{said}"
        );
        assert_eq!(written(&keymap, KeyAction::PickerNext), ["down", "j"]);
    }

    #[test]
    fn a_letter_is_text_wherever_a_line_is_typed() {
        for text in [
            r#"{ "prompt": { "newline": "j" } }"#,
            r#"{ "transcript": { "top": "space" } }"#,
            r#"{ "completion": { "next": "n" } }"#,
            r#"{ "approval": { "next": "j" } }"#,
        ] {
            let (_, warnings) = from_text(text);
            assert!(
                one_warning(&warnings).contains("types a character here"),
                "{text}: {warnings:?}"
            );
        }
    }

    #[test]
    fn an_override_takes_a_key_from_the_default_that_held_it_and_says_so() {
        let (keymap, warnings) =
            from_text(r#"{ "prompt": { "cursor_left": ["left", "ctrl+b"] } }"#);
        let said = one_warning(&warnings);
        assert!(
            said.contains(
                "`ctrl+b` now runs `prompt.cursor_left`, so `transcript.page_up` no longer has it"
            ),
            "{said}"
        );
        assert_eq!(
            written(&keymap, KeyAction::PageUp),
            ["pageup"],
            "the action loses the one key and keeps the rest"
        );
        assert_eq!(
            keymap.focus(&press(KeyCode::Char('b'), KeyModifiers::CONTROL)),
            Some(KeyAction::CursorLeft)
        );
    }

    #[test]
    fn a_default_that_loses_its_only_key_is_told_so() {
        let (keymap, warnings) = from_text(r#"{ "prompt": { "newline": "ctrl+w" } }"#);
        let said = one_warning(&warnings);
        assert!(
            said.contains("`prompt.delete_word` no longer has it and has no key left"),
            "{said}"
        );
        assert!(keymap.keys(KeyAction::DeleteWord).is_empty());
    }

    #[test]
    fn two_overrides_for_one_key_leave_it_with_neither() {
        let (keymap, warnings) = from_text(
            r#"{ "prompt": { "newline": ["alt+j", "shift+enter"] },
                 "transcript": { "toggle_output": "alt+j" } }"#,
        );
        let said = one_warning(&warnings);
        assert!(
            said.contains("`prompt.newline`, `transcript.toggle_output` all claim `alt+j`"),
            "{said}"
        );
        assert_eq!(written(&keymap, KeyAction::Newline), ["shift+enter"]);
        assert_eq!(
            written(&keymap, KeyAction::ToggleOutput),
            ["ctrl+o"],
            "an override left with nothing keeps its defaults"
        );
        assert_eq!(
            keymap.focus(&press(KeyCode::Char('j'), KeyModifiers::ALT)),
            None
        );
    }

    #[test]
    fn the_same_file_says_the_same_things_however_it_is_ordered() {
        let one =
            from_text(r#"{ "transcript": { "top": "alt+t" }, "prompt": { "newline": "alt+t" } }"#);
        let other =
            from_text(r#"{ "prompt": { "newline": "alt+t" }, "transcript": { "top": "alt+t" } }"#);
        assert_eq!(one.1, other.1);
    }

    #[test]
    fn a_file_is_read_from_the_home_and_a_missing_one_is_not_a_problem() {
        let home = temporary();
        let (keymap, warnings) = load(Some(&home));
        assert!(warnings.is_empty());
        assert_eq!(written(&keymap, KeyAction::Newline), ["shift+enter"]);

        fs::write(
            home.join(FILE),
            "\u{feff}{ \"prompt\": { \"newline\": \"alt+j\" } }",
        )
        .unwrap();
        let (keymap, warnings) = load(Some(&home));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            written(&keymap, KeyAction::Newline),
            ["alt+j"],
            "a byte-order mark is ignored"
        );

        let (keymap, warnings) = load(None);
        assert!(warnings.is_empty());
        assert_eq!(written(&keymap, KeyAction::Newline), ["shift+enter"]);
        let _ = fs::remove_dir_all(home);
    }

    #[test]
    fn a_file_that_cannot_be_opened_leaves_the_defaults_and_says_where() {
        let home = temporary();
        // A directory where the file should be reads as an error that is not "missing".
        fs::create_dir(home.join(FILE)).unwrap();
        let (keymap, warnings) = load(Some(&home));
        let said = one_warning(&warnings);
        assert!(
            said.contains("could not read") && said.contains(FILE),
            "{said}"
        );
        assert_eq!(written(&keymap, KeyAction::Newline), ["shift+enter"]);
        let _ = fs::remove_dir_all(home);
    }

    #[test]
    fn every_key_in_a_default_keymap_is_free_of_what_usable_refuses() {
        // The defaults are written by hand, and a default `usable` would refuse is a
        // binding no file could write back.
        for def in DEFS.iter().filter(|def| !def.fixed) {
            for text in def.keys {
                assert!(
                    usable(key(text), def.context).is_ok(),
                    "{} starts on {text}",
                    def.action
                );
            }
        }
    }
}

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
use std::path::{Path, PathBuf};

use jsonc_parser::cst::{CstInputValue, CstRootNode};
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
pub(crate) fn usable(key: Key, context: Context) -> Result<Key, String> {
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

/// Lay `changes` over `home/keybinds.json` and write the result, keeping every
/// comment on an entry the changes do not touch, and every such entry.
///
/// An action whose keys are its defaults has no entry, so the file says only what
/// a person changed. A file that is not valid JSONC is left as it is: the screen
/// that asked cannot tell what a person meant by the rest of it. So is a file the
/// edit would not change the way it was asked to, such as one that names a heading
/// twice, where the loader reads the last and the edit would have written the first.
pub(crate) fn write(home: &Path, changes: &[(KeyAction, Vec<Key>)]) -> Result<(), String> {
    let path = where_it_lives(&home.join(FILE));
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("could not read {}: {error}", path.display())),
    };
    let updated = edit_text(&text, changes)?;
    if updated == text {
        return Ok(());
    }
    check_reads_back(&text, &updated, changes)?;
    fs::create_dir_all(home)
        .and_then(|()| write_atomic(&path, &updated))
        .map_err(|error| format!("could not write {}: {error}", path.display()))
}

/// Where `path` is written: the file a link leads to, even one not made yet.
///
/// A file kept somewhere else and linked here is written where it lives, since a
/// rename over the link would swap it for a regular file and leave the original
/// saying what it did before. `canonicalize` cannot follow a link to nothing, so
/// the links are followed one at a time; a chain that goes round is left as it
/// is, and reading it says why it cannot be written.
fn where_it_lives(path: &Path) -> PathBuf {
    let mut path = path.to_path_buf();
    for _ in 0..MAX_LINKS {
        if let Ok(real) = fs::canonicalize(&path) {
            return real;
        }
        let Ok(link) = fs::read_link(&path) else {
            return path;
        };
        path = path.parent().map_or(link.clone(), |dir| dir.join(&link));
    }
    path
}

/// The links followed to a file before it is taken to go round.
const MAX_LINKS: usize = 40;

/// Refuse an edit that would not read back as asked.
///
/// The keys of each action `changes` names are what the file has to say
/// afterwards, and the loader is the only reader that counts, so it is the one
/// asked. The rest keep theirs, bar the keys the changes took or gave up: an
/// action that held a default a change took has none until it is let go.
fn check_reads_back(
    before: &str,
    after: &str,
    changes: &[(KeyAction, Vec<Key>)],
) -> Result<(), String> {
    let (was, _) = from_text(before);
    let (now, warnings) = from_text(after);
    let moved: Vec<Key> = changes
        .iter()
        .flat_map(|(action, keys)| was.keys(*action).iter().chain(keys))
        .copied()
        .collect();
    for def in DEFS {
        let keys = now.keys(def.action);
        let reads_back = match changes.iter().find(|(action, _)| *action == def.action) {
            Some((_, asked)) => keys == asked.as_slice(),
            None => {
                let kept = was.keys(def.action);
                kept.iter()
                    .chain(keys)
                    .all(|key| kept.contains(key) == keys.contains(key) || moved.contains(key))
            }
        };
        if !reads_back {
            let why =
                warnings
                    .first()
                    .map_or("it would not mean what it says".to_owned(), |warning| {
                        warning
                            .trim_start_matches(concat!("keybinds.json", ": "))
                            .to_owned()
                    });
            return Err(format!(
                "{FILE} would not read back as asked ({why}), so it was left as it is"
            ));
        }
    }
    Ok(())
}

/// `text` with each of `changes` set, or its entry removed when it says what the
/// defaults say.
fn edit_text(text: &str, changes: &[(KeyAction, Vec<Key>)]) -> Result<String, String> {
    let (bom, body) = match text.strip_prefix('\u{feff}') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let root = CstRootNode::parse(body, &strict())
        .map_err(|error| format!("{FILE} is not valid JSONC ({error}), so it was left as it is"))?;
    let object = root.object_value_or_create().ok_or_else(|| {
        format!("{FILE} holds something other than an object, so it was left as it is")
    })?;
    let defaults = Keymap::default_keys();
    for (action, keys) in changes {
        let def = action.def();
        let context = def.context.id();
        if *keys == defaults[*action as usize] {
            // An entry that says what the table says is noise, and a context left
            // with nothing in it is a heading over nothing.
            if let Some(actions) = object.object_value(context) {
                if let Some(entry) = actions.get(def.id) {
                    entry.remove();
                }
                if actions.properties().is_empty()
                    && let Some(entry) = object.get(context)
                {
                    entry.remove();
                }
            }
            continue;
        }
        let created = object.get(context).is_none();
        let actions = object.object_value_or_create(context).ok_or_else(|| {
            format!("`{context}` in {FILE} is not an object, so it was left as it is")
        })?;
        if created {
            object.ensure_multiline();
            actions.ensure_multiline();
        }
        let value = CstInputValue::Array(
            keys.iter()
                .map(|key| CstInputValue::String(key.to_string()))
                .collect(),
        );
        match actions.get(def.id) {
            Some(entry) => entry.set_value(value),
            None => {
                actions.append(def.id, value);
            }
        }
    }
    let mut out = root.to_string();
    if body.trim().is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(if bom { format!("\u{feff}{out}") } else { out })
}

/// `text` written to `path` all at once: a person's key file is never left half
/// written by a crash, and keeps the permissions it had.
fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let temp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let permissions = fs::metadata(path).ok().map(|meta| meta.permissions());
    let write = || -> std::io::Result<()> {
        let mut file = fs::File::create(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        if let Some(permissions) = permissions {
            fs::set_permissions(&temp, permissions)?;
        }
        fs::rename(&temp, path)
    };
    let written = write();
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written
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
            ["end"],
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

    /// The floated answer has nothing to type into, so a letter is bindable there
    /// as it is in a picker, and an action that moves takes its keys with it.
    #[test]
    fn the_box_takes_a_letter_and_a_moved_close_key_closes_it() {
        let (keymap, warnings) = from_text(r#"{ "aside": { "close": ["q"] } }"#);
        assert!(warnings.is_empty(), "{warnings:?}");
        let aside = |code| keymap.aside(&press(code, KeyModifiers::NONE));
        assert_eq!(aside(KeyCode::Char('q')), Some(KeyAction::AsideClose));
        assert_eq!(
            aside(KeyCode::Enter),
            None,
            "the entry replaced `enter`, which no longer closes the box"
        );
        assert_eq!(
            aside(KeyCode::Esc),
            Some(KeyAction::AsideCancel),
            "the keys that cannot be taken away are still there"
        );
        assert_eq!(
            keymap.focus(&press(KeyCode::Char('q'), KeyModifiers::NONE)),
            None,
            "the field's `q` is a letter it types"
        );
    }

    /// The box stands alone: a key moved there is no conflict with the same key in
    /// the picker, the field, or the transcript, and does not take it from them.
    #[test]
    fn a_key_given_to_the_box_conflicts_with_no_other_place() {
        let (keymap, warnings) = from_text(
            r#"{ "aside": { "scroll_down": "n", "top": "ctrl+o" },
                 "picker": { "next": "n" } }"#,
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        let ctrl_o = press(KeyCode::Char('o'), KeyModifiers::CONTROL);
        assert_eq!(keymap.aside(&ctrl_o), Some(KeyAction::AsideTop));
        assert_eq!(
            keymap.focus(&ctrl_o),
            Some(KeyAction::ToggleOutput),
            "the transcript keeps the key it had"
        );
        let n = press(KeyCode::Char('n'), KeyModifiers::NONE);
        assert_eq!(keymap.aside(&n), Some(KeyAction::AsideScrollDown));
        assert_eq!(keymap.picker(&n), Some(KeyAction::PickerNext));
    }

    /// Inside the box a key is one action's, like anywhere: two overrides asking for
    /// it get neither, and one asking for a key a default holds takes it and says so.
    #[test]
    fn two_actions_of_the_box_cannot_both_run_a_key() {
        let (keymap, warnings) =
            from_text(r#"{ "aside": { "scroll_down": "n", "page_down": "n" } }"#);
        let said = one_warning(&warnings);
        assert!(
            said.contains("`aside.scroll_down`, `aside.page_down` all claim `n`")
                || said.contains("`aside.page_down`, `aside.scroll_down` all claim `n`"),
            "{said}"
        );
        assert_eq!(written(&keymap, KeyAction::AsideScrollDown), ["down", "j"]);
        assert_eq!(written(&keymap, KeyAction::AsidePageDown), ["pagedown"]);

        let (keymap, warnings) = from_text(r#"{ "aside": { "page_down": ["pagedown", "j"] } }"#);
        let said = one_warning(&warnings);
        assert!(
            said.contains(
                "`j` now runs `aside.page_down`, so `aside.scroll_down` no longer has it"
            ),
            "{said}"
        );
        assert_eq!(written(&keymap, KeyAction::AsideScrollDown), ["down"]);
    }

    /// What closes the box however it is bound stays where a person expects it, as
    /// what cancels a picker does: the keys cannot be moved, and no other action
    /// can be given them.
    #[test]
    fn the_keys_that_always_close_the_box_cannot_be_moved_or_given_away() {
        let (keymap, warnings) = from_text(r#"{ "aside": { "cancel": "q" } }"#);
        assert!(
            one_warning(&warnings).contains("`aside.cancel` is fixed and cannot be changed"),
            "{warnings:?}"
        );
        assert_eq!(written(&keymap, KeyAction::AsideCancel), ["esc", "ctrl+c"]);
        for text in ["esc", "ctrl+c"] {
            let (keymap, warnings) =
                from_text(&format!(r#"{{ "aside": {{ "scroll_up": "{text}" }} }}"#));
            assert!(
                one_warning(&warnings).contains("always interrupts or cancels"),
                "{text}: {warnings:?}"
            );
            assert_eq!(written(&keymap, KeyAction::AsideScrollUp), ["up", "k"]);
        }
    }

    /// A change the `/keybinds` screen writes for the box is one the loader reads
    /// back as asked: it writes the action that gave a key up along with the one that
    /// took it, so the file holds no conflict.
    #[test]
    fn a_change_to_a_key_of_the_box_makes_a_file_the_loader_reads_back() {
        let (_, keymap) = written_then_read(
            "",
            &[
                (KeyAction::AsidePageDown, vec![key("n"), key("space")]),
                (KeyAction::AsideClose, vec![key("enter")]),
            ],
        );
        assert_eq!(written(&keymap, KeyAction::AsidePageDown), ["n", "space"]);
        assert_eq!(written(&keymap, KeyAction::AsideClose), ["enter"]);
        assert_eq!(written(&keymap, KeyAction::AsideCancel), ["esc", "ctrl+c"]);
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

    /// What the screen writes is what the loader reads back: the file is the one
    /// copy of what a person moved, so a round trip is the whole contract.
    fn written_then_read(text: &str, changes: &[(KeyAction, Vec<Key>)]) -> (String, Keymap) {
        let updated = edit_text(text, changes).expect("the edit applies");
        let (keymap, warnings) = from_text(&updated);
        assert!(warnings.is_empty(), "{updated}\n{warnings:?}");
        (updated, keymap)
    }

    #[test]
    fn a_change_to_no_file_makes_one_the_loader_reads_back() {
        let (updated, keymap) = written_then_read(
            "",
            &[(KeyAction::Newline, vec![key("alt+j"), key("shift+enter")])],
        );
        assert!(updated.ends_with('\n'), "{updated:?}");
        assert_eq!(
            written(&keymap, KeyAction::Newline),
            ["alt+j", "shift+enter"]
        );
        assert_eq!(written(&keymap, KeyAction::Submit), ["enter"]);
    }

    #[test]
    fn a_change_keeps_every_comment_and_every_entry_it_does_not_name() {
        let text = "{\n  // my keys\n  \"prompt\": {\n    \"delete_word\": [], // no\n    \"newline\": \"alt+j\",\n  },\n  /* scrolling */\n  \"transcript\": { \"top\": \"ctrl+t\" },\n}\n";
        let (updated, keymap) =
            written_then_read(text, &[(KeyAction::Newline, vec![key("alt+k")])]);
        for kept in [
            "// my keys",
            "// no",
            "/* scrolling */",
            "\"top\": \"ctrl+t\"",
        ] {
            assert!(updated.contains(kept), "{kept} was lost:\n{updated}");
        }
        assert_eq!(written(&keymap, KeyAction::Newline), ["alt+k"]);
        assert!(keymap.keys(KeyAction::DeleteWord).is_empty());
        assert_eq!(written(&keymap, KeyAction::Top), ["ctrl+t"]);
    }

    #[test]
    fn an_action_put_back_on_its_defaults_leaves_no_entry_and_no_empty_heading() {
        let text =
            "{ \"prompt\": { \"newline\": [\"alt+j\"] }, \"transcript\": { \"top\": \"ctrl+t\" } }";
        let (updated, keymap) =
            written_then_read(text, &[(KeyAction::Newline, vec![key("shift+enter")])]);
        assert!(!updated.contains("newline"), "{updated}");
        assert!(
            !updated.contains("\"prompt\""),
            "an empty heading stays: {updated}"
        );
        assert_eq!(written(&keymap, KeyAction::Newline), ["shift+enter"]);
        assert_eq!(written(&keymap, KeyAction::Top), ["ctrl+t"]);
    }

    #[test]
    fn no_keys_is_written_as_an_empty_list_and_read_back_as_unbound() {
        let (updated, keymap) = written_then_read("{}", &[(KeyAction::Top, Vec::new())]);
        assert!(updated.contains("[]"), "{updated}");
        assert!(keymap.keys(KeyAction::Top).is_empty());
    }

    #[test]
    fn two_actions_changed_together_are_one_edit() {
        let (_, keymap) = written_then_read(
            "",
            &[
                (KeyAction::CursorLeft, vec![key("left"), key("ctrl+b")]),
                (KeyAction::PageUp, vec![key("pageup")]),
            ],
        );
        assert_eq!(written(&keymap, KeyAction::CursorLeft), ["left", "ctrl+b"]);
        assert_eq!(written(&keymap, KeyAction::PageUp), ["pageup"]);
    }

    #[test]
    fn a_byte_order_mark_survives_the_edit() {
        let (updated, _) =
            written_then_read("\u{feff}{}", &[(KeyAction::Top, vec![key("ctrl+t")])]);
        assert!(updated.starts_with('\u{feff}'), "{updated:?}");
    }

    #[test]
    fn a_file_that_is_not_jsonc_is_refused_with_where_it_went_wrong() {
        let error = edit_text(
            "{\n  \"prompt\": {\n    \"newline\" 1 }\n}",
            &[(KeyAction::Top, vec![key("ctrl+t")])],
        )
        .expect_err("a broken file is not edited");
        assert!(
            error.contains("line 3") && error.contains("left as it is"),
            "{error}"
        );
        for text in ["[]", "3"] {
            let error = edit_text(text, &[(KeyAction::Top, vec![key("ctrl+t")])]).expect_err(text);
            assert!(error.contains("other than an object"), "{error}");
        }
        let error = edit_text(
            r#"{ "transcript": 3 }"#,
            &[(KeyAction::Top, vec![key("ctrl+t")])],
        )
        .expect_err("a heading that is not an object");
        assert!(error.contains("`transcript`"), "{error}");
    }

    #[test]
    fn a_change_is_written_to_the_home_and_a_broken_file_is_not_touched() {
        let home = temporary().join("nested");
        write(&home, &[(KeyAction::Top, vec![key("ctrl+t")])]).expect("the home is made");
        let (keymap, warnings) = load(Some(&home));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(written(&keymap, KeyAction::Top), ["ctrl+t"]);
        assert!(
            fs::read_dir(&home)
                .unwrap()
                .all(|entry| entry.unwrap().file_name() == FILE),
            "no temporary file is left behind"
        );

        fs::write(home.join(FILE), "{ nope").unwrap();
        let error = write(&home, &[(KeyAction::Top, vec![key("ctrl+y")])])
            .expect_err("a broken file is refused");
        assert!(error.contains("not valid JSONC"), "{error}");
        assert_eq!(fs::read_to_string(home.join(FILE)).unwrap(), "{ nope");
        let _ = fs::remove_dir_all(home.parent().unwrap());
    }

    /// A file kept somewhere else and linked into the home is written where it
    /// lives: a rename over the link would leave the original saying what it did
    /// before.
    #[cfg(unix)]
    #[test]
    fn a_linked_file_is_written_at_its_target() {
        let scratch = temporary();
        let home = scratch.join("home");
        let elsewhere = scratch.join("dotfiles");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&elsewhere).unwrap();
        fs::write(elsewhere.join("keybinds.json"), "{ // mine\n}\n").unwrap();
        std::os::unix::fs::symlink(elsewhere.join("keybinds.json"), home.join(FILE)).unwrap();

        write(&home, &[(KeyAction::Top, vec![key("ctrl+t")])]).expect("the change is written");

        assert!(
            fs::symlink_metadata(home.join(FILE))
                .unwrap()
                .file_type()
                .is_symlink(),
            "the link is still a link"
        );
        let target = fs::read_to_string(elsewhere.join("keybinds.json")).unwrap();
        assert!(
            target.contains("ctrl+t") && target.contains("// mine"),
            "{target}"
        );
        let _ = fs::remove_dir_all(scratch);
    }

    /// A link to a file not made yet is still the file's place: the first change
    /// makes the file where the link leads and leaves the link a link, whether it
    /// was written as a full path or a relative one.
    #[cfg(unix)]
    #[test]
    fn a_link_to_a_file_not_made_yet_is_written_at_its_target() {
        for relative in [false, true] {
            let scratch = temporary();
            let home = scratch.join("home");
            let elsewhere = scratch.join("dotfiles");
            fs::create_dir_all(&home).unwrap();
            fs::create_dir_all(&elsewhere).unwrap();
            let link = if relative {
                PathBuf::from("../dotfiles/keybinds.json")
            } else {
                elsewhere.join("keybinds.json")
            };
            std::os::unix::fs::symlink(&link, home.join(FILE)).unwrap();

            write(&home, &[(KeyAction::Top, vec![key("ctrl+t")])]).expect("the file is made");

            assert!(
                fs::symlink_metadata(home.join(FILE))
                    .unwrap()
                    .file_type()
                    .is_symlink(),
                "the link is still a link (relative: {relative})"
            );
            let target = fs::read_to_string(elsewhere.join("keybinds.json")).unwrap();
            assert!(target.contains("ctrl+t"), "{target}");
            let _ = fs::remove_dir_all(scratch);
        }
    }

    /// A link to a place that cannot hold the file is refused, and it stays the
    /// link it was: the person who made it meant the file to live there.
    #[cfg(unix)]
    #[test]
    fn a_link_into_a_directory_that_is_not_there_is_refused_and_left_alone() {
        let scratch = temporary();
        let home = scratch.join("home");
        fs::create_dir_all(&home).unwrap();
        let link = scratch.join("gone").join("keybinds.json");
        std::os::unix::fs::symlink(&link, home.join(FILE)).unwrap();

        let error = write(&home, &[(KeyAction::Top, vec![key("ctrl+t")])])
            .expect_err("there is nowhere to write");

        assert!(error.contains("could not write"), "{error}");
        assert_eq!(fs::read_link(home.join(FILE)).unwrap(), link);
        let _ = fs::remove_dir_all(scratch);
    }

    /// Links that lead round to themselves are not followed for ever, and are not
    /// replaced either.
    #[cfg(unix)]
    #[test]
    fn links_that_go_round_are_refused_and_left_alone() {
        let scratch = temporary();
        let home = scratch.join("home");
        fs::create_dir_all(&home).unwrap();
        std::os::unix::fs::symlink(home.join("other.json"), home.join(FILE)).unwrap();
        std::os::unix::fs::symlink(home.join(FILE), home.join("other.json")).unwrap();

        write(&home, &[(KeyAction::Top, vec![key("ctrl+t")])]).expect_err("it goes nowhere");

        assert!(
            fs::symlink_metadata(home.join(FILE))
                .unwrap()
                .file_type()
                .is_symlink(),
            "the link is still a link"
        );
        let _ = fs::remove_dir_all(scratch);
    }

    /// A key a file gave to one action took the default of another, and letting it
    /// go gives that back: resetting New line, or moving it to a free key, is an
    /// edit that restores Delete word's `Ctrl+W` without being asked to.
    #[test]
    fn letting_go_of_a_key_that_took_a_default_gives_the_default_back() {
        let home = temporary();
        fs::write(home.join(FILE), r#"{ "prompt": { "newline": "ctrl+w" } }"#).unwrap();
        let (keymap, _) = load(Some(&home));
        assert!(
            keymap.keys(KeyAction::DeleteWord).is_empty(),
            "it was taken"
        );

        let defaults = Keymap::default_keys()[KeyAction::Newline as usize].clone();
        write(&home, &[(KeyAction::Newline, defaults)]).expect("a reset is written");
        let (keymap, warnings) = load(Some(&home));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(written(&keymap, KeyAction::DeleteWord), ["ctrl+w"]);
        assert_eq!(written(&keymap, KeyAction::Newline), ["shift+enter"]);

        fs::write(home.join(FILE), r#"{ "prompt": { "newline": "ctrl+w" } }"#).unwrap();
        write(&home, &[(KeyAction::Newline, vec![key("alt+j")])]).expect("a free key is written");
        let (keymap, _) = load(Some(&home));
        assert_eq!(written(&keymap, KeyAction::DeleteWord), ["ctrl+w"]);
        assert_eq!(written(&keymap, KeyAction::Newline), ["alt+j"]);
        let _ = fs::remove_dir_all(home);
    }

    /// What an edit is not about keeps its keys: one that drops another action's
    /// entry would read back differently, and the keys it lost are none of the
    /// changes' to give.
    #[test]
    fn an_edit_that_loses_another_actions_entry_is_refused() {
        let before = r#"{ "prompt": { "newline": "alt+j", "delete_word": "alt+q" } }"#;
        let after = r#"{ "prompt": { "newline": "alt+k" } }"#;
        let error = check_reads_back(before, after, &[(KeyAction::Newline, vec![key("alt+k")])])
            .expect_err("Delete word lost Alt+Q");
        assert!(error.contains("would not read back as asked"), "{error}");
        check_reads_back(
            before,
            r#"{ "prompt": { "newline": "alt+k", "delete_word": "alt+q" } }"#,
            &[(KeyAction::Newline, vec![key("alt+k")])],
        )
        .expect("the same edit that keeps it is fine");
    }

    /// The loader is the reader that counts: an edit that would not read back as
    /// asked is refused rather than written. A heading named twice is read as its
    /// last, so an edit of its first would claim a change the next start undoes.
    #[test]
    fn an_edit_that_would_not_read_back_as_asked_is_refused() {
        let home = temporary();
        let text = r#"{ "prompt": { "newline": "alt+j" }, "prompt": { "newline": "alt+k" } }"#;
        fs::write(home.join(FILE), text).unwrap();
        let error = write(&home, &[(KeyAction::Newline, vec![key("alt+x")])])
            .expect_err("a file that reads back differently is not written");
        assert!(error.contains("would not read back as asked"), "{error}");
        assert_eq!(fs::read_to_string(home.join(FILE)).unwrap(), text);
        let _ = fs::remove_dir_all(home);
    }
}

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

use servo_agent_sdk::joined;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use jsonc_parser::cst::{CstInputValue, CstRootNode};
use jsonc_parser::{JsonValue, ParseOptions, parse_to_value};

use servo_agent_sdk::Warning;

use crate::keymap::{Context, DEFS, Key, KeyAction, Keymap};

const FILE: &str = "keybinds.json";

fn warn(message: String, hint: &str) -> Warning {
    Warning::new(message, hint)
}

/// The keys in `home/keybinds.json`, and what to say about the parts of it that
/// could not be used. No home and no file are both the defaults, said nowhere.
pub(crate) fn load(home: Option<&Path>) -> (Keymap, Vec<Warning>) {
    let Some(home) = home else {
        return (Keymap::default(), Vec::new());
    };
    let path = home.join(FILE);
    match fs::read_to_string(&path) {
        Ok(text) => from_text(&text),
        Err(error) if error.kind() == ErrorKind::NotFound => (Keymap::default(), Vec::new()),
        Err(error) => (
            Keymap::default(),
            vec![warn(
                format!(
                    "{FILE}: could not read {}: {error}; using the default keys",
                    path.display()
                ),
                "check the file's permissions allow reading it, then restart servo",
            )],
        ),
    }
}

/// The keys a file's text says, with a warning for each thing it got wrong.
pub(crate) fn from_text(text: &str) -> (Keymap, Vec<Warning>) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut warnings = Vec::new();
    let contexts = match parse_to_value(text, &strict()) {
        Ok(Some(JsonValue::Object(contexts))) => contexts,
        // A file of nothing but comments is a file that sets nothing.
        Ok(None) => return (Keymap::default(), warnings),
        Ok(Some(_)) => {
            warnings.push(warn(
                format!("{FILE}: the file must be an object of contexts; using the default keys"),
                "make the file an object of contexts, or delete it to use the default keys",
            ));
            return (Keymap::default(), warnings);
        }
        Err(error) => {
            warnings.push(warn(
                format!("{FILE}: {error}; using the default keys"),
                "fix the JSON syntax error reported here, or delete the file to use the default keys",
            ));
            return (Keymap::default(), warnings);
        }
    };
    let overrides = read(contexts, &mut warnings);
    let keys = apply(overrides, &mut warnings);
    (Keymap::from_keys(keys), warnings)
}

/// The same strictness the config files are read with (`core/src/config/files.rs`):
/// comments and trailing commas, and none of the other JSON5 extensions. The two
/// are the same dialect so a person never has to remember which file takes what, and
/// `testing/jsonc/cases.rs` holds them to it.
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
fn read(contexts: jsonc_parser::JsonObject<'_>, warnings: &mut Vec<Warning>) -> Vec<Override> {
    let mut overrides = Vec::new();
    let (mut no_context, mut no_action, mut fixed) = (Vec::new(), Vec::new(), Vec::new());
    for (name, value) in sorted(contexts) {
        let Some(context) = Context::from_id(&name) else {
            no_context.push(name);
            continue;
        };
        let JsonValue::Object(actions) = value else {
            warnings.push(warn(
                format!("{FILE}: {name} must be an object of actions"),
                "make the context an object mapping actions to keys, or remove it",
            ));
            continue;
        };
        for (id, value) in sorted(actions) {
            let label = format!("{name}.{id}");
            let Some(action) = KeyAction::named(context, &id) else {
                no_action.push(label);
                continue;
            };
            if action.def().fixed {
                fixed.push(label);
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
                    Err(why) => warnings.push(warn(
                        format!("{FILE}: {label}: {why}"),
                        "give this action a key the file accepts, or remove the entry",
                    )),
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
    for (names, one, many, hint) in [
        (
            no_context,
            "is not a context; ignored",
            "are not contexts; ignored",
            "keep only context names a keybind file supports, or remove the entry",
        ),
        (
            no_action,
            "is not an action; ignored",
            "are not actions; ignored",
            "use an action name the commands list, or remove the entry",
        ),
        (
            fixed,
            "is fixed and cannot be changed",
            "are fixed and cannot be changed",
            "remove the entry; fixed actions keep their keys",
        ),
    ] {
        if !names.is_empty() {
            let what = if names.len() == 1 { one } else { many };
            warnings.push(warn(format!("{FILE}: {} {what}", joined(&names)), hint));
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
    warnings: &mut Vec<Warning>,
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
                    _ => warnings.push(warn(
                        format!("{FILE}: {label} lists something that is not a key"),
                        "write every item in the list as a key name, or remove the non-key item",
                    )),
                }
            }
            Some((texts, unbinds))
        }
        _ => {
            warnings.push(warn(
                format!("{FILE}: {label} must be a key or a list of keys"),
                "set the action to a key name or a list of key names",
            ));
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
            "{key} always interrupts or cancels, so it is not for another action"
        ));
    }
    if key.is_typing() && !context.binds_characters() {
        return Err(format!(
            "{key} types a character here; hold ctrl or alt with it"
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
        Some(def) => Err(format!("{key} belongs to {}, which is fixed", def.action)),
        None => Ok(key),
    }
}

/// The keys every action ends on once `overrides` are laid over the defaults.
///
/// A key is one action's in a set. When two overrides ask for it, neither gets it.
/// When one asks for a key a default holds, the override wins and the action that
/// held it loses that key alone. Every one of those is a warning that names both
/// sides, because the person wrote one of them and did not write the other.
fn apply(mut overrides: Vec<Override>, warnings: &mut Vec<Warning>) -> Vec<Vec<Key>> {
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
        let names: Vec<String> = held.iter().map(|action| action.to_string()).collect();
        warnings.push(warn(
            format!(
                "{FILE}: {} all claim {key}; none of them gets it",
                names.join(", ")
            ),
            "give each action a different key, or remove one of the claims",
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
                let hint = if held.is_empty() {
                    "give the displaced action another key if you still need it, or change the overriding key"
                } else {
                    "change the overriding key if you did not mean to move it away from the other action"
                };
                warnings.push(warn(
                    format!(
                        "{FILE}: {key} now runs {}, so {} no longer has it{left}",
                        moved.action, def.action
                    ),
                    hint,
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
                            .message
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
            format!("{context} in {FILE} is not an object, so it was left as it is")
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
mod tests;

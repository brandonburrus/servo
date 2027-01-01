//! The settings under `tui`: which key sets what.
//!
//! What a surface draws with is a [`Presentation`], so a setting is one entry of the tree in
//! `schema`, one line of [`SETTINGS`], and one field there. A test holds the first two
//! together, and what a hint offers is what the tree lists.

use serde_json::Value;
use servo_agent_plugin_sdk::{
    AttentionKind, CommandLevel, EditingMode, KeyNames, Logo, NotifyMethod, Presentation,
    PromptLights, SubmitWhileRunning, ThinkingVerbosity, TranscriptVerbosity,
};

use super::error::ConfigError;
use super::extract::{bool_field, extract_strings, integer_field, key, located, string_field};
use super::files::Origins;
use super::rows::extract_rows;
use super::schema::{self, NOTIFIED_OF};
use super::{MIN_MAX_WIDTH, MOST_COMPLETIONS, NotifyDetached, TuiConfig, TuiStart};

/// What a key of `tui` sets.
enum Sets {
    /// `true` or `false`.
    Flag(fn(&mut Presentation) -> &mut bool),
    /// One of the words that the tree lists: how it is taken, which is refused for one that is
    /// none of them, and what the refusal calls it.
    Word(fn(&mut TuiConfig, &str) -> Option<()>, &'static str),
    /// Anything else, read out of `tui`.
    Other(fn(&mut TuiConfig, &Value, &Origins) -> Result<(), ConfigError>),
}

use Sets::{Flag, Other, Word};

const SETTINGS: &[(&str, Sets)] = &[
    (
        "bash_verbosity",
        Word(
            |tui, word| CommandLevel::parse(word).map(|it| tui.shown.commands = it),
            COMMAND_LEVEL,
        ),
    ),
    (
        "transcript_verbosity",
        Word(
            |tui, word| TranscriptVerbosity::parse(word).map(|it| tui.shown.transcript = it),
            TRANSCRIPT_VERBOSITY,
        ),
    ),
    (
        "submit_while_running",
        Word(
            |tui, word| {
                SubmitWhileRunning::parse(word).map(|it| tui.shown.submit_while_running = it)
            },
            "not a submit mode",
        ),
    ),
    ("notifications", Other(notifications)),
    (
        "editing_mode",
        Word(
            |tui, word| EditingMode::parse(word).map(|it| tui.shown.editing_mode = it),
            "not an editing mode",
        ),
    ),
    ("diff_tint", Flag(|shown| &mut shown.diff_tint)),
    (
        "start",
        Word(
            |tui, word| TuiStart::parse(word).map(|it| tui.start = it),
            "not a way to start",
        ),
    ),
    (
        "thinking_verbosity",
        Word(
            |tui, word| ThinkingVerbosity::parse(word).map(|it| tui.shown.thinking = it),
            "not a thinking verbosity",
        ),
    ),
    ("tips", Flag(|shown| &mut shown.tips)),
    ("motion", Flag(|shown| &mut shown.motion)),
    ("tab_status", Flag(|shown| &mut shown.tab_status)),
    ("max_completions", Other(max_completions)),
    (
        "key_names",
        Word(
            |tui, word| KeyNames::parse(word).map(|it| tui.shown.key_names = it),
            "no way to name keys",
        ),
    ),
    (
        "prompt_lights",
        Word(
            |tui, word| PromptLights::parse(word).map(|it| tui.shown.prompt_lights = it),
            "no kind of light",
        ),
    ),
    ("spelling", Flag(|shown| &mut shown.spelling)),
    (
        "logo",
        Word(
            |tui, word| Logo::parse(word).map(|it| tui.shown.logo = it),
            "no way to draw the mark",
        ),
    ),
    ("max_width", Other(max_width)),
    (
        "components",
        Other(|tui, block, origins| {
            if let Some(components) = block.get("components") {
                tui.shown.rows = extract_rows(components, origins)?;
            }
            Ok(())
        }),
    ),
];

pub(super) const COMMAND_LEVEL: &str = "not a command level";
pub(super) const TRANSCRIPT_VERBOSITY: &str = "not a transcript verbosity";

/// Take what `block`, the merged `tui`, sets.
pub(super) fn read(
    tui: &mut TuiConfig,
    block: &Value,
    origins: &Origins,
) -> Result<(), ConfigError> {
    for (name, sets) in SETTINGS {
        match sets {
            Flag(field) => {
                let path = key(&format!("tui.{name}"));
                if let Some(value) = bool_field(block, name, origins, &path)? {
                    *field(&mut tui.shown) = value;
                }
            }
            Word(take, what) => {
                let path = format!("tui.{name}");
                word(block, &path, origins, what, |word| take(tui, word))?;
            }
            Other(read) => read(tui, block, origins)?,
        }
    }
    Ok(())
}

/// What `take` makes of the word that `block` has at the last name of `path`, or `None` when it
/// sets none. One that `take` refuses is `what`, and the hint offers those of the tree.
pub(super) fn word<T>(
    block: &Value,
    path: &str,
    origins: &Origins,
    what: &str,
    take: impl FnOnce(&str) -> Option<T>,
) -> Result<Option<T>, ConfigError> {
    let at = key(path);
    let name = path.rsplit('.').next().unwrap_or(path);
    let Some(word) = string_field(block, name, origins, &at)? else {
        return Ok(None);
    };
    take(&word).map(Some).ok_or_else(|| {
        located(
            origins,
            &at,
            format!("{path} is {word}, which is {what}"),
            format!("use one of: {}", schema::words(&at).join(", ")),
        )
    })
}

fn notifications(tui: &mut TuiConfig, block: &Value, origins: &Origins) -> Result<(), ConfigError> {
    let Some(block) = block.get("notifications") else {
        return Ok(());
    };
    let told = "not a way to be told";
    let path = "tui.notifications.method";
    if let Some(method) = word(block, path, origins, told, NotifyMethod::parse)? {
        tui.shown.notifications.method = method;
    }
    if let Some(events) = block.get("on") {
        let path = key("tui.notifications.on");
        let events = extract_strings(events, origins, &path)?;
        if let Some(unknown) = events
            .iter()
            .find(|event| !NOTIFIED_OF.contains(&event.as_str()))
        {
            return Err(located(
                origins,
                &path,
                format!("tui.notifications.on has {unknown}, which is not something to be told of"),
                format!("use any of: {}", NOTIFIED_OF.join(", ")),
            ));
        }
        let on = |kind: AttentionKind| events.iter().any(|event| event == kind.as_str());
        tui.shown.notifications.needs_you = on(AttentionKind::NeedsYou);
        tui.shown.notifications.error = on(AttentionKind::Error);
        tui.shown.notifications.finished = on(AttentionKind::Finished);
    }
    let path = key("tui.notifications.min_work_s");
    if let Some(seconds) = integer_field(block, "min_work_s", origins, &path)? {
        tui.shown.notifications.min_work_s = seconds;
    }
    let path = "tui.notifications.detached";
    if let Some(way) = word(block, path, origins, told, NotifyDetached::parse)? {
        tui.notify_detached = way;
    }
    Ok(())
}

fn max_completions(
    tui: &mut TuiConfig,
    block: &Value,
    origins: &Origins,
) -> Result<(), ConfigError> {
    let path = key("tui.max_completions");
    if let Some(shown) = integer_field(block, "max_completions", origins, &path)? {
        tui.shown.max_completions = u8::try_from(shown)
            .ok()
            .filter(|shown| *shown <= MOST_COMPLETIONS)
            .ok_or_else(|| {
                located(
                    origins,
                    &path,
                    format!("sets tui.max_completions to {shown}"),
                    format!("use 1 to {MOST_COMPLETIONS}, or 0 for no completion list"),
                )
            })?;
    }
    Ok(())
}

/// `tui.max_width`: a number of columns, or `full` for all there are.
fn max_width(tui: &mut TuiConfig, block: &Value, origins: &Origins) -> Result<(), ConfigError> {
    let Some(width) = block.get("max_width") else {
        return Ok(());
    };
    if width.as_str() == Some("full") {
        tui.shown.max_width = None;
        return Ok(());
    }
    let columns = width.as_u64().filter(|columns| *columns >= MIN_MAX_WIDTH);
    let columns = columns.ok_or_else(|| {
        located(
            origins,
            &key("tui.max_width"),
            format!("sets tui.max_width to {width}"),
            format!("use {MIN_MAX_WIDTH} or more columns, or \"full\" for the whole terminal"),
        )
    })?;
    tui.shown.max_width = Some(u16::try_from(columns).unwrap_or(u16::MAX));
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::config::files::KeyPath;

    fn read_one(path: &KeyPath, value: Value) -> Result<TuiConfig, ConfigError> {
        let mut root = json!({});
        crate::config::load::insert_at(&mut root, path, value);
        let mut tui = TuiConfig::default();
        read(&mut tui, &root["tui"], &Origins::new()).map(|()| tui)
    }

    /// A setting that is in the tree alone would be taken from a file and do nothing.
    #[test]
    fn each_setting_of_the_tree_is_read_and_each_word_it_lists_is_taken() {
        let mut names = schema::names_below(&key("tui"));
        // Those of any plugin, which `tui` is as well.
        names.retain(|name| !["disabled", "hook_timeout_s"].contains(name));
        let mut read: Vec<&str> = SETTINGS.iter().map(|(name, _)| *name).collect();
        read.sort_unstable();
        let mut listed = names.clone();
        listed.sort_unstable();
        assert_eq!(read, listed);

        let nested = ["notifications.method", "notifications.detached"];
        for name in names.into_iter().chain(nested) {
            let path = key(&format!("tui.{name}"));
            let words = schema::words(&path);
            let mut seen: Vec<TuiConfig> = Vec::new();
            for word in words {
                let tui = read_one(&path, json!(word)).expect("a word of the tree is taken");
                assert!(!seen.contains(&tui), "{name}: {word} is like another");
                seen.push(tui);
            }
            if !words.is_empty() {
                let error = read_one(&path, json!("neither")).expect_err("no word of the tree");
                assert!(error.hint().contains(&words.join(", ")), "{error}");
            }
        }
    }

    #[test]
    fn each_flag_sets_a_field_of_its_own() {
        let mut seen: Vec<TuiConfig> = vec![TuiConfig::default()];
        for (name, sets) in SETTINGS {
            if matches!(sets, Flag(_)) {
                let path = key(&format!("tui.{name}"));
                let tui = read_one(&path, json!(false)).expect("read");
                assert!(!seen.contains(&tui), "{name}");
                seen.push(tui);
            }
        }
    }
}

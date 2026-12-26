//! How the page about permissions says things.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use servo_agent_sdk::{
    BrowserCell, PermissionAccess, PermissionMode, PermissionPattern, PermissionVerdict, Role,
};

use crate::text::plain;

/// What each verdict does, in the order the choices have.
pub(super) const VERDICTS: [PermissionVerdict; 3] = [
    PermissionVerdict::Deny,
    PermissionVerdict::Ask,
    PermissionVerdict::Allow,
];

/// The sign and the tone of what a verdict does.
pub(super) fn mark(verdict: PermissionVerdict) -> BrowserCell {
    match verdict {
        PermissionVerdict::Allow => BrowserCell::new("✓", Role::Key),
        PermissionVerdict::Ask => BrowserCell::new("?", Role::Steer),
        _ => BrowserCell::new("✗", Role::Alert),
    }
}

/// What becomes of what a rule names.
pub(super) fn group(verdict: PermissionVerdict) -> &'static str {
    match verdict {
        PermissionVerdict::Allow => "Runs",
        PermissionVerdict::Ask => "Asks you first",
        _ => "Refused",
    }
}

/// The same as something to choose.
pub(super) fn choice(verdict: PermissionVerdict) -> &'static str {
    match verdict {
        PermissionVerdict::Allow => "Run it",
        PermissionVerdict::Ask => "Ask me first",
        _ => "Refuse it",
    }
}

/// The mode's name, what it does, and more about it.
pub(super) fn mode(mode: PermissionMode) -> (&'static str, &'static str, &'static str) {
    match mode {
        PermissionMode::All => (
            "All",
            "Everything runs, except what a rule stops.",
            "A command no rule names runs without a question.",
        ),
        PermissionMode::Auto => (
            "Auto",
            "A model reviews what no rule decides.",
            "Commands that only read run at once. For anything else, a model decides whether it \
             fits what you asked for. One it flags is held back, and you are asked if the agent \
             tries again.",
        ),
        _ => (
            "Manual",
            "You are asked about what no rule allows.",
            "Commands that only read run at once. Servo asks you about anything else.",
        ),
    }
}

/// What a rule names, as its row says it.
pub(super) fn named(pattern: &PermissionPattern) -> String {
    let glob = plain(&pattern.pattern);
    // A name that holds in every folder is how one is typed.
    let short = glob
        .strip_prefix("**/")
        .filter(|name| !name.contains('/'))
        .unwrap_or(&glob);
    match pattern.access {
        None => glob,
        Some(PermissionAccess::Read) => format!("Reading {short}"),
        Some(_) => format!("Changing {short}"),
    }
}

/// How long ago `at` was, in milliseconds since 1970.
pub(super) fn ago(at: Option<u64>) -> String {
    let Some(at) = at else {
        return String::new();
    };
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_or(0, |now| now.as_millis());
    let minutes = now.saturating_sub(u128::from(at)) / 60_000;
    match minutes {
        0 => "just now".to_owned(),
        1..60 => format!("{minutes}m ago"),
        60..1440 => format!("{}h ago", minutes / 60),
        _ => format!("{}d ago", minutes / 1440),
    }
}

/// A path on one line.
pub(super) fn path(path: &Path) -> String {
    plain(&path.display().to_string())
}

/// A file that Servo reads or writes, as a person writes its path.
pub(super) fn file(path: &str) -> String {
    let home = std::env::home_dir().map(|home| home.display().to_string());
    let within = home.filter(|home| !home.is_empty() && home != "/");
    let within = within.and_then(|home| path.strip_prefix(&home));
    match within.filter(|rest| rest.starts_with('/')) {
        Some(rest) => plain(&format!("~{rest}")),
        None => plain(path),
    }
}

/// `count` of something that is `one` alone and `more` together.
pub(super) fn counted(count: usize, one: &str, more: &str) -> String {
    match count {
        1 => format!("1 {one}"),
        _ => format!("{count} {more}"),
    }
}

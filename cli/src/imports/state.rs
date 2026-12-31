//! What earlier imports brought, and the copied instructions in the person's `AGENTS.md`.
//!
//! Nothing in that file marks a copy: the model reads it, and it is the person's own text. A
//! copy is found again by what it says.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::ops::Range;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Tool;

/// The file of [`State`], in the servo home.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct State {
    /// The day of the last import, as `2026-12-30`. Empty when there was none.
    pub(super) day: String,
    /// The instructions that were copied from each tool, by its word.
    pub(super) texts: BTreeMap<String, String>,
    /// The entries of the servers that were copied, by tool and name, with no key in them.
    pub(super) servers: BTreeMap<String, Value>,
    /// What was on the list and could be chosen, whether or not it was.
    pub(super) seen: BTreeSet<String>,
}

impl State {
    /// What `file` says. One that cannot be read is as good as none: everything is new then.
    pub(super) fn read(file: &Path) -> Self {
        let text = fs::read_to_string(file).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or_default()
    }

    /// What a server of `tool` is kept under.
    pub(super) fn server_word(tool: Tool, name: &str) -> String {
        format!("{} {name}", tool.word())
    }

    /// The server `name` as it was copied from `tool`.
    pub(super) fn server(&self, tool: Tool, name: &str) -> Option<&Value> {
        self.servers.get(&Self::server_word(tool, name))
    }

    pub(super) fn text(&self) -> String {
        let text = serde_json::to_string_pretty(self).expect("texts and names serialize");
        format!("{text}\n")
    }
}

/// Where `text` stands in `file` as whole lines. It is the last such place, because a copy is
/// added at the end.
fn find(file: &str, text: &str) -> Option<Range<usize>> {
    if text.is_empty() {
        return None;
    }
    let places = file.rmatch_indices(text).map(|(at, _)| at..at + text.len());
    let mut whole = places.filter(|place| {
        let (before, after) = (&file[..place.start], &file[place.end..]);
        (before.is_empty() || before.ends_with('\n'))
            && (after.is_empty() || after.starts_with(['\n', '\r']))
    });
    whole.next()
}

/// Whether `file` has all of `text` as it is.
pub(super) fn has(file: &str, text: &str) -> bool {
    find(file, text).is_some()
}

/// `file` with `text` as it is, in the place of `before` when that still stands there, or
/// else at the end.
pub(super) fn with_copied(file: &str, before: Option<&str>, text: &str) -> String {
    if let Some(place) = before.and_then(|before| find(file, before)) {
        return format!("{}{text}{}", &file[..place.start], &file[place.end..]);
    }
    let file = file.trim_end();
    match file.is_empty() {
        true => format!("{text}\n"),
        false => format!("{file}\n\n{text}\n"),
    }
}

/// The lines of `before` and `after` as a diff, and how many are different.
pub(super) fn diff(before: &str, after: &str) -> (String, usize) {
    /// Beyond this, comparing every line with every other takes too long to be worth it.
    const MOST: usize = 4_000_000;
    let old: Vec<&str> = before.lines().collect();
    let new: Vec<&str> = after.lines().collect();
    // How many lines are the same from each pair on.
    let width = new.len() + 1;
    let compares = old.len().saturating_mul(new.len()) <= MOST;
    let mut same = vec![0u32; if compares { (old.len() + 1) * width } else { 0 }];
    if compares {
        for i in (0..old.len()).rev() {
            for j in (0..new.len()).rev() {
                same[i * width + j] = match old[i] == new[j] {
                    true => same[(i + 1) * width + j + 1] + 1,
                    false => same[(i + 1) * width + j].max(same[i * width + j + 1]),
                };
            }
        }
    }
    let (mut i, mut j, mut gone, mut came) = (0, 0, 0, 0);
    let mut text = String::new();
    while i < old.len() || j < new.len() {
        let both = i < old.len() && j < new.len();
        let (mark, line) = if both && compares && old[i] == new[j] {
            i += 1;
            j += 1;
            (' ', old[i - 1])
        } else if i < old.len()
            && (j == new.len() || !compares || same[(i + 1) * width + j] >= same[i * width + j + 1])
        {
            i += 1;
            gone += 1;
            ('-', old[i - 1])
        } else {
            j += 1;
            came += 1;
            ('+', new[j - 1])
        };
        text.push(mark);
        text.push_str(line);
        text.push('\n');
    }
    (text, gone.max(came))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_goes_to_the_end_and_a_second_one_in_its_place() {
        let once = with_copied("Mine.\n\n", None, "Use tabs.");
        assert_eq!(once, "Mine.\n\nUse tabs.\n");
        assert_eq!(with_copied("", None, "Use tabs."), "Use tabs.\n");
        let more = format!("{once}\nMore.\n");
        let twice = with_copied(&more, Some("Use tabs."), "Use spaces.");
        assert_eq!(twice, "Mine.\n\nUse spaces.\n\nMore.\n");
        // One that no longer stands there leaves everything as it is.
        let beside = with_copied(&twice, Some("Use tabs."), "Use both.");
        assert_eq!(beside, format!("{twice}\nUse both.\n"));
    }

    #[test]
    fn only_whole_lines_are_a_copy_and_the_last_ones_are_replaced() {
        assert!(has("a\nUse tabs.\r\nb", "Use tabs."));
        assert!(!has("Do not Use tabs.\n", "Use tabs."));
        assert!(!has("Use tabs. Always.\n", "Use tabs."));
        assert!(!has("a\n\nb", ""));
        assert_eq!(with_copied("x\ny\nx\n", Some("x"), "z"), "x\ny\nz\n");
    }

    #[test]
    fn a_diff_has_the_lines_that_came_and_went() {
        let (text, lines) = diff("a\nb\nc", "a\nx\nc\nd");
        assert_eq!((text.as_str(), lines), (" a\n-b\n+x\n c\n+d\n", 2));
        assert_eq!(diff("a", "a"), (" a\n".to_owned(), 0));
    }

    #[test]
    fn a_broken_file_is_as_good_as_none() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("imports.json");
        assert_eq!(State::read(&file), State::default());
        std::fs::write(&file, "{").unwrap();
        assert_eq!(State::read(&file), State::default());
        let state = State {
            day: "2026-12-30".to_owned(),
            ..State::default()
        };
        std::fs::write(&file, state.text()).unwrap();
        assert_eq!(State::read(&file), state);
    }
}

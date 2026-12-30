//! What earlier imports brought, and the copied instructions in the person's `AGENTS.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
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

/// The copied instructions of a tool: where they stand in a file, and what they say.
struct Block<'a> {
    from: usize,
    to: usize,
    text: &'a str,
}

fn start(tool: Tool) -> String {
    format!("<!-- From {} (", tool.name())
}

fn end(tool: Tool) -> String {
    format!("<!-- End of what came from {} -->", tool.name())
}

fn find(file: &str, tool: Tool) -> Option<Block<'_>> {
    let (start, end) = (start(tool), end(tool));
    let mut at = 0;
    let mut begun = None;
    for line in file.split_inclusive('\n') {
        let after = at + line.len();
        match begun {
            None if line.starts_with(&start) => begun = Some((at, after)),
            Some((from, inside)) if line.trim_end() == end => {
                return Some(Block {
                    from,
                    to: after,
                    text: file[inside..at].trim(),
                });
            }
            _ => {}
        }
        at = after;
    }
    None
}

/// The instructions of `tool` that `file` has between the two comments.
pub(super) fn copied(file: &str, tool: Tool) -> Option<&str> {
    find(file, tool).map(|block| block.text)
}

/// `file` with `text` as what came from `tool`: in the place of what did before, or at the
/// end.
pub(super) fn with_copied(
    file: &str,
    tool: Tool,
    from: &[String],
    day: &str,
    text: &str,
) -> String {
    let block = format!(
        "{}{}), imported on {day} -->\n\n{text}\n\n{}\n",
        start(tool),
        from.join(", "),
        end(tool)
    );
    if let Some(before) = find(file, tool) {
        return format!("{}{block}{}", &file[..before.from], &file[before.to..]);
    }
    let file = file.trim_end();
    match file.is_empty() {
        true => block,
        false => format!("{file}\n\n{block}"),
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
        let from = ["~/.codex/AGENTS.md".to_owned()];
        let write =
            |file: &str, text: &str| with_copied(file, Tool::Codex, &from, "2026-12-30", text);
        let once = write("Mine.\n\n", "Use tabs.");
        assert_eq!(
            once,
            "Mine.\n\n<!-- From Codex (~/.codex/AGENTS.md), imported on 2026-12-30 -->\n\n\
             Use tabs.\n\n<!-- End of what came from Codex -->\n"
        );
        assert_eq!(copied(&once, Tool::Codex), Some("Use tabs."));
        assert_eq!(copied(&once, Tool::Pi), None);
        let twice = write(&format!("{once}\nMore.\n"), "Use spaces.");
        assert!(twice.starts_with("Mine.\n\n<!-- From Codex"), "{twice}");
        assert!(twice.ends_with("from Codex -->\n\nMore.\n"), "{twice}");
        assert!(!twice.contains("tabs"), "{twice}");
        assert!(write("", "x").starts_with("<!-- From Codex"));
        // Without its end nobody knows how far it goes, so nothing is replaced.
        assert_eq!(copied("<!-- From Codex (x) -->\ntext\n", Tool::Codex), None);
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

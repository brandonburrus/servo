//! What a call would change, for the owner to read before it is sent.
//!
//! The arguments are shown in full. How they differ from the item is only known when the session
//! read that item before, and the server gave it as JSON with a field of the same name.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use serde_json::{Map, Value};

use crate::escape::escape_line;

/// The most answers that are kept.
const KEPT: usize = 20;
/// The largest answer that is kept, in bytes.
const LARGEST: usize = 1024 * 1024;
/// The most pairs of lines that are compared one by one.
const PAIRS: usize = 4_000_000;
/// The longest argument that can name an item, in bytes.
const NAME: usize = 200;

const UNKNOWN: &str = "Servo cannot tell how this differs from what is there now.";

/// One call that returned something.
#[derive(Debug)]
struct Read {
    argv: Vec<String>,
    answer: Value,
}

/// What calls returned, the latest last.
#[derive(Debug, Default)]
pub(crate) struct Reads(Mutex<VecDeque<Read>>);

impl Reads {
    /// Keep what the call `argv` printed, when it can be compared with.
    pub(crate) fn note(&self, argv: &[String], printed: &str) {
        if printed.len() > LARGEST {
            return;
        }
        let Ok(answer) = serde_json::from_str(printed) else {
            return;
        };
        let mut reads = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if reads.len() == KEPT {
            reads.pop_front();
        }
        reads.push_back(Read {
            argv: argv.to_vec(),
            answer,
        });
    }

    /// A call of `tool` with `arguments`, a line each.
    pub(crate) fn about(&self, tool: &str, arguments: &Map<String, Value>) -> Vec<String> {
        let mut fields = Vec::new();
        flatten("", arguments, &mut fields);
        let reads = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let names_it = |read: &&Read| {
            fields.iter().any(|(_, value)| {
                let value = written(value);
                (1..=NAME).contains(&value.len())
                    && read.argv[1..].iter().any(|arg| names(arg, &value))
            })
        };
        let read = reads
            .iter()
            .rev()
            .filter(|read| !read.argv.is_empty())
            .find(names_it);
        let mut about = vec![format!("Tool: {}", escape_line(tool))];
        let mut compared = false;
        for (path, value) in &fields {
            let new = written(value);
            let path = escape_line(path);
            let name = path.rsplit('.').next().unwrap_or(&path);
            let old = read.and_then(|read| field(&read.answer, name)).map(written);
            match old {
                Some(old) if old != new => {
                    compared = true;
                    about.push(format!("{path}:"));
                    let lines = differences(&old, &new).into_iter();
                    about.extend(lines.map(|(mark, line)| format!("{mark} {}", escape_line(line))));
                }
                _ if new.contains('\n') => {
                    about.push(format!("{path}:"));
                    about.extend(new.lines().map(|line| format!("  {}", escape_line(line))));
                }
                _ => about.push(format!("{path}: {}", escape_line(&new))),
            }
        }
        if !compared {
            about.push(UNKNOWN.to_owned());
        }
        about
    }
}

/// Whether the argument `arg` of a call gives `value`, as `API-42`, `--key=API-42`, or in JSON.
fn names(arg: &str, value: &str) -> bool {
    if arg == value || arg.split_once('=').is_some_and(|(_, given)| given == value) {
        return true;
    }
    let Ok(Value::Object(given)) = serde_json::from_str(arg) else {
        return false;
    };
    let mut fields = Vec::new();
    flatten("", &given, &mut fields);
    fields.iter().any(|(_, given)| written(given) == value)
}

/// The fields of `object` and of the objects in it, with where they stand.
fn flatten<'a>(
    within: &str,
    object: &'a Map<String, Value>,
    fields: &mut Vec<(String, &'a Value)>,
) {
    for (name, value) in object {
        let path = match within {
            "" => name.clone(),
            _ => format!("{within}.{name}"),
        };
        match value {
            Value::Object(inner) if !inner.is_empty() => flatten(&path, inner, fields),
            _ => fields.push((path, value)),
        }
    }
}

fn written(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        _ => value.to_string(),
    }
}

/// The one field `name` of `answer` that is nearest to its top. `None` when there is none, or
/// more than one that differ.
fn field<'a>(answer: &'a Value, name: &str) -> Option<&'a Value> {
    let mut level = vec![answer];
    while !level.is_empty() {
        let mut found = level.iter().filter_map(|value| value.get(name));
        if let Some(first) = found.next() {
            return found.all(|other| other == first).then_some(first);
        }
        level = level
            .into_iter()
            .flat_map(|value| match value {
                Value::Object(object) => object.values().collect::<Vec<_>>(),
                Value::Array(items) => items.iter().collect(),
                _ => Vec::new(),
            })
            .collect();
    }
    None
}

/// Every line of `old` and `new`: `-` one that goes, `+` one that comes, and a space for one
/// that stays.
fn differences<'a>(old: &'a str, new: &'a str) -> Vec<(char, &'a str)> {
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let (rest_old, rest_new) = (&old[start..], &new[start..]);
    let ends = rest_old.iter().rev().zip(rest_new.iter().rev());
    let end = ends.take_while(|(a, b)| a == b).count();
    let gone = &rest_old[..rest_old.len() - end];
    let come = &rest_new[..rest_new.len() - end];

    let mut lines: Vec<(char, &str)> = old[..start].iter().map(|line| (' ', *line)).collect();
    if gone.len().saturating_mul(come.len()) > PAIRS {
        lines.extend(gone.iter().map(|line| ('-', *line)));
        lines.extend(come.iter().map(|line| ('+', *line)));
    } else {
        // How many lines are the same from each pair on.
        let wide = come.len() + 1;
        let mut same = vec![0u32; (gone.len() + 1) * wide];
        for (i, a) in gone.iter().enumerate().rev() {
            for (j, b) in come.iter().enumerate().rev() {
                same[i * wide + j] = match a == b {
                    true => same[(i + 1) * wide + j + 1] + 1,
                    false => same[(i + 1) * wide + j].max(same[i * wide + j + 1]),
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < gone.len() || j < come.len() {
            if i < gone.len() && j < come.len() && gone[i] == come[j] {
                lines.push((' ', gone[i]));
                (i, j) = (i + 1, j + 1);
            } else if j == come.len()
                || (i < gone.len() && same[(i + 1) * wide + j] >= same[i * wide + j + 1])
            {
                lines.push(('-', gone[i]));
                i += 1;
            } else {
                lines.push(('+', come[j]));
                j += 1;
            }
        }
    }
    lines.extend(rest_old[gone.len()..].iter().map(|line| (' ', *line)));
    lines
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn about(reads: &Reads, arguments: Value) -> Vec<String> {
        let Value::Object(arguments) = arguments else {
            panic!("the arguments are an object");
        };
        reads.about("edit_issue", &arguments)
    }

    fn read(reads: &Reads, words: &[&str], answer: &Value) {
        let words: Vec<String> = words.iter().map(|&word| word.to_owned()).collect();
        reads.note(&words, &answer.to_string());
    }

    #[test]
    fn the_difference_is_from_the_same_item_as_it_was_read() {
        let reads = Reads::default();
        let ticket = json!({ "key": "API-42", "fields": {
            "description": "Limits\nThe limit is 100.\nEnd", "points": 3,
        } });
        read(&reads, &["get_issue", "--key", "API-42"], &ticket);
        let other = json!({ "fields": { "description": "Something else" } });
        read(&reads, &["get_issue", "--key", "API-43"], &other);

        let change = json!({ "issue": "API-42", "fields": {
            "description": "Limits\nThe limit is 500.\nEnd", "points": 3,
        } });
        assert_eq!(
            about(&reads, change),
            [
                "Tool: edit_issue",
                "issue: API-42",
                "fields.description:",
                "  Limits",
                "- The limit is 100.",
                "+ The limit is 500.",
                "  End",
                "fields.points: 3",
            ]
        );
    }

    #[test]
    fn it_says_when_it_cannot_tell() {
        let reads = Reads::default();
        reads.note(
            &["get_issue".to_owned(), "API-42".to_owned()],
            "The limit is 100.",
        );
        let change = json!({ "issue": "API-42", "text": "one\ntwo\u{1b}[2J" });
        let said = about(&reads, change);
        assert_eq!(
            said[..4],
            ["Tool: edit_issue", "issue: API-42", "text:", "  one"]
        );
        assert!(!said[4].contains('\u{1b}'), "{said:?}");
        assert_eq!(said[5], UNKNOWN);

        // Two that differ are as good as none.
        let two = json!([{ "text": "a" }, { "text": "b" }]);
        read(&reads, &["search", "{\"issue\":\"API-42\"}"], &two);
        let said = about(&reads, json!({ "issue": "API-42", "text": "c" }));
        assert_eq!(said.last().map(String::as_str), Some(UNKNOWN));
    }

    #[test]
    fn lines_that_stay_are_told_from_those_that_change() {
        let marks = |old, new| -> String {
            let lines = differences(old, new).into_iter();
            lines.map(|(mark, line)| format!("{mark}{line}")).collect()
        };
        assert_eq!(marks("a\nb\nc\nd", "a\nc\nx\nd"), " a-b c+x d");
        assert_eq!(marks("", "a"), "+a");
        assert_eq!(marks("a\na", "a"), " a-a");
        let many = |mark: &str| {
            (0..3000)
                .map(|n| format!("{mark}{n}\n"))
                .collect::<String>()
        };
        let (old, new) = (many("a"), many("b"));
        assert_eq!(differences(&old, &new).len(), 6000);
    }
}

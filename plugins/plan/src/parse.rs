//! Reads `plan.md`: its title and its tasks from the front matter, and the text below it.
//!
//! The front matter looks like YAML and is read line by line, because YAML refuses a task that
//! begins with a backtick and cuts one at ` #`. What the owner approves has to be what the model
//! wrote.

/// The longest a title or a task is, in characters.
pub(crate) const LONGEST: usize = 200;
/// How many levels of tasks there are.
pub(crate) const LEVELS: usize = 3;
/// How many tasks a plan has.
pub(crate) const MOST: usize = 100;

const ANY_ORDER: &str = "any order";

/// What a `plan.md` says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Draft {
    pub(crate) title: String,
    pub(crate) items: Vec<Listed>,
    /// The text below the front matter.
    pub(crate) text: String,
}

/// One entry of its list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Listed {
    Task {
        words: String,
        below: Vec<Listed>,
    },
    /// Tasks that don't need each other. No other group is directly in it.
    AnyOrder(Vec<Listed>),
}

/// A line of the list, with what is indented below it.
struct Entry {
    line: usize,
    indent: usize,
    words: String,
    below: Vec<Entry>,
}

/// # Errors
///
/// What the model has to change, naming the line.
pub(crate) fn read(file: &str) -> Result<Draft, String> {
    let file = file.strip_prefix('\u{feff}').unwrap_or(file);
    let mut lines = file.lines().enumerate().map(|(at, line)| (at + 1, line));
    if lines
        .next()
        .is_none_or(|(_, line)| line.trim_end() != "---")
    {
        return Err(
            "plan.md has no front matter. It begins with a line `---`, then `title:` and \
                    `tasks:`, and another `---`"
                .to_owned(),
        );
    }
    let mut title = None;
    let mut entries: Option<Vec<Entry>> = None;
    let mut in_tasks = false;
    let mut closed = false;
    for (at, line) in lines.by_ref() {
        let line = line.trim_end();
        if line == "---" {
            closed = true;
            break;
        }
        if line.is_empty() {
            continue;
        }
        let words = line.trim_start();
        let indent = line.len() - words.len();
        if line[..indent].contains(|space| space != ' ') {
            return Err(format!("line {at} is indented with a tab. Use spaces"));
        }
        if let Some(words) = words.strip_prefix("- ").filter(|_| in_tasks) {
            let entry = Entry {
                line: at,
                indent,
                words: words.trim().to_owned(),
                below: Vec::new(),
            };
            place(entries.get_or_insert_default(), entry)?;
        } else if let Some(value) = words.strip_prefix("title:").filter(|_| indent == 0) {
            in_tasks = false;
            if title.replace(value.trim().to_owned()).is_some() {
                return Err(format!("line {at} is a second title"));
            }
        } else if words == "tasks:" && indent == 0 {
            if entries.is_some() {
                return Err(format!("line {at} is a second list of tasks"));
            }
            entries = Some(Vec::new());
            in_tasks = true;
        } else if in_tasks {
            return Err(format!(
                "line {at} is no task. Each task is one line that begins with `- `"
            ));
        } else {
            return Err(format!(
                "line {at} is neither `title:` nor `tasks:`, and the front matter has only those"
            ));
        }
    }
    if !closed {
        return Err("the front matter has no end. Close it with a line `---`".to_owned());
    }
    let title = title
        .filter(|title| !title.is_empty())
        .ok_or("the front matter has no `title:`")?;
    if title.chars().count() > LONGEST {
        return Err(format!("the title is longer than {LONGEST} characters"));
    }
    let mut count = 0;
    let items = listed(entries.unwrap_or_default(), 1, &mut count)?;
    if count == 0 {
        return Err("the front matter has no tasks. List them below `tasks:`".to_owned());
    }
    if count > MOST {
        return Err(format!(
            "the plan has {count} tasks, and at most {MOST} are kept"
        ));
    }
    let text: Vec<&str> = lines.map(|(_, line)| line).collect();
    Ok(Draft {
        title,
        items,
        text: text.join("\n").trim().to_owned(),
    })
}

/// Put `entry` where its indent says.
fn place(entries: &mut Vec<Entry>, entry: Entry) -> Result<(), String> {
    match entries.last_mut() {
        Some(last) if entry.indent > last.indent => place(&mut last.below, entry),
        Some(last) if entry.indent < last.indent => Err(format!(
            "line {} is indented as no task above it is",
            entry.line
        )),
        _ => {
            entries.push(entry);
            Ok(())
        }
    }
}

fn listed(entries: Vec<Entry>, level: usize, count: &mut usize) -> Result<Vec<Listed>, String> {
    let mut items = Vec::with_capacity(entries.len());
    for entry in entries {
        let Entry {
            line, words, below, ..
        } = entry;
        if words.trim_end_matches(':').trim_end() == ANY_ORDER {
            if below.is_empty() {
                return Err(format!("line {line}: `{ANY_ORDER}:` has no tasks below it"));
            }
            let mut group = Vec::new();
            for item in listed(below, level, count)? {
                match item {
                    Listed::AnyOrder(tasks) => group.extend(tasks),
                    task => group.push(task),
                }
            }
            match group.len() {
                1 => items.append(&mut group),
                _ => items.push(Listed::AnyOrder(group)),
            }
            continue;
        }
        if level > LEVELS {
            return Err(format!(
                "line {line} is below {LEVELS} levels of tasks, and there are no more"
            ));
        }
        let words = match below.is_empty() {
            true => words.as_str(),
            // It says that something follows.
            false => words.strip_suffix(':').unwrap_or(&words).trim_end(),
        };
        let words = check(words).map_err(|problem| format!("line {line}: {problem}"))?;
        *count += 1;
        items.push(Listed::Task {
            words,
            below: listed(below, level + 1, count)?,
        });
    }
    Ok(items)
}

/// Whether `words` can be a task.
pub(crate) fn check(words: &str) -> Result<String, String> {
    let words = words.trim();
    if words.is_empty() {
        return Err("a task has no words".to_owned());
    }
    if words.contains(['\n', '\r']) {
        return Err("a task is one line".to_owned());
    }
    if words.chars().count() > LONGEST {
        return Err(format!(
            "a task is longer than {LONGEST} characters. Put the details in the text of the plan"
        ));
    }
    Ok(words.to_owned())
}

#[cfg(test)]
mod tests;

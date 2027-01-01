//! The colour of a help page. A page is written plain, in one layout, and that layout says
//! what each part is: a heading at the margin, and rows of a name beside what it does.

use servo_agent_plugin_sdk::palette::Role;

use super::{Ink, RESET};
use crate::completions::is_usage;

const BOLD: &str = "\x1b[1m";
/// The deepest that a row begins. A line further in goes on with the row above it.
const ROW_INDENT: usize = 6;

/// The part of a page that a line stands in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Usage,
    /// Under a heading, where each line is a row or goes on with one.
    Rows,
    Prose,
}

impl Ink {
    /// A help page: headings are bold, commands and flags are accented, and what stands for
    /// a value steps back. Without colour it is the page as it was written, less its
    /// backticks.
    pub(crate) fn page(&self, page: &str) -> String {
        if self.palette.plain() {
            return self.values(page);
        }
        let mut part = Part::Prose;
        page.split_inclusive('\n')
            .map(|whole| {
                let line = whole.trim_end_matches('\n');
                let end = &whole[line.len()..];
                format!("{}{end}", self.page_line(line, &mut part))
            })
            .collect()
    }

    fn page_line(&self, line: &str, part: &mut Part) -> String {
        if let Some(usage) = line.strip_prefix("Usage:") {
            *part = Part::Usage;
            return format!("{}{}", self.heading("Usage:"), self.usage(usage));
        }
        if is_heading(line) {
            *part = Part::Rows;
            return self.heading(line);
        }
        if line.is_empty() {
            // Rows can stand in groups, and the line after them says whether they go on.
            if *part == Part::Usage {
                *part = Part::Prose;
            }
            return String::new();
        }
        let indent = line.len() - line.trim_start().len();
        if indent == 0 {
            *part = Part::Prose;
        }
        match part {
            Part::Usage => self.usage(line),
            Part::Rows if indent <= ROW_INDENT => {
                let (name, about) = line.split_at(indent + name_length(&line[indent..]));
                format!("{}{}", self.usage(name), self.values(about))
            }
            Part::Rows | Part::Prose => self.values(line),
        }
    }

    fn heading(&self, text: &str) -> String {
        format!("{BOLD}{text}{RESET}")
    }

    /// How a command is written, with what is typed as it stands told from what is filled in.
    fn usage(&self, text: &str) -> String {
        text.split_inclusive(' ')
            .map(|whole| {
                let word = whole.trim_end_matches(' ');
                if word.is_empty() {
                    return whole.to_owned();
                }
                // The brackets and commas around a flag are no part of it.
                let flag = word.trim_start_matches('[');
                let open = if flag.starts_with('-') {
                    word.len() - flag.len()
                } else {
                    0
                };
                let (open, rest) = word.split_at(open);
                let typed = if rest.starts_with('-') {
                    rest.find(['[', ']', ',', '=', '|']).unwrap_or(rest.len())
                } else if is_usage(rest) || rest.contains(['|', '<', ']']) {
                    0
                } else {
                    rest.len()
                };
                let (typed, filled) = rest.split_at(typed);
                let painted = [
                    (Role::Dim, open),
                    (Role::Accent, typed),
                    (Role::Dim, filled),
                ]
                .into_iter()
                .filter(|(_, text)| !text.is_empty())
                .map(|(role, text)| self.paint(role, text))
                .collect::<String>();
                format!("{painted}{}", &whole[word.len()..])
            })
            .collect()
    }
}

/// Whether `line` names the list below it, such as `Options:`, and is no sentence.
fn is_heading(line: &str) -> bool {
    line.strip_suffix(':').is_some_and(|name| {
        name.starts_with(|first: char| first.is_ascii_uppercase())
            && name
                .chars()
                .all(|letter| letter.is_ascii_alphabetic() || letter == '-')
    })
}

/// How much of a row is the name and what it takes. Two spaces set the description apart,
/// or one after a name that is as wide as its column.
fn name_length(row: &str) -> usize {
    if let Some(gap) = row.find("  ") {
        return gap;
    }
    let mut length = 0;
    for (at, whole) in row.split_inclusive(' ').enumerate() {
        let word = whole.trim_end();
        if at > 0 && !is_usage(word) && !word.contains('|') {
            break;
        }
        length += whole.len();
    }
    length
}

#[cfg(test)]
mod tests;

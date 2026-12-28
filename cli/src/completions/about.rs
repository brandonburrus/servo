//! What a command or a flag does, in a few words, taken from its help page: the page
//! is where that text is written and reviewed.

use crate::takes::Flag;

/// The deepest a help page indents the start of a row. A line further in goes on with
/// the description of the row above it.
const ROW_INDENT: usize = 6;

/// The most characters of a description that are worth a column.
const WIDTH: usize = 80;

/// What `flag` does, as `page` says it.
pub(super) fn flag(page: &str, flag: &Flag) -> String {
    let named = |word: &str| {
        let name = word.trim_matches(['[', ']', ',']);
        let name = name.split(['=', '[']).next().unwrap_or(name);
        flag.names.contains(&name)
    };
    rows(page)
        .find(|row| row.usage.iter().any(|word| named(word)) && !row.text.is_empty())
        .map(|row| brief(&row.text))
        .unwrap_or_default()
}

/// What the sub-command `name` does, as its parent's `page` lists it.
pub(super) fn command(page: &str, name: &str) -> String {
    rows(page)
        .find(|row| row.usage.first() == Some(&name))
        .map(|row| brief(&row.text))
        .unwrap_or_default()
}

struct Row<'p> {
    /// The name and what it takes: `-m,`, `--model`, `<model>`.
    usage: Vec<&'p str>,
    /// The description, on one line.
    text: String,
}

/// The rows of a help page's lists.
fn rows(page: &str) -> impl Iterator<Item = Row<'_>> {
    let mut lines = page.lines().peekable();
    std::iter::from_fn(move || {
        loop {
            let line = lines.next()?;
            if !(1..=ROW_INDENT).contains(&indent(line)) {
                continue;
            }
            let mut words = line.split_whitespace().peekable();
            let mut usage: Vec<&str> = words.next().into_iter().collect();
            while let Some(word) = words.next_if(|word| is_usage(word)) {
                usage.push(word);
            }
            let mut text: Vec<&str> = words.collect();
            while let Some(more) = lines.next_if(|line| indent(line) > ROW_INDENT) {
                text.extend(more.split_whitespace());
            }
            return Some(Row {
                usage,
                text: text.join(" "),
            });
        }
    })
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// Whether a word after a row's name still says how it is written: another spelling,
/// `<model>`, `[options]`, or `LEVEL`.
pub(crate) fn is_usage(word: &str) -> bool {
    word.starts_with(['-', '<', '['])
        || (word.len() > 1
            && word
                .chars()
                .all(|letter| letter.is_ascii_uppercase() || matches!(letter, '=' | '_' | ',')))
}

/// The first statement of a description: a list of matches has one line for each.
fn brief(text: &str) -> String {
    let text = text.strip_prefix("With no command: ").unwrap_or(text);
    let end = [". ", "; ", ": ", " ("]
        .iter()
        .filter_map(|stop| text.find(stop))
        .min()
        .unwrap_or(text.len());
    let text = text[..end].trim_end_matches('.').replace('`', "");
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// `text` as one short line that a terminal shows as it is.
pub(super) fn one_line(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = crate::table::printable(&text);
    if text.chars().count() <= WIDTH {
        return text;
    }
    let cut: String = text.chars().take(WIDTH - 1).collect();
    format!("{}\u{2026}", cut.trim_end())
}

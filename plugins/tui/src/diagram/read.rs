//! What the readers of the kinds in [`super::kinds`] have in common.

/// The longest source that is read, which is what `vt-mermaid` takes too.
const LONGEST: usize = 64 * 1024;

/// The most entries one diagram may have, and how deep they nest. A tree is drawn by a
/// function that calls itself, so its depth is a bound on the stack.
pub(super) const MOST: usize = 300;
pub(super) const DEEPEST: usize = 24;

/// A diagram's source without its comments and settings.
pub(super) struct Source {
    /// The first word: `pie`, `mindmap`.
    pub kind: String,
    /// What follows it on its line.
    pub rest: String,
    /// The title that the front matter gives.
    pub title: Option<String>,
    /// The lines after the first, indented as they were. None is blank.
    pub lines: Vec<String>,
}

impl Source {
    pub(super) fn read(source: &str) -> Option<Self> {
        if source.len() > LONGEST {
            return None;
        }
        let mut title = None;
        let mut body = source.trim_start();
        if let Some(after) = body.strip_prefix("---") {
            let end = after.find("\n---")?;
            title = after[..end]
                .lines()
                .find_map(|line| line.strip_prefix("title:"))
                .map(text);
            body = after[end + 4..].trim_start_matches('-');
        }
        // `%%{init: …}%%` may take several lines.
        let mut plain = String::new();
        let mut left = body;
        while let Some(start) = left.find("%%{") {
            plain.push_str(&left[..start]);
            left = left[start..].split_once("}%%")?.1;
        }
        plain.push_str(left);

        let mut lines = Vec::new();
        let mut described = false;
        for line in plain.lines() {
            let trimmed = line.trim();
            let describes = trimmed.starts_with("accDescr") && trimmed.contains('{');
            if described || describes {
                described = !trimmed.ends_with('}');
            } else if !(trimmed.is_empty()
                || trimmed.starts_with("%%")
                || trimmed.starts_with("accTitle")
                || trimmed.starts_with("accDescr"))
            {
                lines.push(line.trim_end().replace('\t', crate::cells::TAB));
            }
        }
        if lines.is_empty() {
            return None;
        }
        let first = lines.remove(0);
        let (kind, rest) = word(&first);
        Some(Self {
            kind: kind.trim_end_matches(':').to_owned(),
            rest: rest.to_owned(),
            title,
            lines,
        })
    }

    /// Take the title out of the line that gives it, which wins over the front matter's.
    pub(super) fn take_title(&mut self) {
        self.lines.retain(|line| match word(line) {
            ("title", rest) => {
                self.title = Some(text(rest));
                false
            }
            _ => true,
        });
    }
}

/// The first word of a line, and what follows it.
pub(super) fn word(line: &str) -> (&str, &str) {
    let line = line.trim();
    line.split_once(char::is_whitespace)
        .map_or((line, ""), |(first, rest)| (first, rest.trim()))
}

/// A text as it reads: without its quotes, with a line break where it has `<br>`.
pub(super) fn text(raw: &str) -> String {
    let mut inner = raw.trim();
    for quote in ['"', '\'', '`'] {
        if let Some(unquoted) = inner
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            inner = unquoted.trim();
        }
    }
    let mut out = inner.to_owned();
    for (written, read) in [
        ("<br>", "\n"),
        ("<br/>", "\n"),
        ("<br />", "\n"),
        ("\\n", "\n"),
        ("#quot;", "\""),
        ("#35;", "#"),
        ("#lt;", "<"),
        ("#gt;", ">"),
        ("#amp;", "&"),
    ] {
        out = out.replace(written, read);
    }
    out
}

/// The same on one line.
pub(super) fn line(raw: &str) -> String {
    text(raw).replace('\n', " ")
}

/// How far a line is indented.
pub(super) fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The pieces of `list` between `at`, leaving alone the ones in quotes or brackets.
pub(super) fn split(list: &str, at: char) -> Vec<&str> {
    let mut pieces = Vec::new();
    let (mut start, mut depth, mut quote) = (0, 0_usize, None);
    for (index, glyph) in list.char_indices() {
        match (quote, glyph) {
            (Some(open), _) if open == glyph => quote = None,
            (Some(_), _) => {}
            (None, '"') => quote = Some(glyph),
            (None, '[' | '(' | '{') => depth += 1,
            (None, ']' | ')' | '}') => depth = depth.saturating_sub(1),
            (None, _) if glyph == at && depth == 0 => {
                pieces.push(list[start..index].trim());
                start = index + glyph.len_utf8();
            }
            _ => {}
        }
    }
    pieces.push(list[start..].trim());
    pieces
}

/// A number that can be drawn to scale.
pub(super) fn number(raw: &str) -> Option<f64> {
    let value: f64 = raw.trim().parse().ok()?;
    (value.is_finite() && value.abs() < 1e15).then_some(value)
}

/// A number as short as it can be said to two decimals.
pub(super) fn said(value: f64) -> String {
    let long = format!("{value:.2}");
    let short = long.trim_end_matches('0').trim_end_matches('.');
    if short == "-0" { "0" } else { short }.to_owned()
}

/// What stands between `open` and the last `close` of a line, and what is before it.
pub(super) fn bracketed(line: &str, open: char, close: char) -> Option<(&str, &str)> {
    let start = line.find(open)?;
    let end = line.rfind(close).filter(|end| *end > start)?;
    Some((line[..start].trim(), &line[start + open.len_utf8()..end]))
}

/// One entry of a source that nests by indentation.
pub(super) struct Entry {
    pub text: String,
    /// The place of its parent among the entries.
    pub parent: Option<usize>,
    pub children: Vec<usize>,
}

/// The entries of `lines` with their parents, or nothing when there are too many.
pub(super) fn tree<'a>(lines: impl IntoIterator<Item = &'a String>) -> Option<Vec<Entry>> {
    let mut entries: Vec<Entry> = Vec::new();
    // The entries that are open here, with their indentation.
    let mut open: Vec<(usize, usize)> = Vec::new();
    for line in lines {
        let depth = indent(line);
        while open.last().is_some_and(|(above, _)| *above >= depth) {
            open.pop();
        }
        let parent = open.last().map(|(_, entry)| *entry);
        let place = entries.len();
        if let Some(parent) = parent {
            entries[parent].children.push(place);
        }
        open.push((depth, place));
        if open.len() > DEEPEST || place >= MOST {
            return None;
        }
        entries.push(Entry {
            text: line.trim().to_owned(),
            parent,
            children: Vec::new(),
        });
    }
    Some(entries)
}

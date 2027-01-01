//! The Markdown of a message as a person writes it.
//!
//! Nothing is laid out: every character stays where it was typed, and only how it looks
//! changes. The marks stay too, in the dim role, so that the caret moves over the text one
//! character at a time. What is meant is decided by the parser that reads replies, so a mark
//! that is not closed yet is text, as it would be in a reply.

use std::ops::Range;
use std::sync::Arc;

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, LinkType, Options, Parser, Tag, TagEnd};
use ratatui::style::{Modifier, Style};
use servo_agent_plugin_sdk::palette::Code;

use crate::highlight::Highlighter;
use crate::markdown::Chrome;

/// The longest text that is read. It is read again at every key, and one that is longer was
/// not typed.
const LONGEST: usize = 64 * 1024;

/// How many lines of code in fences are read for their syntax, for the same reason.
const CODE_LINES: usize = 400;

/// What colors a character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tone {
    Dim,
    Accent,
    Steer,
    Heading,
    Code(Code),
}

/// How a character looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Look {
    tone: Option<Tone>,
    modifier: Modifier,
}

impl Look {
    /// Whether it is that of words, not of code, an address or a mark.
    pub(crate) fn is_prose(self) -> bool {
        !matches!(self.tone, Some(Tone::Dim | Tone::Accent | Tone::Code(_)))
    }

    fn style(self, chrome: &Chrome) -> Style {
        let style = match self.tone {
            Some(Tone::Dim) => chrome.dim,
            Some(Tone::Accent) => chrome.accent,
            Some(Tone::Steer) => chrome.steer,
            Some(Tone::Heading) => chrome.heading,
            // `Code::ALL` is in discriminant order, which a test in the SDK holds.
            Some(Tone::Code(group)) => chrome.code[group as usize],
            None => Style::new(),
        };
        style.add_modifier(self.modifier)
    }
}

/// Stretches of a text with how each looks, in order and apart. What is in none is plain.
pub(crate) type Looks = Arc<[(Range<usize>, Look)]>;

/// The looks of the text that is being written, which is drawn many times between two keys.
#[derive(Debug, Default)]
pub(crate) struct Written {
    text: String,
    own: Vec<Range<usize>>,
    looks: Looks,
}

impl Written {
    /// The looks of `text`, in which `own` are the stretches that are no Markdown.
    pub(crate) fn of(&mut self, text: &str, own: Vec<Range<usize>>) -> Looks {
        if self.text != text || self.own != own {
            self.looks = looks(text, &own);
            text.clone_into(&mut self.text);
            self.own = own;
        }
        Arc::clone(&self.looks)
    }
}

/// How the Markdown in `text` looks. A mark that begins in one of `own`, such as a mention or
/// a paste, is a part of that and marks nothing.
pub(crate) fn looks(text: &str, own: &[Range<usize>]) -> Looks {
    // Nearly every message, and it is read again at every key.
    let marks = |ch: char| ch.is_ascii_punctuation() || ch.is_ascii_digit();
    if text.len() > LONGEST || !text.contains(marks) {
        return Looks::default();
    }
    let mut canvas = Canvas {
        text,
        cells: vec![Look::default(); text.len()],
    };
    canvas.read(own);
    canvas.stretches()
}

/// `written` below `marks`, which color the text themselves: a mark gives the color and the
/// Markdown the weight. Where marks overlap, the first one listed wins. In order and apart.
pub(crate) fn beneath(
    marks: &[(Range<usize>, Style)],
    written: &[(Range<usize>, Look)],
    chrome: &Chrome,
) -> Vec<(Range<usize>, Style)> {
    let ranges = || {
        let written = written.iter().map(|(range, _)| range);
        marks.iter().map(|(range, _)| range).chain(written)
    };
    let mut edges: Vec<usize> = ranges()
        .flat_map(|range| [range.start, range.end])
        .collect();
    edges.sort_unstable();
    edges.dedup();
    let mut out: Vec<(Range<usize>, Style)> = Vec::new();
    // They come in order, so each is looked for from where the last was found.
    let mut below = written.iter().peekable();
    for edge in edges.windows(2) {
        let (from, to) = (edge[0], edge[1]);
        while below.next_if(|(range, _)| range.end <= from).is_some() {}
        let look = below.peek().filter(|(range, _)| range.contains(&from));
        let mark = marks.iter().find(|(range, _)| range.contains(&from));
        let style = match (mark, look) {
            (Some((_, style)), Some((_, look))) => style.add_modifier(look.modifier),
            (Some((_, style)), None) => *style,
            (None, Some((_, look))) => look.style(chrome),
            (None, None) => continue,
        };
        match out.last_mut() {
            Some((range, last)) if range.end == from && *last == style => range.end = to,
            _ => out.push((from..to, style)),
        }
    }
    out
}

/// A text with a look for each of its bytes.
struct Canvas<'a> {
    text: &'a str,
    cells: Vec<Look>,
}

impl Canvas<'_> {
    fn read(&mut self, own: &[Range<usize>]) {
        let options = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
        let events: Vec<_> = Parser::new_ext(self.text, options)
            .into_offset_iter()
            .collect();
        let is_own = |at: usize| own.iter().any(|range| range.contains(&at));
        let mut quotes = 0usize;
        let mut code_lines = CODE_LINES;
        for (index, (event, range)) in events.iter().enumerate() {
            let range = range.clone();
            if matches!(event, Event::End(TagEnd::BlockQuote(_))) {
                quotes = quotes.saturating_sub(1);
            }
            if let Event::Start(Tag::BlockQuote(_)) = event {
                quotes += 1;
            }
            if is_own(range.start) {
                continue;
            }
            match event {
                Event::Start(Tag::Heading { level, .. }) => self.heading(*level, range),
                Event::Start(Tag::BlockQuote(_)) if quotes == 1 => self.quote(range),
                Event::Start(Tag::Item) => self.item(range),
                Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) => {
                    let inside = events[index + 1..].iter();
                    let lines = inside
                        .take_while(|(event, _)| matches!(event, Event::Text(_)))
                        .map(|(_, range)| range.clone());
                    self.fence(info, range, lines, &mut code_lines);
                }
                Event::Start(Tag::Strong) => self.around(range, 2, Modifier::BOLD),
                Event::Start(Tag::Emphasis) => self.around(range, 1, Modifier::ITALIC),
                // One `~` is as likely a home folder as a mark.
                Event::Start(Tag::Strikethrough) if self.text[range.start..].starts_with("~~") => {
                    self.around(range, 2, Modifier::CROSSED_OUT);
                }
                Event::Start(Tag::Link { link_type, .. } | Tag::Image { link_type, .. }) => {
                    let inside = events[index + 1..].iter();
                    let inside = inside.take_while(|(_, inner)| inner.end < range.end);
                    let ends = inside.map(|(_, inner)| inner.end).max();
                    self.link(*link_type, range, ends);
                }
                Event::Code(_) => {
                    let marks = run_of(&self.text[range.clone()], '`');
                    self.tone(range.clone(), Tone::Accent);
                    self.dim(range.start..range.start + marks);
                    self.dim(range.end - marks..range.end);
                }
                Event::Rule => self.dim(range),
                Event::TaskListMarker(done) => match done {
                    true => self.tone(range, Tone::Accent),
                    false => self.dim(range),
                },
                _ => {}
            }
        }
    }

    fn put(&mut self, range: Range<usize>, tone: Option<Tone>, modifier: Modifier) {
        let end = range.end.min(self.cells.len());
        for cell in &mut self.cells[range.start.min(end)..end] {
            cell.tone = tone.or(cell.tone);
            cell.modifier |= modifier;
        }
    }

    fn tone(&mut self, range: Range<usize>, tone: Tone) {
        self.put(range, Some(tone), Modifier::empty());
    }

    /// The marks at `range`, which stay readable and step back.
    fn dim(&mut self, range: Range<usize>) {
        self.tone(range, Tone::Dim);
    }

    /// A stretch between two marks of `marks` characters each.
    fn around(&mut self, range: Range<usize>, marks: usize, modifier: Modifier) {
        self.put(range.clone(), None, modifier);
        self.dim(range.start..range.start + marks);
        self.dim(range.end.saturating_sub(marks)..range.end);
    }

    /// A heading that begins with `#`. A line of `-` or `=` under a text makes that a heading
    /// too, and is left alone: a list that is being begun under a text looks the same.
    fn heading(&mut self, level: HeadingLevel, range: Range<usize>) {
        let line = &self.text[range.clone()];
        let marks = run_of(line, '#');
        if marks == 0 {
            return;
        }
        let words = line[marks..].trim_start_matches([' ', '\t']);
        let from = range.end - words.len();
        let words = words.trim_end();
        if words.is_empty() {
            return;
        }
        let tone = match level {
            HeadingLevel::H1 | HeadingLevel::H3 | HeadingLevel::H5 => Tone::Steer,
            HeadingLevel::H2 | HeadingLevel::H4 | HeadingLevel::H6 => Tone::Heading,
        };
        self.dim(range.start..from);
        let under = match level {
            HeadingLevel::H1 => Modifier::UNDERLINED,
            _ => Modifier::empty(),
        };
        let words = from..from + words.len();
        self.put(words, Some(tone), Modifier::BOLD | under);
    }

    /// A quote with those in it: the `>` that each line begins with, and the words.
    fn quote(&mut self, range: Range<usize>) {
        self.put(range.clone(), None, Modifier::ITALIC);
        let text = self.text;
        let mut at = range.start;
        for line in text[range].split_inclusive('\n') {
            let words = line.trim_start_matches([' ', '>']);
            self.dim(at..at + line.len() - words.len());
            at += line.len();
        }
    }

    /// The `-` or the number that a list item begins with.
    fn item(&mut self, range: Range<usize>) {
        let item = &self.text[range.clone()];
        let marker = item.trim_start();
        let led = item.len() - marker.len();
        let number = marker.trim_start_matches(|ch: char| ch.is_ascii_digit());
        let mark = marker.len() - number.len() + 1;
        self.dim(range.start..range.start + led + mark);
    }

    /// Code between two fences, or after one that is not closed yet.
    fn fence(
        &mut self,
        info: &str,
        range: Range<usize>,
        code: impl Iterator<Item = Range<usize>>,
        lines_left: &mut usize,
    ) {
        let text = self.text;
        let block = &text[range.clone()];
        let first = block.find('\n').unwrap_or(block.len());
        self.dim(range.start..range.start + first);
        if let Some((_, last)) = block.trim_end().rsplit_once('\n') {
            let fence = last.trim_start_matches([' ', '>']);
            let mark = if block.starts_with('~') { '~' } else { '`' };
            let marks = run_of(fence, mark);
            if marks >= run_of(block, mark).max(1) && marks == fence.len() {
                let end = range.start + block.trim_end().len();
                self.dim(end - marks..end);
            }
        }
        let language = info.split([' ', ',', '{']).next().unwrap_or_default();
        let syntaxes = crate::markdown::syntaxes();
        let mut highlighter = Highlighter::new(syntaxes, language);
        for part in code {
            let mut at = part.start;
            for line in text[part].split_inclusive('\n') {
                let Some(left) = lines_left.checked_sub(1) else {
                    return;
                };
                *lines_left = left;
                let words = line.trim_end_matches(['\n', '\r']);
                let mut from = at;
                for run in highlighter.line(words, syntaxes).unwrap_or_default() {
                    let to = from + run.text.len();
                    let italic = match run.group.italic() {
                        true => Modifier::ITALIC,
                        false => Modifier::empty(),
                    };
                    self.put(from..to, Some(Tone::Code(run.group)), italic);
                    from = to;
                }
                at += line.len();
            }
        }
    }

    /// The words of a link or an image, and the address and the brackets around them.
    /// `ends` is where the words end.
    fn link(&mut self, kind: LinkType, range: Range<usize>, ends: Option<usize>) {
        let (open, close) = match kind {
            LinkType::Autolink | LinkType::Email => (1, range.end - 1),
            _ => match ends {
                Some(ends) if self.text[range.start..].starts_with('!') => (2, ends),
                Some(ends) => (1, ends),
                None => return,
            },
        };
        self.dim(range.start..range.start + open);
        let words = range.start + open..close;
        self.put(words, None, Modifier::UNDERLINED);
        self.dim(close..range.end);
    }

    fn stretches(self) -> Looks {
        let mut out: Vec<(Range<usize>, Look)> = Vec::new();
        for (at, look) in self.cells.into_iter().enumerate() {
            match out.last_mut() {
                Some((range, last)) if *last == look => range.end = at + 1,
                _ => out.push((at..at + 1, look)),
            }
        }
        out.retain(|(_, look)| *look != Look::default());
        out.into()
    }
}

/// How many of `mark` `text` begins with.
fn run_of(text: &str, mark: char) -> usize {
    text.len() - text.trim_start_matches(mark).len()
}

#[cfg(test)]
mod tests;

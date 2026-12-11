//! A reply, laid out for a terminal.
//!
//! The model writes markdown and the terminal draws cells, so something has to
//! turn one into the other. Doing it here rather than in the view keeps the layout
//! testable without a terminal: what a reply looks like is this module's output,
//! and the view only gives it a width.
//!
//! Wrapping happens after the block structure is known, because the two depend on
//! each other in one direction only: a wrapped line must keep the indent of the
//! list item or quote it came from, so the indent is a property of the logical
//! line and the wrap adds it to every continuation.

use std::sync::OnceLock;

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use syntect::easy::HighlightLines;
use syntect::highlighting::{Theme, ThemeSet};
use syntect::parsing::SyntaxSet;
use unicode_width::UnicodeWidthChar;

/// How deeply an indent nests before a line has no room left to say anything.
const MAX_INDENT: usize = 12;

/// The accent a heading and a bullet are drawn in.
const ACCENT: Color = Color::Cyan;

/// One line as the markdown said it, before the terminal's width is known.
struct Logical {
    indent: usize,
    spans: Vec<Span<'static>>,
}

/// A reply as lines that fit in `width` cells.
pub(crate) fn render(text: &str, width: usize) -> Vec<Line<'static>> {
    let width = width.max(1);
    wrap(logical(text), width)
        .into_iter()
        .map(|line| Line::from(line.spans))
        .collect()
}

/// The blocks of a reply, one logical line each.
fn logical(text: &str) -> Vec<Logical> {
    let mut out = Lines::default();
    let mut inline = Style::new();
    let mut quote = 0usize;
    let mut list: Vec<Option<u64>> = Vec::new();
    let mut code: Option<String> = None;
    let mut code_text = String::new();
    let mut heading: Option<HeadingLevel> = None;
    let mut link: Option<String> = None;
    // How many cells of the current table row have been drawn.
    let mut cells = 0usize;

    for event in Parser::new_ext(text, Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES) {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {}
                Tag::Heading { level, .. } => {
                    out.blank();
                    heading = Some(level);
                    inline = style_of(level);
                }
                Tag::BlockQuote(_) => {
                    out.blank();
                    quote += 1;
                }
                Tag::List(first) => list.push(first),
                Tag::Item => {
                    // A tight list nests without ending the item above it, so the
                    // break has to happen where the next item starts or the two
                    // markers run together on one line.
                    out.break_line();
                    let depth = list.len().saturating_sub(1);
                    let item_indent = (quote + depth) * 2;
                    let marker = match list.last_mut() {
                        Some(Some(number)) => {
                            let text = format!("{number}. ");
                            *number += 1;
                            text
                        }
                        _ => "• ".to_owned(),
                    };
                    out.start_line(item_indent);
                    out.push(&marker, Style::new().fg(ACCENT));
                }
                Tag::CodeBlock(kind) => {
                    out.blank();
                    code = Some(match kind {
                        CodeBlockKind::Fenced(language) => language.to_string(),
                        CodeBlockKind::Indented => String::new(),
                    });
                    code_text.clear();
                }
                Tag::Emphasis => inline = inline.add_modifier(Modifier::ITALIC),
                Tag::Strong => inline = inline.add_modifier(Modifier::BOLD),
                Tag::Strikethrough => inline = inline.add_modifier(Modifier::CROSSED_OUT),
                Tag::Table(_) => {
                    out.blank();
                    cells = 0;
                }
                Tag::TableHead | Tag::TableRow => cells = 0,
                Tag::TableCell => {
                    // A cell boundary is the separator a table row needs: without
                    // one the cells of a row would read as one run of text.
                    if cells > 0 {
                        out.push(" │ ", Style::new().add_modifier(Modifier::DIM));
                    }
                    cells += 1;
                }
                Tag::Link { dest_url, .. } => link = Some(dest_url.to_string()),
                Tag::Image { dest_url, .. } => {
                    out.push(
                        &format!("[image]({dest_url})"),
                        Style::new().add_modifier(Modifier::DIM),
                    );
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => {
                    out.break_line();
                    out.blank();
                }
                TagEnd::Heading(_) => {
                    heading = None;
                    inline = Style::new();
                    out.break_line();
                    out.blank();
                }
                TagEnd::BlockQuote(_) => {
                    quote = quote.saturating_sub(1);
                    out.blank();
                }
                TagEnd::List(_) => {
                    list.pop();
                    out.blank();
                }
                TagEnd::Item => {
                    out.break_line();
                }
                TagEnd::CodeBlock => {
                    let language = code.take().unwrap_or_default();
                    for line in highlight(&code_text, &language, quote) {
                        out.code_line(line);
                    }
                    out.blank();
                }
                // A row is a line, so the cells of the next one start their own.
                TagEnd::TableHead | TagEnd::TableRow => out.break_line(),
                TagEnd::Table => {
                    out.break_line();
                    out.blank();
                }
                TagEnd::Link => {
                    if let Some(url) = link.take()
                        && url != out.last_text()
                    {
                        out.push(
                            &format!(" ({url})"),
                            Style::new().add_modifier(Modifier::DIM),
                        );
                    }
                }
                TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                    inline = inline
                        .remove_modifier(Modifier::ITALIC | Modifier::BOLD | Modifier::CROSSED_OUT);
                    if let Some(level) = heading {
                        inline = style_of(level);
                    }
                }
                _ => {}
            },
            Event::Text(text) => match &mut code {
                Some(_) => code_text.push_str(&text),
                None => out.push(&text, inline),
            },
            Event::Code(code) => out.push(
                &code,
                Style::new().fg(Color::Yellow).add_modifier(Modifier::DIM),
            ),
            Event::SoftBreak => out.push(" ", Style::new()),
            Event::HardBreak => out.break_line(),
            Event::Rule => {
                out.blank();
                out.start_line(0);
                out.push(&"─".repeat(40), Style::new().add_modifier(Modifier::DIM));
                out.break_line();
                out.blank();
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                out.push(html.trim(), Style::new().add_modifier(Modifier::DIM));
            }
            Event::TaskListMarker(done) => {
                out.push(if done { "[x] " } else { "[ ] " }, Style::new());
            }
            _ => {}
        }
    }
    out.finish()
}

/// The style a heading level is drawn in.
fn style_of(level: HeadingLevel) -> Style {
    let style = Style::new().fg(ACCENT).add_modifier(Modifier::BOLD);
    match level {
        HeadingLevel::H1 => style.add_modifier(Modifier::UNDERLINED),
        _ => style,
    }
}

/// A fenced block, highlighted when its language is one the highlighter knows.
///
/// The syntax and theme sets are loaded once per process: they are a few
/// milliseconds and a few hundred kilobytes, and a session with no fenced code in
/// it should not pay for them at all.
fn highlight(code: &str, language: &str, quote: usize) -> Vec<Vec<Span<'static>>> {
    let indent = quote * 2 + 2;
    let plain = || {
        code.lines()
            .map(|line| {
                let mut spans = vec![Span::raw(" ".repeat(indent))];
                spans.push(Span::styled(line.to_owned(), Style::new()));
                spans
            })
            .collect::<Vec<_>>()
    };
    let syntaxes = syntaxes();
    let theme = theme();
    let syntax = if language.is_empty() {
        syntaxes.find_syntax_plain_text()
    } else {
        syntaxes
            .find_syntax_by_token(language)
            .unwrap_or_else(|| syntaxes.find_syntax_plain_text())
    };
    let mut highlighter = HighlightLines::new(syntax, theme);
    let mut out = Vec::new();
    for line in code.lines() {
        let ranges = match highlighter.highlight_line(line, syntaxes) {
            Ok(ranges) => ranges,
            Err(_) => return plain(),
        };
        let mut spans = vec![Span::raw(" ".repeat(indent))];
        for (style, text) in ranges {
            let color = style.foreground;
            spans.push(Span::styled(
                text.to_owned(),
                Style::new().fg(Color::Rgb(color.r, color.g, color.b)),
            ));
        }
        out.push(spans);
    }
    out
}

fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(SyntaxSet::load_defaults_newlines)
}

fn theme() -> &'static Theme {
    static THEME: OnceLock<Theme> = OnceLock::new();
    THEME.get_or_init(|| {
        let mut themes = ThemeSet::load_defaults();
        themes
            .themes
            .remove("base16-ocean.dark")
            .or_else(|| themes.themes.into_values().next())
            .unwrap_or_default()
    })
}

/// The line being built, and the lines already finished.
#[derive(Default)]
struct Lines {
    out: Vec<Logical>,
    spans: Vec<Span<'static>>,
    indent: usize,
    open: bool,
    last_blank: bool,
}

impl Lines {
    fn start_line(&mut self, indent: usize) {
        if !self.open {
            self.indent = indent;
            self.open = true;
        }
    }

    fn push(&mut self, text: &str, style: Style) {
        let text = text.replace(['\r', '\n'], " ");
        if text.is_empty() {
            return;
        }
        if !self.open {
            self.indent = 0;
            self.open = true;
        }
        self.spans.push(Span::styled(text, style));
        self.last_blank = false;
    }

    /// A line of highlighted code, kept even when it is blank.
    ///
    /// A blank line inside Markdown is spacing; a blank line inside code is one of
    /// its lines, and dropping it changes what the code says.
    fn code_line(&mut self, spans: Vec<Span<'static>>) {
        if !self.open {
            self.indent = 0;
            self.open = true;
        }
        self.spans.extend(spans);
        self.finish_line();
    }

    fn break_line(&mut self) {
        if !self.open {
            return;
        }
        if self
            .spans
            .iter()
            .any(|span| !span.content.trim().is_empty())
        {
            self.finish_line();
            return;
        }
        self.spans.clear();
        self.indent = 0;
        self.open = false;
    }

    /// Push the spans collected so far as one line, whatever they say.
    fn finish_line(&mut self) {
        self.out.push(Logical {
            indent: self.indent.min(MAX_INDENT),
            spans: std::mem::take(&mut self.spans),
        });
        self.last_blank = false;
        self.indent = 0;
        self.open = false;
    }

    fn blank(&mut self) {
        self.break_line();
        if !self.out.is_empty() && !self.last_blank {
            self.out.push(Logical {
                indent: 0,
                spans: Vec::new(),
            });
            self.last_blank = true;
        }
    }

    fn last_text(&self) -> String {
        self.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>()
            .trim()
            .to_owned()
    }

    fn finish(mut self) -> Vec<Logical> {
        self.break_line();
        while self.out.last().is_some_and(|line| line.spans.is_empty()) {
            self.out.pop();
        }
        self.out
    }
}

/// Break each logical line at the terminal's width, keeping its indent.
fn wrap(lines: Vec<Logical>, width: usize) -> Vec<Logical> {
    let mut out = Vec::new();
    for line in lines {
        if line.spans.is_empty() {
            out.push(Logical {
                indent: 0,
                spans: Vec::new(),
            });
            continue;
        }
        let mut current: Vec<Span<'static>> = Vec::new();
        let mut used = 0usize;
        let mut room = width.saturating_sub(line.indent).max(1);
        let indent = " ".repeat(line.indent);
        // The first row is indented like the ones after it: without it a nested
        // item starts at the column its parent's marker does.
        if !indent.is_empty() {
            current.push(Span::raw(indent.clone()));
        }
        for span in line.spans {
            let style = span.style;
            for word in words(&span.content) {
                let width = display_width(&word);
                if used > 0 && used + width > room {
                    out.push(Logical {
                        indent: line.indent,
                        spans: std::mem::take(&mut current).into_iter().collect(),
                    });
                    // The continuation line is indented, so the next line of a
                    // list item starts where its text does.
                    current.push(Span::raw(indent.clone()));
                    used = 0;
                }
                if width > room && used == 0 {
                    for (piece, piece_width) in split(&word, room) {
                        if used > 0 && used + piece_width > room {
                            out.push(Logical {
                                indent: line.indent,
                                spans: std::mem::take(&mut current),
                            });
                            current.push(Span::raw(indent.clone()));
                            used = 0;
                        }
                        current.push(Span::styled(piece, style));
                        used += piece_width;
                    }
                    continue;
                }
                current.push(Span::styled(word, style));
                used += width;
            }
            let _ = &mut room;
        }
        out.push(Logical {
            indent: line.indent,
            spans: current,
        });
    }
    out
}

/// A line's text, cut into runs a wrap may break between: a word keeps the spaces
/// that follow it, so two words are separated by exactly the space that was typed.
fn words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut after_space = false;
    for ch in text.chars() {
        if ch == ' ' {
            current.push(ch);
            after_space = true;
            continue;
        }
        if after_space && !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
        after_space = false;
        current.push(ch);
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// A word too wide for the line, cut into pieces that fit.
fn split(word: &str, room: usize) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut used = 0usize;
    for ch in word.chars() {
        let width = ch.width().unwrap_or(0);
        if used + width > room && used > 0 {
            out.push((std::mem::take(&mut current), used));
            used = 0;
        }
        current.push(ch);
        used += width;
    }
    if !current.is_empty() {
        out.push((current, used));
    }
    out
}

fn display_width(text: &str) -> usize {
    text.chars().map(|ch| ch.width().unwrap_or(0)).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[Line<'static>]) -> Vec<String> {
        lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    /// A table's cells need a boundary between them and its rows a line of their
    /// own, or the cells of a row read as one run of text.
    #[test]
    fn a_table_keeps_its_rows_and_its_cells_apart() {
        let lines = text(&render("| a | b |\n| - | - |\n| 1 | 2 |\n", 80));
        assert_eq!(lines, ["a │ b", "1 │ 2"]);
    }

    /// A tight nested list breaks where each item starts and indents the first
    /// row of one, so a child reads under its parent rather than beside it.
    #[test]
    fn a_tight_nested_list_indents_its_children() {
        let lines = text(&render("- parent\n  - child\n", 80));
        assert_eq!(lines, ["• parent", "  • child"]);
    }

    /// A blank line inside a fenced block is one of its lines, not spacing.
    #[test]
    fn a_blank_line_in_code_is_kept() {
        let lines = text(&render("```\na\n\nb\n```\n", 80));
        assert_eq!(lines, ["  a", "", "  b"]);
    }
}

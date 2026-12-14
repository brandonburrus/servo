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
use syntect::highlighting::FontStyle;
use syntect::parsing::SyntaxSet;
use unicode_width::UnicodeWidthChar;

use crate::palette_style::PaletteStyle;

/// How deeply an indent nests before a line has no room left to say anything.
const MAX_INDENT: usize = 12;

/// The cells between the widest cell of a column and the one after it.
const CELL_GUTTER: usize = 2;

/// The roles a reply's furniture is drawn in, resolved once for the frame.
///
/// A reply has chrome of its own — a heading, a bullet, a table's columns, a
/// link's target, the accent an inline quote gets — and every piece of it is one
/// of the surface's roles rather than a colour picked here. Passing the resolved
/// styles in keeps this module testable without a terminal: what a reply looks
/// like is a function of its text and these styles.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) struct Chrome {
    pub dim: Style,
    pub faint: Style,
    pub accent: Style,
    pub heading: Style,
    /// Whether the frame has no colour at all, so a snippet keeps its shapes and
    /// drops its hues.
    pub plain: bool,
    /// Whether the frame is drawn on paper, which a snippet's hues have to
    /// answer to: the scheme is an editor's and an editor is dark.
    pub paper: bool,
}

impl Chrome {
    pub(crate) fn new(palette: &servo_agent_sdk::palette::Palette) -> Self {
        use servo_agent_sdk::palette::Role;
        Self {
            dim: palette.style(Role::Dim),
            faint: palette.style(Role::Faint),
            accent: palette.style(Role::Accent),
            heading: palette.style(Role::Heading),
            plain: palette.plain(),
            paper: palette.paper(),
        }
    }
}

/// One line as the markdown said it, before the terminal's width is known.
struct Logical {
    indent: usize,
    spans: Vec<Span<'static>>,
    /// Whether the line is code, which wraps its cells rather than its words.
    literal: bool,
    /// Where a row after the first starts, when the line is a table's.
    ///
    /// A table's cells are already placed, so a row too wide for the terminal
    /// breaks inside its last cell: the rest of it belongs under that cell, not
    /// under the table's first column. `None` continues at the indent, which is
    /// what prose and code do.
    hangs: Option<usize>,
}

/// A reply as lines that fit in `width` cells.
///
/// The chrome is the surface's chrome: a heading, a bullet, a link target, a
/// table's columns and inline code each take one of the roles in [`Chrome`], and
/// nothing here picks a colour of its own.
pub(crate) fn render(text: &str, width: usize, chrome: Chrome) -> Vec<Line<'static>> {
    let width = width.max(1);
    wrap(logical(text, chrome), width)
        .into_iter()
        .map(|line| Line::from(line.spans))
        .collect()
}

/// The blocks of a reply, one logical line each.
fn logical(text: &str, chrome: Chrome) -> Vec<Logical> {
    let mut out = Lines::default();
    let mut inline = Style::new();
    // The inline modifiers open right now, so ending one puts back the ones
    // around it instead of clearing the whole style.
    let mut emphases: Vec<Modifier> = Vec::new();
    let mut quote = 0usize;
    let mut list: Vec<Option<u64>> = Vec::new();
    let mut code: Option<String> = None;
    let mut code_text = String::new();
    let mut heading: Option<HeadingLevel> = None;
    let mut link: Option<String> = None;
    // How many cells of the current table row have been drawn, and whether any of
    // them said anything: a row of empty cells is how a table says it has no
    // headers, and a row with nothing in it is not drawn as a row of rules.
    let mut cells = 0usize;
    let mut header = false;
    let mut said = false;
    // The rows of the table being drawn, and where each of them put its cell
    // gaps. A gap is one space while the rows are collected and is widened when
    // the table ends, because only then is the widest cell of a column known.
    let mut rows: Vec<TableRow> = Vec::new();
    let mut gaps: Vec<(usize, usize)> = Vec::new();

    for event in Parser::new_ext(text, Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES) {
        match event {
            Event::Start(tag) => match tag {
                // The quote depth is the paragraph's indent, so a quoted line is
                // drawn in from the text around it. A paragraph inside a list
                // item finds its line already open, and `start_line` keeps the
                // indent the item's marker was drawn at.
                Tag::Paragraph => out.start_line(quote * 2),
                Tag::Heading { level, .. } => {
                    out.blank();
                    heading = Some(level);
                    inline = innermost(Some(level), &emphases, chrome);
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
                    out.push(&marker, chrome.dim);
                }
                Tag::CodeBlock(kind) => {
                    out.blank();
                    code = Some(match kind {
                        CodeBlockKind::Fenced(language) => language.to_string(),
                        CodeBlockKind::Indented => String::new(),
                    });
                    code_text.clear();
                }
                Tag::Emphasis => {
                    emphases.push(Modifier::ITALIC);
                    inline = innermost(heading, &emphases, chrome);
                }
                Tag::Strong => {
                    emphases.push(Modifier::BOLD);
                    inline = innermost(heading, &emphases, chrome);
                }
                Tag::Strikethrough => {
                    emphases.push(Modifier::CROSSED_OUT);
                    inline = innermost(heading, &emphases, chrome);
                }
                Tag::Table(_) => {
                    out.blank();
                    cells = 0;
                    rows.clear();
                }
                Tag::TableHead => {
                    cells = 0;
                    header = true;
                    said = false;
                    gaps.clear();
                }
                Tag::TableRow => {
                    cells = 0;
                    header = false;
                    said = false;
                    gaps.clear();
                }
                Tag::TableCell => {
                    // A cell boundary is the separator a table row needs: without
                    // one the cells of a row would read as one run of text.
                    if cells > 0 {
                        let reached = out.reached();
                        gaps.push((out.cell_gap(), reached));
                    }
                    cells += 1;
                }
                Tag::Link { dest_url, .. } => link = Some(dest_url.to_string()),
                Tag::Image { dest_url, .. } => {
                    out.push(&format!("[image]({dest_url})"), chrome.dim);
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
                    inline = innermost(None, &emphases, chrome);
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
                    for line in highlight(&code_text, &language, chrome) {
                        out.code_line(quote * 2 + 2, line);
                    }
                    out.blank();
                }
                // A row is a line, so the cells of the next one start their own.
                // A row whose cells were all empty says nothing, and the gaps
                // between its columns would be the only thing on it.
                TagEnd::TableHead | TagEnd::TableRow => {
                    header = false;
                    match said {
                        true => {
                            out.break_line();
                            rows.push(TableRow {
                                line: out.last_line(),
                                gaps: std::mem::take(&mut gaps),
                            });
                        }
                        false => {
                            gaps.clear();
                            out.discard_line();
                        }
                    }
                }
                TagEnd::Table => {
                    out.break_line();
                    out.align(&rows);
                    rows.clear();
                    out.blank();
                }
                TagEnd::Link => {
                    if let Some(url) = link.take()
                        && url != out.last_text()
                    {
                        out.push(&format!(" ({url})"), chrome.dim);
                    }
                }
                TagEnd::Emphasis => {
                    ended(&mut emphases, Modifier::ITALIC);
                    inline = innermost(heading, &emphases, chrome);
                }
                TagEnd::Strong => {
                    ended(&mut emphases, Modifier::BOLD);
                    inline = innermost(heading, &emphases, chrome);
                }
                TagEnd::Strikethrough => {
                    ended(&mut emphases, Modifier::CROSSED_OUT);
                    inline = innermost(heading, &emphases, chrome);
                }
                _ => {}
            },
            Event::Text(text) => match &mut code {
                Some(_) => code_text.push_str(&text),
                // A table's header row is one word per column and has no other
                // way to say it is the header: the delimiter under it is the
                // same delimiter every row has.
                None => {
                    said |= !text.trim().is_empty();
                    out.push(
                        &text,
                        if header {
                            inline.add_modifier(Modifier::BOLD)
                        } else {
                            inline
                        },
                    );
                }
            },
            Event::Code(code) => {
                said |= !code.trim().is_empty();
                match usage(&code) {
                    // The name is what is typed, so it is the accent the surface
                    // marks what to type in; the arguments after it are what the
                    // name takes rather than something to type literally, so they
                    // take the machinery's dim tone instead of a second accent.
                    Some((name, args)) => {
                        out.push(name, chrome.accent);
                        out.push(&format!(" [{args}]"), chrome.dim);
                    }
                    None => out.push(&code, chrome.accent),
                }
            }
            Event::SoftBreak => out.push(" ", Style::new()),
            Event::HardBreak => out.continue_line(),
            Event::Rule => {
                out.blank();
                out.start_line(quote * 2);
                out.push(&"─".repeat(40), chrome.faint);
                out.break_line();
                out.blank();
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                out.push(html.trim(), chrome.dim);
            }
            Event::TaskListMarker(done) => {
                out.push(if done { "[x] " } else { "[ ] " }, Style::new());
            }
            _ => {}
        }
    }
    out.finish()
}

/// The style inline text is drawn in: the heading's, plus every emphasis still
/// open, outermost first.
fn innermost(heading: Option<HeadingLevel>, emphases: &[Modifier], chrome: Chrome) -> Style {
    let mut style = match heading {
        Some(level) => style_of(level, chrome),
        None => Style::new(),
    };
    for modifier in emphases {
        style = style.add_modifier(*modifier);
    }
    style
}

/// Close one emphasis, leaving the ones around it open.
fn ended(emphases: &mut Vec<Modifier>, modifier: Modifier) {
    if let Some(at) = emphases.iter().rposition(|open| *open == modifier) {
        emphases.remove(at);
    }
}

/// Where an inline code span's name ends and its arguments begin.
///
/// A name carries its arguments the way `/help` spells them — a space and a
/// bracketed placeholder, `` `/resume [session-id]` `` — and the two do not read
/// the same way: the name is what is typed, the placeholder stands for what comes
/// after it. Only a trailing bracket is a placeholder, so `` `arr[0]` `` and
/// `` `grep [a-z] out` `` keep their accent whole.
fn usage(code: &str) -> Option<(&str, &str)> {
    let (name, args) = code.split_once(" [")?;
    let args = args.strip_suffix(']')?;
    (!name.is_empty() && !args.is_empty()).then_some((name, args))
}

/// The style a heading level is drawn in.
fn style_of(level: HeadingLevel, chrome: Chrome) -> Style {
    let style = chrome.heading.add_modifier(Modifier::BOLD);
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
fn highlight(code: &str, language: &str, chrome: Chrome) -> Vec<Vec<Span<'static>>> {
    let unhighlighted = || {
        code.lines()
            .map(|line| vec![Span::styled(line.to_owned(), Style::new())])
            .collect::<Vec<_>>()
    };
    let syntaxes = syntaxes();
    let theme = crate::neonchalk::theme(chrome.paper);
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
            Err(_) => return unhighlighted(),
        };
        let mut spans = Vec::new();
        for (style, text) in ranges {
            let color = style.foreground;
            let mut span = if chrome.plain {
                Style::new()
            } else {
                Style::new().fg(Color::Rgb(color.r, color.g, color.b))
            };
            // The scheme carries two of its groups by attribute as well as hue —
            // keyword and the marker that opens a comment are italic — and a
            // no-colour terminal is the one place an attribute still reads.
            if style.font_style.contains(FontStyle::ITALIC) {
                span = span.add_modifier(Modifier::ITALIC);
            }
            if style.font_style.contains(FontStyle::BOLD) {
                span = span.add_modifier(Modifier::BOLD);
            }
            if style.font_style.contains(FontStyle::UNDERLINE) {
                span = span.add_modifier(Modifier::UNDERLINED);
            }
            spans.push(Span::styled(text.to_owned(), span));
        }
        out.push(spans);
    }
    out
}

fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    // Highlighted a line at a time, so the set is the one without newlines: a set
    // built for whole newline-terminated files lets a newline-delimited scope, a
    // line comment most of all, carry into the lines after the one that opened it.
    SET.get_or_init(SyntaxSet::load_defaults_nonewlines)
}

/// One drawn row of a table, and where it put its cell gaps.
///
/// The gaps are recorded rather than written because a gap's width is not known
/// until the table has been read: the column after it starts where the widest
/// cell of the column before it ended.
struct TableRow {
    /// The line of [`Lines::out`] this row was drawn as.
    line: usize,
    /// Each gap's span within that line, and the width the cells before it
    /// reached.
    gaps: Vec<(usize, usize)>,
}

impl TableRow {
    /// How wide each cell is, read back off the one-space gaps the row was
    /// collected with: each gap said how far the cells before it had reached, so
    /// the cell before a gap is what the line grew between that gap and the one
    /// before it.
    fn widths(&self) -> Vec<usize> {
        let mut widths = Vec::with_capacity(self.gaps.len());
        let mut reached = 0;
        for &(_, at) in &self.gaps {
            widths.push(at.saturating_sub(reached));
            reached = at + 1;
        }
        widths
    }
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
        self.open = true;
        self.spans.push(Span::styled(text, style));
        self.last_blank = false;
    }

    /// The gap between two cells, drawn as one space until the table's widest
    /// row is known, which is what the space is widened to.
    fn cell_gap(&mut self) -> usize {
        self.push(" ", Style::new());
        self.spans.len() - 1
    }

    /// The cells the open line has reached, which is where the next gap opens.
    fn reached(&self) -> usize {
        width_of(self.spans.iter().map(|span| span.content.as_ref()))
    }

    /// Which line was finished last, so a row can be found again.
    fn last_line(&self) -> usize {
        self.out.len().saturating_sub(1)
    }

    /// Widen the gaps of a table's rows so its columns line up.
    ///
    /// Every gap was one space while the rows were being collected. Column by
    /// column, the widest row says where the next column starts, and each row's
    /// gap before that column grows to reach it. A row the terminal has to break
    /// still breaks, and it goes on under the cell it broke in, so the columns
    /// keep their reading through the wrap as well as before it.
    fn align(&mut self, rows: &[TableRow]) {
        let columns = rows.iter().map(|row| row.gaps.len()).max().unwrap_or(0);
        if columns == 0 {
            return;
        }
        // Every row's cells first, because a column's start depends on the widths
        // of the cells before it rather than on how far into the line a row's gaps
        // reached: the gaps of the earlier columns are widened as this goes, so a
        // row measured again in place would report a position no other row shares.
        let widths: Vec<Vec<usize>> = rows.iter().map(TableRow::widths).collect();
        let mut starts = vec![0usize];
        for column in 0..columns {
            let widest = widths
                .iter()
                .filter_map(|row| row.get(column))
                .copied()
                .max()
                .unwrap_or(0);
            starts.push(starts[column] + widest + CELL_GUTTER);
        }
        for (row, widths) in rows.iter().zip(&widths) {
            let mut reached = 0;
            for (column, &(span, _)) in row.gaps.iter().enumerate() {
                let Some(&start) = starts.get(column + 1) else {
                    continue;
                };
                let Some(gap) = self
                    .out
                    .get_mut(row.line)
                    .and_then(|line| line.spans.get_mut(span))
                else {
                    continue;
                };
                reached += widths.get(column).copied().unwrap_or(0);
                gap.content = " ".repeat(start.saturating_sub(reached)).into();
                reached = start;
            }
            // A row too wide for the terminal breaks inside its cells, and what
            // is left of it belongs under the cell it broke in: the last one.
            if let Some(line) = self.out.get_mut(row.line) {
                line.hangs = starts.get(row.gaps.len()).copied();
            }
        }
    }

    /// A line of highlighted code, kept even when it is blank.
    ///
    /// A blank line inside Markdown is spacing; a blank line inside code is one of
    /// its lines, and dropping it changes what the code says.
    fn code_line(&mut self, indent: usize, spans: Vec<Span<'static>>) {
        // The indent is the line's rather than its text's, so a row that wraps
        // keeps the block's margin instead of starting at the edge of the screen.
        self.indent = indent;
        self.open = true;
        self.spans.extend(spans);
        self.finish_line(true);
    }

    /// Break the line and start the next one where this one was.
    ///
    /// A hard break is a line break inside one block, not the end of it: the
    /// markdown says these are two lines of the same paragraph, so the second is
    /// drawn at the first one's indent. A quoted line's break stays quoted, and
    /// an item's continuation stays under the item.
    fn continue_line(&mut self) {
        let indent = self.indent;
        self.break_line();
        self.indent = indent;
    }

    /// Forget what was collected for the current line, which is what a row of a
    /// table with nothing in it leaves behind.
    fn discard_line(&mut self) {
        self.spans.clear();
        self.indent = 0;
        self.open = false;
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
            self.finish_line(false);
            return;
        }
        self.spans.clear();
        self.indent = 0;
        self.open = false;
    }

    /// Push the spans collected so far as one line, whatever they say.
    fn finish_line(&mut self, literal: bool) {
        self.out.push(Logical {
            indent: self.indent.min(MAX_INDENT),
            spans: std::mem::take(&mut self.spans),
            literal,
            hangs: None,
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
                literal: false,
                hangs: None,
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
                literal: false,
                hangs: None,
            });
            continue;
        }
        // An indent wider than the row leaves no cell for the text, and a row
        // with nothing but spaces in it is a row nobody can read: the indent
        // gives way, and the nesting it lost is still the marker's.
        let indent_at = line.indent.min(width.saturating_sub(1));
        let mut row = Row::new(
            &mut out,
            indent_at,
            line.indent,
            line.hangs,
            width,
            line.literal,
        );
        // The spaces after a word are the gap to the next one, drawn only where
        // there is a next one on the row: spaces left at the end of a row are
        // not a gap, and spaces carried to the start of one push the text off it.
        let mut gap: Vec<Span<'static>> = Vec::new();
        let mut words = Words::default();
        for span in line.spans {
            if row.literal {
                row.cell(&span);
                continue;
            }
            for word in words.push(span) {
                place(&mut row, &mut gap, word);
            }
        }
        if let Some(word) = words.flush() {
            place(&mut row, &mut gap, word);
        }
        let broken = row.into_line();
        out.push(broken);
    }
    out
}

/// Put one word on the row, breaking first if it does not fit.
///
/// The spaces after a word are the gap to the next one, drawn only where there is
/// a next one on the row: spaces left at the end of a row are not a gap, and
/// spaces carried to the start of one push the text off it. So the gap is handed
/// in, spent by the word that follows it, and left holding this word's own.
fn place(row: &mut Row<'_>, gap: &mut Vec<Span<'static>>, word: Word) {
    let text_width = width_of(word.pieces.iter().map(|(text, _)| text.as_str()));
    let gap_width = width_of(gap.iter().map(|span| span.content.as_ref()));
    if text_width > 0 {
        if row.used > 0 && row.used + gap_width + text_width > row.room {
            row.break_row();
        } else {
            row.used += gap_width;
            row.current.append(gap);
        }
        gap.clear();
        // A word wider than what is left breaks where the row runs out, the same
        // way a code line does: a style change inside a word is not a place a wrap
        // may break, so the word is filled cell by cell and the styles go with it.
        // Cutting it into pieces sized for the room it had when the word started
        // would break it sooner than the plain text of the same words.
        for (text, style) in word.pieces {
            row.cell(&Span::styled(text, style));
        }
    }
    gap.extend(
        word.trail
            .into_iter()
            .map(|(text, style)| Span::styled(text, style)),
    );
}

/// A word of a logical line, and the space that follows it.
#[derive(Default)]
struct Word {
    /// The runs the word is written in, in the order they are drawn.
    pieces: Vec<(String, Style)>,
    /// The gap after it, kept out of the word so a row can end without one.
    trail: Vec<(String, Style)>,
}

impl Word {
    fn is_empty(&self) -> bool {
        self.pieces.is_empty() && self.trail.is_empty()
    }
}

/// The words of a logical line, read across its spans rather than one at a time.
///
/// A word does not end where its style does: `abcdef` written half in bold is one
/// word, and a row that broke at the seam would leave a hole the word was meant to
/// fill. Reading the spans through keeps the styles a word is written in without
/// breaking it between them.
#[derive(Default)]
struct Words {
    word: Word,
    /// Whether the line's first word has started, which is where its own leading
    /// spaces stop being the gap before it and become part of it.
    started: bool,
}

impl Words {
    /// The words `span` finished.
    fn push(&mut self, span: Span<'static>) -> Vec<Word> {
        let mut out = Vec::new();
        let style = span.style;
        let mut rest: &str = span.content.as_ref();
        while !rest.is_empty() {
            let spaces = rest.starts_with(' ');
            let at = if spaces {
                rest.find(|ch: char| ch != ' ').unwrap_or(rest.len())
            } else {
                rest.find(' ').unwrap_or(rest.len())
            };
            let (run, after) = rest.split_at(at);
            if spaces && self.started {
                self.word.trail.push((run.to_owned(), style));
            } else {
                // The spaces before this run closed the word they followed; a
                // line's own leading spaces closed nothing.
                if !self.word.pieces.is_empty() && !self.word.trail.is_empty() {
                    out.push(std::mem::take(&mut self.word));
                }
                self.word.pieces.push((run.to_owned(), style));
                self.started = true;
            }
            rest = after;
        }
        out
    }

    /// The word the line ended in, if it ended in one.
    fn flush(&mut self) -> Option<Word> {
        let word = std::mem::take(&mut self.word);
        self.started = false;
        (!word.is_empty()).then_some(word)
    }
}

/// The row being filled, and the rows it follows on the same logical line.
struct Row<'a> {
    out: &'a mut Vec<Logical>,
    current: Vec<Span<'static>>,
    indent: String,
    line_indent: usize,
    /// Where a row after the first starts, which is the indent unless the line
    /// said otherwise: a table's continuation stays in the column it broke in.
    hang: usize,
    /// The width the rows are being broken at, so a hang narrows the room.
    width: usize,
    /// Cells on this row beside the indent.
    used: usize,
    /// Cells a row has beside its indent.
    room: usize,
    literal: bool,
}

impl Row<'_> {
    /// A row starts where the rows after it do: without the indent on the first
    /// one, a nested item begins at the column its parent's marker does.
    fn new(
        out: &mut Vec<Logical>,
        indent_at: usize,
        line_indent: usize,
        hangs: Option<usize>,
        width: usize,
        literal: bool,
    ) -> Row<'_> {
        let indent = " ".repeat(indent_at);
        let mut current: Vec<Span<'static>> = Vec::new();
        if !indent.is_empty() {
            current.push(Span::raw(indent.clone()));
        }
        // A hang is where a table's column starts, and a table wider than the
        // terminal puts its last column past the edge: a row broken there would
        // have room for one cell at a time. A line whose column the window does
        // not hold goes on where its own lines do instead.
        let hang = match hangs {
            Some(at) if at + 1 < width => at,
            _ => line_indent,
        };
        Row {
            out,
            current,
            indent,
            line_indent,
            hang: hang.min(width.saturating_sub(1)),
            width,
            used: 0,
            room: width - indent_at,
            literal,
        }
    }

    /// Start the next row where the line said its rows go on, which is where
    /// this one started unless the line named a column.
    fn break_row(&mut self) {
        self.out.push(Logical {
            indent: self.hang.min(MAX_INDENT),
            spans: std::mem::take(&mut self.current),
            literal: self.literal,
            hangs: None,
        });
        self.indent = " ".repeat(self.hang);
        self.current.push(Span::raw(self.indent.clone()));
        self.used = 0;
        self.room = self.width - self.hang;
    }

    /// Fill this row with `span`'s cells, keeping every one of them.
    ///
    /// Code is not prose. A run of spaces in it is the text, so a row that ends
    /// where one starts does not keep it as a gap to drop; and a row that wraps
    /// carries the block's indent, which is why the indent is the line's rather
    /// than part of its text. Nothing is trimmed and nothing is reordered: what a
    /// reader sees is what the code says, broken where the row ran out.
    fn cell(&mut self, span: &Span<'static>) {
        let style = span.style;
        let mut piece = String::new();
        for ch in span.content.chars() {
            let width = ch.width().unwrap_or(0);
            if self.used > 0 && self.used + width > self.room {
                if !piece.is_empty() {
                    self.current
                        .push(Span::styled(std::mem::take(&mut piece), style));
                }
                self.break_row();
            }
            piece.push(ch);
            self.used += width;
        }
        if !piece.is_empty() {
            self.current.push(Span::styled(piece, style));
        }
    }

    fn into_line(self) -> Logical {
        Logical {
            indent: self.line_indent,
            spans: self.current,
            literal: self.literal,
            hangs: None,
        }
    }
}

fn width_of<'a>(text: impl Iterator<Item = &'a str>) -> usize {
    text.flat_map(str::chars)
        .map(|ch| ch.width().unwrap_or(0))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use servo_agent_sdk::palette::Role;

    /// One palette for every test: what a line says does not depend on the
    /// terminal it will be said on, and a test that checks a hue checks the hue
    /// a dark 24-bit terminal gets.
    fn palette() -> &'static servo_agent_sdk::palette::Palette {
        static ONCE: OnceLock<servo_agent_sdk::palette::Palette> = OnceLock::new();
        ONCE.get_or_init(|| servo_agent_sdk::palette::Palette::new(true, false, false))
    }

    /// The render every layout test wants: the palette is the frame's problem.
    fn render(text: &str, width: usize) -> Vec<Line<'static>> {
        super::render(text, width, Chrome::new(palette()))
    }

    /// The frame's chrome, resolved the way a dark 24-bit terminal resolves it.
    fn chrome() -> Chrome {
        Chrome::new(palette())
    }

    fn display_width(text: &str) -> usize {
        width_of(std::iter::once(text))
    }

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

    /// The highlighter is handed one line at a time, so it uses the set built for
    /// that. The set built for whole newline-terminated files reads each missing
    /// newline as a scope that has not ended, and a line comment left open colours
    /// the code under it.
    #[test]
    fn a_line_comment_does_not_colour_the_line_after_it() {
        let lines = highlight("// note\nlet x = 1;", "javascript", chrome());
        let colour = |line: &Vec<Span<'static>>, of: &str| {
            line.iter()
                .find(|span| span.content.contains(of))
                .and_then(|span| span.style.fg)
        };
        let comment = colour(&lines[0], "//").expect("the comment is coloured");
        let code = colour(&lines[1], "let").expect("the code under it is coloured");
        assert_ne!(
            comment, code,
            "the code under a comment is not comment-coloured"
        );
    }

    /// The scheme is the author's editor, not a stock theme: a keyword is its
    /// own violet-pink and italic, a string is red, and no two groups share a
    /// hue. A regression to a bundled theme fails this on the first token.
    #[test]
    fn a_fenced_block_is_highlighted_in_the_neonchalk_groups() {
        let lines = highlight("let s = \"hi\"; // note", "rust", chrome());
        let find = |of: &str| {
            lines[0]
                .iter()
                .find(|span| span.content.contains(of))
                .unwrap_or_else(|| panic!("`{of}` is on the line"))
        };
        let keyword = find("let").style;
        let string = find("hi").style;
        let comment = find("note").style;
        assert_eq!(keyword.fg, Some(Color::Rgb(0xda, 0x0c, 0xaa)), "keyword");
        assert_eq!(string.fg, Some(Color::Rgb(0xe8, 0x21, 0x2f)), "string");
        assert_eq!(comment.fg, Some(Color::Rgb(0x41, 0xb6, 0x45)), "comment");
        assert!(
            keyword.add_modifier.contains(Modifier::ITALIC),
            "the scheme carries its keyword weight as an attribute, which is the\
             only half that survives a terminal with no colour"
        );
        assert_ne!(keyword, string);
    }

    /// A frame with no colour keeps the scheme's attributes, because an italic
    /// keyword is still a keyword when the hue is gone.
    #[test]
    fn a_block_in_a_frame_without_colour_keeps_the_attributes() {
        let plain = Chrome::new(&servo_agent_sdk::palette::Palette::new(false, false, true));
        let lines = highlight("let s = 1;", "rust", plain);
        let keyword = lines[0]
            .iter()
            .find(|span| span.content.contains("let"))
            .expect("the keyword is on the line");
        assert_eq!(keyword.style.fg, None, "no hue is asked for");
        assert!(keyword.style.add_modifier.contains(Modifier::ITALIC));
    }

    /// A fence on paper is drawn in the scheme's hues brought down to read
    /// against the page. Its unlabelled case is the one that has no language to
    /// hand it a colour, so it takes the prose tone — which on the dark scheme is
    /// a near-white and on paper has to be ink.
    #[test]
    fn a_block_on_paper_is_drawn_in_ink() {
        let paper = Chrome::new(&servo_agent_sdk::palette::Palette::new(true, true, false));
        let lines = highlight("echo plain", "", paper);
        let span = lines[0].first().expect("the line has text");
        let fg = span.style.fg.expect("a coloured frame asks for a hue");
        let luminance = match fg {
            ratatui::style::Color::Rgb(r, g, b) => {
                let channel = |v: u8| {
                    let v = f64::from(v) / 255.0;
                    if v <= 0.039_28 {
                        v / 12.92
                    } else {
                        ((v + 0.055) / 1.055).powf(2.4)
                    }
                };
                0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
            }
            other => panic!("a snippet is drawn in 24-bit colour, not {other:?}"),
        };
        // `#201d26` is the dark page's ink, so a tone that reads on paper is far
        // above it: the defect was a near-white landing here instead.
        assert!(
            luminance > 0.05,
            "the prose tone holds {luminance:.3} of luminance, which is white-on-white"
        );
    }

    /// Ending an inner emphasis puts back the one it was nested in, so the rest
    /// of a bold run stays bold.
    #[test]
    fn an_inner_emphasis_does_not_end_the_bold_around_it() {
        let lines = render("**bold *italic* still bold**", 80);
        let spans: Vec<&Span<'static>> = lines.iter().flat_map(|line| line.spans.iter()).collect();
        let said: String = spans.iter().map(|span| span.content.as_ref()).collect();
        assert_eq!(said, "bold italic still bold");
        let last = spans.last().expect("the run ends in a span");
        assert!(
            last.style.add_modifier.contains(Modifier::BOLD),
            "the run after the inner emphasis is still bold"
        );
        let italic = spans
            .iter()
            .find(|span| span.content.as_ref() == "italic")
            .expect("the emphasis is a span of its own");
        assert!(
            italic.style.add_modifier.contains(Modifier::ITALIC),
            "the emphasis is italic"
        );
    }

    /// A style change is not a break in the word it happens in: `abcdef` written
    /// half in bold is one word, so a row too narrow for it moves the whole word
    /// rather than folding it at the seam.
    #[test]
    fn a_word_carries_on_across_the_style_it_changes_in() {
        assert_eq!(text(&render("go abc**def**", 8)), ["go", "abcdef"]);
        // Where it does not fit either, it still breaks by cell, and each row
        // keeps the style its own cells were written in.
        let lines = render("**abcdef**ghij", 6);
        assert_eq!(text(&lines), ["abcdef", "ghij"]);
        // A word whose style changes early is still one word: it breaks where
        // the plain text of it would, not where the room the styled part left
        // behind happens to end.
        assert_eq!(
            text(&render("**ab**cdefghijklmnop", 6)),
            text(&render("abcdefghijklmnop", 6))
        );
        let bold = |line: &Line<'static>| {
            line.spans
                .first()
                .map(|span| span.style.add_modifier.contains(Modifier::BOLD))
        };
        assert_eq!(bold(&lines[0]), Some(true));
        assert_eq!(bold(&lines[1]), Some(false));
    }

    /// A word that fills the row exactly is the last thing on it: the space after
    /// it is the gap to the next word, not a row of its own to wrap onto.
    #[test]
    fn an_exact_fit_word_does_not_wrap_on_its_own_space() {
        assert_eq!(text(&render("hello world", 5)), ["hello", "world"]);
        assert_eq!(text(&render("ab cd", 2)), ["ab", "cd"]);
        // Spaces inside a code block are literal and stay where they were typed.
        assert_eq!(text(&render("```\na  b\n```\n", 80)), ["  a  b"]);
    }

    /// A hard break is a line break inside one block, so the line it starts is
    /// drawn where the one before it was: a quoted line's break does not leave
    /// the quote, and an item's continuation stays under its text.
    #[test]
    fn a_hard_break_keeps_the_line_it_breaks_out_of() {
        assert_eq!(
            text(&render("> first  \n> second", 80)),
            ["  first", "  second"]
        );
        assert_eq!(
            text(&render("- a\n  - one  \n  two", 80)),
            ["• a", "  • one", "  two"]
        );
    }

    /// Code is cells, not words: a run of spaces in it is the text, so a wrap
    /// neither drops one nor turns one into a gap, and the rows after the first
    /// keep the block's margin -- the indent is the line's, not its text's.
    #[test]
    fn a_fenced_block_wraps_its_cells_and_keeps_its_margin() {
        assert_eq!(
            text(&render("```\nabcdefghij\n```\n", 10)),
            ["  abcdefgh", "  ij"]
        );
        let rows: Vec<String> = render("```\na  b\n```\n", 4)
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect();
        assert!(
            rows.iter().all(|row| display_width(row) <= 4),
            "no row is drawn past its width: {rows:?}"
        );
        let said: String = rows
            .iter()
            .map(|row| row.chars().skip(2).collect::<String>())
            .collect();
        assert_eq!(said, "a  b", "no space is dropped at a wrap: {rows:?}");
    }

    /// An indent wider than the row leaves no cell for the text, so the indent
    /// gives way: a nested item a reader can read beats a nesting they cannot.
    #[test]
    fn an_indent_too_wide_for_the_row_gives_way() {
        let rows = wrap(
            vec![Logical {
                indent: MAX_INDENT,
                spans: vec![Span::raw("a b")],
                literal: false,
                hangs: None,
            }],
            10,
        );
        let drawn: Vec<String> = rows
            .iter()
            .map(|row| row.spans.iter().map(|span| span.content.as_ref()).collect())
            .collect();
        assert_eq!(drawn, ["         a", "         b"]);
        for row in &drawn {
            assert!(
                display_width(row) <= 10,
                "no row is drawn past its width: {row:?}"
            );
        }
    }

    /// A table's cells need a gap between them and its rows a line of their
    /// own, or the cells of a row read as one run of text.
    ///
    /// The gap is the column's: the second column starts at the same cell on
    /// every row, which is the whole of what a table says that prose does not.
    #[test]
    fn a_table_keeps_its_rows_and_its_cells_apart() {
        let lines = text(&render("| a | b |\n| - | - |\n| 1 | two |\n", 80));
        assert_eq!(lines, ["a  b", "1  two"]);
    }

    /// A tight nested list breaks where each item starts and indents the first
    /// row of one, so a child reads under its parent rather than beside it.
    #[test]
    fn a_tight_nested_list_indents_its_children() {
        let lines = text(&render("- parent\n  - child\n", 80));
        assert_eq!(lines, ["• parent", "  • child"]);
    }

    /// A quote is not a paragraph: its depth is the indent its lines are drawn
    /// at, so what was quoted reads as set aside from the reply around it.
    #[test]
    fn a_quote_is_indented_by_its_depth() {
        let lines = text(&render("plain\n\n> quoted\n>\n> > nested\n", 80));
        assert_eq!(lines, ["plain", "", "  quoted", "", "    nested"]);
    }

    /// A blank line inside a fenced block is one of its lines, not spacing.
    #[test]
    fn a_blank_line_is_kept_inside_a_code_block() {
        let lines = text(&render("```\na\n\nb\n```\n", 80));
        assert_eq!(lines, ["  a", "", "  b"]);
    }

    /// The span that says `needle`, with the style it carries the first time.
    fn span_of<'a>(lines: &'a [Line<'static>], needle: &str) -> &'a Span<'static> {
        lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content == needle)
            .expect("a span saying that")
    }

    fn hue(role: Role) -> Option<Color> {
        palette().style(role).fg
    }

    /// What an inline code span takes after its name is dim: the name is typed,
    /// the placeholder stands for what is typed after it, so only the name is
    /// the accent.
    #[test]
    fn an_arguments_placeholder_is_dim_where_the_name_is_the_accent() {
        let lines = render("`/resume [session-id]`", 80);
        let said: String = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(said, "/resume [session-id]");
        assert_eq!(span_of(&lines, "/resume").style.fg, hue(Role::Accent));
        assert_eq!(
            span_of(&lines, "[session-id]").style.fg,
            hue(Role::Dim),
            "the placeholder is machinery rather than something to type"
        );
        // Code that is not a name and a placeholder keeps its accent whole.
        for code in ["arr[0]", "grep [a-z] out"] {
            let lines = render(&format!("`{code}`"), 80);
            for span in lines.iter().flat_map(|line| line.spans.iter()) {
                assert_eq!(span.style.fg, hue(Role::Accent), "{}", span.content);
            }
        }
    }

    /// A reply's furniture is the surface's furniture: every piece of chrome
    /// asks the palette for a role rather than picking a colour.
    #[test]
    fn a_replys_chrome_is_drawn_in_the_palettes_roles() {
        let lines = render(
            "# title\n\n- one\n\n> quoted\n\nsee [the spec](spec/index.md) and `x`\n",
            80,
        );
        assert_eq!(span_of(&lines, "title").style.fg, hue(Role::Heading));
        assert_eq!(span_of(&lines, "•").style.fg, hue(Role::Dim));
        assert_eq!(span_of(&lines, "x").style.fg, hue(Role::Accent));
        assert_eq!(
            span_of(&lines, "(spec/index.md)").style.fg,
            hue(Role::Dim),
            "a link's target is metadata"
        );
    }

    /// An ordered list counts its own items, and an indented block is code
    /// without a fence and keeps its cells the same way.
    #[test]
    fn an_ordered_list_numbers_its_items_and_an_indented_block_is_literal() {
        assert_eq!(
            text(&render("1. first\n2. second\n", 80)),
            ["1. first", "2. second"],
            "a numbered item says its own number"
        );
        // The number counts the items rather than reading the source's: a list
        // written `1.` twice is still numbered in order.
        assert_eq!(
            text(&render("1. first\n1. second\n3. third\n", 80)),
            ["1. first", "2. second", "3. third"]
        );
        let code = text(&render("text\n\n    a  b\n", 80));
        assert!(
            code.iter().any(|line| line.trim() == "a  b"),
            "the indented block is drawn as code: {code:?}"
        );
    }

    /// Strikethrough is a modifier and nothing else: a struck word is one run of
    /// text, so the run after it is not struck.
    #[test]
    fn a_struck_run_is_marked_through_and_the_run_after_it_is_not() {
        let lines = render("~~gone~~ and kept", 80);
        let struck = span_of(&lines, "gone");
        assert!(
            struck.style.add_modifier.contains(Modifier::CROSSED_OUT),
            "the struck run is struck"
        );
        assert!(
            !span_of(&lines, "kept")
                .style
                .add_modifier
                .contains(Modifier::CROSSED_OUT),
            "the run after it is not"
        );
    }

    /// An image cannot be drawn, so it is named and its source is said dim: the
    /// reader still learns the reply had one.
    #[test]
    fn an_image_says_what_it_is_and_where_it_is() {
        let lines = render("see ![a chart](chart.png) here", 80);
        let said = text(&lines).join("\n");
        assert!(said.contains("[image](chart.png)"), "{said:?}");
        assert_eq!(
            span_of(&lines, "[image](chart.png)").style.fg,
            hue(Role::Dim),
            "a thing that was not drawn is metadata"
        );
    }

    /// One break is a space and two are a line, because that is the difference the
    /// markdown made; a rule across the page is drawn as one.
    #[test]
    fn a_soft_break_joins_and_a_hard_break_breaks() {
        assert_eq!(text(&render("one\ntwo", 80)), ["one two"]);
        assert_eq!(text(&render("one  \ntwo", 80)), ["one", "two"]);
        let ruled = text(&render("above\n\n---\n\nbelow", 80));
        assert!(
            ruled.iter().any(|line| line == &"─".repeat(40)),
            "the rule is drawn across the page: {ruled:?}"
        );
        assert!(
            ruled.iter().any(|line| line == "above") && ruled.iter().any(|line| line == "below"),
            "the rule did not swallow the text around it: {ruled:?}"
        );
    }

    /// Raw HTML is not rendered, so it is shown as it was written rather than
    /// dropped: a reply that says `<br>` said something.
    #[test]
    fn markup_is_shown_as_it_was_written() {
        let said = text(&render("a <b>bold</b> word", 80)).join("\n");
        assert_eq!(said, "a <b>bold</b> word");
    }

    /// The top heading is underlined as well as bold, which is what tells it from
    /// the levels under it.
    #[test]
    fn the_top_heading_is_underlined_and_the_levels_below_are_not() {
        let lines = render("# Title\n\n## Section\n", 80);
        let title = span_of(&lines, "Title").style;
        let section = span_of(&lines, "Section").style;
        assert!(title.add_modifier.contains(Modifier::UNDERLINED));
        assert!(title.add_modifier.contains(Modifier::BOLD));
        assert!(section.add_modifier.contains(Modifier::BOLD));
        assert!(!section.add_modifier.contains(Modifier::UNDERLINED));
    }

    /// A table can say it has no headers: GFM wants a header row, so the row is
    /// written as empty cells, and drawing it would leave a row of gaps above a
    /// table that is all body.
    #[test]
    fn a_table_with_an_empty_header_draws_no_header_row() {
        let lines = render("| | |\n| - | - |\n| `/help` | say what |\n", 80);
        let said = text(&lines);
        assert_eq!(said, ["/help  say what"], "{said:?}");
    }

    /// The gap is the only thing separating two cells, and the header is the
    /// only row that has no other way of saying it is the header.
    #[test]
    fn a_table_aligns_its_columns_and_bolds_the_header() {
        let lines = render("| name | cost |\n| - | - |\n| a | two |\n", 80);
        assert_eq!(text(&lines), ["name  cost", "a     two"]);
        assert!(
            span_of(&lines, "name")
                .style
                .add_modifier
                .contains(Modifier::BOLD)
        );
        assert!(
            !span_of(&lines, "a")
                .style
                .add_modifier
                .contains(Modifier::BOLD)
        );
    }

    /// Every column starts where the widest row of the columns before it ends, so
    /// a cell is measured from its own row rather than from how far the row had
    /// reached: a third column whose row narrows in the middle still lines up with
    /// the third column of a row that widens there.
    #[test]
    fn a_table_lines_up_a_column_after_a_cell_that_changed_width() {
        let lines = render(
            "| a | b | c |\n| - | - | - |\n| aaaa | b | c |\n| a | bbbb | c |\n",
            80,
        );
        assert_eq!(
            text(&lines),
            ["a     b     c", "aaaa  b     c", "a     bbbb  c"]
        );
    }

    /// A row too wide for the terminal breaks, and what is left of it goes on
    /// under the cell it broke in: a summary wraps in its own column instead of
    /// running back under the names, which is the shape `/help` is drawn in.
    #[test]
    fn a_table_row_that_wraps_goes_on_under_the_cell_it_broke_in() {
        let lines = render(
            "| command | description |\n| - | - |\n| `/new` | Start a new session |\n| `/resume` | Resume a session, the list of which is drawn beside it |\n",
            30,
        );
        let rows = text(&lines);
        let summary = rows[0].find("description").expect("a header row");
        assert_eq!(summary, 9, "the columns line up: {rows:?}");
        assert_eq!(
            rows[3..].to_vec(),
            [
                format!("{}list of which is", " ".repeat(summary)),
                format!("{}drawn beside it", " ".repeat(summary)),
            ],
            "{rows:?}"
        );
    }

    /// A table wider than the terminal puts its last column past the edge, and a
    /// row broken there would have room for one cell at a time. A line whose
    /// column the window does not hold goes on where its own lines do; one whose
    /// column it does hold still hangs under that column.
    #[test]
    fn a_table_column_past_the_edge_wraps_at_the_margin() {
        let table = "| command | description |\n| - | - |\n| `/a-command-with-a-long-name` | Start a session |\n";
        // The second column starts at 29 of the 30 cells, so a row broken there
        // would be one cell wide from then on.
        let rows = text(&render(table, 30));
        assert_eq!(
            rows,
            [
                "command",
                "description",
                "/a-command-with-a-long-name",
                "Start a session",
            ],
            "{rows:?}"
        );
        // Two more cells of room and the column is inside the window, so the row
        // that breaks goes on under the cell it broke in.
        let rows = text(&render(table, 40));
        assert_eq!(
            rows,
            [
                format!("command{}description", " ".repeat(22)),
                "/a-command-with-a-long-name  Start a".to_owned(),
                format!("{}session", " ".repeat(29)),
            ],
            "{rows:?}"
        );
    }
}

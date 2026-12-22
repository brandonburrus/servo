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

use std::collections::VecDeque;
use std::sync::OnceLock;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use syntect::parsing::SyntaxSet;
use unicode_width::UnicodeWidthChar;

use crate::palette_style::PaletteStyle;

/// How deeply an indent nests before a line has no room left to say anything.
const MAX_INDENT: usize = 12;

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
    pub steer: Style,
    pub prose: Style,
    pub key: Style,
    pub mention: Style,
    pub shell: Style,
    /// The hue of each token group of a snippet, in the order of `Code::ALL`.
    /// The theme decides them, so a frame with no colour has none, and a snippet
    /// keeps its shapes and drops its hues.
    pub code: [Style; 14],
}

impl Chrome {
    pub(crate) fn new(palette: &servo_agent_sdk::palette::Palette) -> Self {
        use servo_agent_sdk::palette::{Code, Role};
        Self {
            dim: palette.style(Role::Dim),
            faint: palette.style(Role::Faint),
            accent: palette.style(Role::Accent),
            heading: palette.style(Role::Heading),
            steer: palette.style(Role::Steer),
            prose: palette.style(Role::Prose),
            key: palette.style(Role::Key),
            mention: palette.style(Role::Mention),
            shell: palette.style(Role::Shell),
            code: Code::ALL.map(|group| palette.code_style(group)),
        }
    }

    /// The same frame stripped of every role colour and snippet highlight.
    ///
    /// Markdown's marks and modifiers stay: headings keep their weight, lists
    /// their bullets, quotes their spine, and code its outline. Only the hues
    /// are gone, which is what lets a thought take the thought's own tone.
    pub(crate) fn monochrome(&self) -> Self {
        Self {
            dim: Style::new(),
            faint: Style::new(),
            accent: Style::new(),
            heading: Style::new(),
            steer: Style::new(),
            prose: Style::new(),
            key: Style::new(),
            mention: Style::new(),
            shell: Style::new(),
            code: [Style::new(); 14],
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
    render_styled(text, width, chrome, Style::new(), 0)
}

/// A reply as lines that fit in `width` cells, with `margin` cells kept clear
/// on the right of every table so its frame does not run into the edge.
pub(crate) fn render_with_margin(
    text: &str,
    width: usize,
    chrome: Chrome,
    margin: usize,
) -> Vec<Line<'static>> {
    render_styled(text, width, chrome, Style::new(), margin)
}

/// A reply laid out under a base style that every span inherits.
///
/// Used for the thought, whose markdown keeps its shapes and modifiers but
/// sits in the thought's `DIM` italic instead of the reply's palette.
pub(crate) fn render_styled(
    text: &str,
    width: usize,
    chrome: Chrome,
    base: Style,
    right_margin: usize,
) -> Vec<Line<'static>> {
    let width = width.max(1);
    let mut cur = Cursor::new(text);
    let blocks = normalize_blocks(parse_blocks(&mut cur));
    let logicals = render_blocks(
        &blocks,
        width,
        chrome,
        RenderContext {
            indent: 0,
            italic_prose: false,
            right_margin,
        },
    );
    logicals
        .into_iter()
        .map(|line| {
            let mut spans = line.spans;
            for span in &mut spans {
                span.style = base.patch(span.style);
            }
            Line::from(spans)
        })
        .collect()
}

enum Block {
    Paragraph(Vec<Token>),
    Heading {
        level: HeadingLevel,
        tokens: Vec<Token>,
    },
    Quote(Vec<Block>),
    List(ListBlock),
    Code {
        lang: String,
        text: String,
    },
    Table(TableBlock),
    Html(String),
    Rule,
}

struct ListBlock {
    start: Option<u64>,
    loose: bool,
    items: Vec<Vec<Block>>,
}

struct TableBlock {
    align: Vec<Alignment>,
    col_count: usize,
    rows: Vec<TableRow>,
}

struct TableRow {
    header: bool,
    cells: Vec<Vec<Token>>,
}

#[derive(Clone)]
enum Token {
    Text { text: String, em: Modifier },
    TaskMarker(bool),
    Code { code: String, em: Modifier },
    Html { html: String, em: Modifier },
    Link { url: String, children: Vec<Token> },
    Image { url: String, alt: Vec<Token> },
    Break { em: Modifier },
}

struct Cursor<'a> {
    events: VecDeque<Event<'a>>,
}

impl<'a> Cursor<'a> {
    fn new(text: &'a str) -> Self {
        let options =
            Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
        Self {
            events: Parser::new_ext(text, options).collect(),
        }
    }

    fn peek(&self) -> Option<&Event<'a>> {
        self.events.front()
    }

    fn next(&mut self) -> Option<Event<'a>> {
        self.events.pop_front()
    }
}

fn is_block_start(tag: &Tag<'_>) -> bool {
    matches!(
        tag,
        Tag::Paragraph
            | Tag::Heading { .. }
            | Tag::BlockQuote(_)
            | Tag::CodeBlock(_)
            | Tag::HtmlBlock
            | Tag::List(_)
            | Tag::Item
            | Tag::FootnoteDefinition(_)
            | Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition
            | Tag::Table(_)
            | Tag::TableHead
            | Tag::TableRow
            | Tag::TableCell
            | Tag::MetadataBlock(_)
    )
}

fn parse_blocks(cur: &mut Cursor<'_>) -> Vec<Block> {
    let mut blocks = Vec::new();
    while let Some(event) = cur.next() {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {
                    let tokens = parse_inline(cur, Modifier::empty(), InlineStop::End);
                    blocks.push(Block::Paragraph(tokens));
                }
                Tag::Heading { level, .. } => {
                    let tokens = parse_inline(cur, Modifier::empty(), InlineStop::End);
                    blocks.push(Block::Heading { level, tokens });
                }
                Tag::BlockQuote(_) => {
                    let inner = parse_blocks_until(cur);
                    blocks.push(Block::Quote(inner));
                }
                Tag::CodeBlock(kind) => {
                    let lang = match kind {
                        CodeBlockKind::Fenced(info) => language_name(&info),
                        CodeBlockKind::Indented => String::new(),
                    };
                    let text = parse_code_text(cur);
                    blocks.push(Block::Code { lang, text });
                }
                Tag::HtmlBlock => {
                    blocks.push(Block::Html(parse_html_text(cur)));
                }
                Tag::List(start) => {
                    blocks.push(Block::List(parse_list(cur, start)));
                }
                Tag::Table(align) => {
                    blocks.push(Block::Table(parse_table(cur, align)));
                }
                _ => {}
            },
            Event::Rule => blocks.push(Block::Rule),
            Event::End(_) => break,
            _ => {}
        }
    }
    blocks
}

fn parse_blocks_until(cur: &mut Cursor<'_>) -> Vec<Block> {
    let mut blocks = Vec::new();
    while let Some(event) = cur.next() {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {
                    let tokens = parse_inline(cur, Modifier::empty(), InlineStop::End);
                    blocks.push(Block::Paragraph(tokens));
                }
                Tag::Heading { level, .. } => {
                    let tokens = parse_inline(cur, Modifier::empty(), InlineStop::End);
                    blocks.push(Block::Heading { level, tokens });
                }
                Tag::BlockQuote(_) => {
                    let inner = parse_blocks_until(cur);
                    blocks.push(Block::Quote(inner));
                }
                Tag::CodeBlock(kind) => {
                    let lang = match kind {
                        CodeBlockKind::Fenced(info) => language_name(&info),
                        CodeBlockKind::Indented => String::new(),
                    };
                    let text = parse_code_text(cur);
                    blocks.push(Block::Code { lang, text });
                }
                Tag::HtmlBlock => {
                    blocks.push(Block::Html(parse_html_text(cur)));
                }
                Tag::List(start) => {
                    blocks.push(Block::List(parse_list(cur, start)));
                }
                Tag::Table(align) => {
                    blocks.push(Block::Table(parse_table(cur, align)));
                }
                _ => {}
            },
            Event::Rule => blocks.push(Block::Rule),
            Event::End(TagEnd::BlockQuote(_)) => break,
            _ => {}
        }
    }
    blocks
}

fn parse_code_text(cur: &mut Cursor<'_>) -> String {
    let mut text = String::new();
    while let Some(event) = cur.next() {
        match event {
            Event::Text(part) => text.push_str(&part),
            Event::End(TagEnd::CodeBlock) => break,
            _ => {}
        }
    }
    text
}

fn parse_html_text(cur: &mut Cursor<'_>) -> String {
    let mut html = String::new();
    while let Some(event) = cur.next() {
        match event {
            Event::Html(part) | Event::InlineHtml(part) => html.push_str(&part),
            Event::End(TagEnd::HtmlBlock) => break,
            _ => {}
        }
    }
    html
}

fn language_name(info: &str) -> String {
    let token = info.split_whitespace().next().unwrap_or("");
    let token = token.strip_prefix('{').unwrap_or(token);
    let token = token.strip_prefix('.').unwrap_or(token);
    let token = token.strip_suffix('}').unwrap_or(token);
    token.to_ascii_lowercase()
}

fn parse_list(cur: &mut Cursor<'_>, start: Option<u64>) -> ListBlock {
    let mut items = Vec::new();
    let mut loose = false;
    while let Some(event) = cur.next() {
        match event {
            Event::Start(Tag::Item) => {
                let (blocks, item_loose) = parse_item(cur);
                loose = loose || item_loose;
                items.push(blocks);
            }
            Event::End(TagEnd::List(_)) => break,
            _ => {}
        }
    }
    ListBlock {
        start,
        loose,
        items,
    }
}

fn parse_item(cur: &mut Cursor<'_>) -> (Vec<Block>, bool) {
    let mut blocks = Vec::new();
    let mut loose = false;
    loop {
        let Some(event) = cur.peek().cloned() else {
            break;
        };
        match event {
            Event::Start(Tag::Paragraph) => {
                cur.next();
                loose = true;
                let tokens = parse_inline(cur, Modifier::empty(), InlineStop::End);
                blocks.push(Block::Paragraph(tokens));
            }
            Event::Start(Tag::Heading { level, .. }) => {
                cur.next();
                let tokens = parse_inline(cur, Modifier::empty(), InlineStop::End);
                blocks.push(Block::Heading { level, tokens });
            }
            Event::Start(Tag::BlockQuote(_)) => {
                cur.next();
                let inner = parse_blocks_until(cur);
                blocks.push(Block::Quote(inner));
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                cur.next();
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => language_name(&info),
                    CodeBlockKind::Indented => String::new(),
                };
                let text = parse_code_text(cur);
                blocks.push(Block::Code { lang, text });
            }
            Event::Start(Tag::HtmlBlock) => {
                cur.next();
                blocks.push(Block::Html(parse_html_text(cur)));
            }
            Event::Start(Tag::List(start)) => {
                cur.next();
                blocks.push(Block::List(parse_list(cur, start)));
            }
            Event::Start(Tag::Table(align)) => {
                cur.next();
                blocks.push(Block::Table(parse_table(cur, align)));
            }
            Event::Rule => {
                cur.next();
                blocks.push(Block::Rule);
            }
            Event::End(TagEnd::Item) => {
                cur.next();
                break;
            }
            Event::Start(Tag::Item) => {
                cur.next();
            }
            Event::Start(tag) if is_block_start(&tag) => {
                cur.next();
            }
            _ => {
                let tokens = parse_inline(cur, Modifier::empty(), InlineStop::Item);
                if !tokens.is_empty() {
                    blocks.push(Block::Paragraph(tokens));
                }
            }
        }
    }
    (blocks, loose)
}

fn parse_table(cur: &mut Cursor<'_>, align: Vec<Alignment>) -> TableBlock {
    let mut rows = Vec::new();
    let mut col_count = align.len();
    loop {
        let Some(event) = cur.peek() else {
            break;
        };
        match event {
            Event::Start(Tag::TableHead) => {
                cur.next();
                let cells = parse_table_cells(cur);
                col_count = col_count.max(cells.len());
                rows.push(TableRow {
                    header: true,
                    cells,
                });
            }
            Event::Start(Tag::TableRow) => {
                cur.next();
                let cells = parse_table_cells(cur);
                col_count = col_count.max(cells.len());
                rows.push(TableRow {
                    header: false,
                    cells,
                });
            }
            Event::End(TagEnd::Table) => {
                cur.next();
                break;
            }
            _ => {
                cur.next();
            }
        }
    }
    TableBlock {
        align,
        col_count,
        rows,
    }
}

fn parse_table_cells(cur: &mut Cursor<'_>) -> Vec<Vec<Token>> {
    let mut cells = Vec::new();
    loop {
        let Some(event) = cur.peek().cloned() else {
            break;
        };
        match event {
            Event::Start(Tag::TableCell) => {
                cur.next();
                let tokens = parse_inline(cur, Modifier::empty(), InlineStop::End);
                cells.push(tokens);
            }
            Event::End(_) => {
                cur.next();
                break;
            }
            _ => {
                cur.next();
            }
        }
    }
    cells
}

#[derive(Clone, Copy)]
enum InlineStop {
    End,
    Item,
}

fn parse_inline(cur: &mut Cursor<'_>, modifiers: Modifier, stop: InlineStop) -> Vec<Token> {
    let mut tokens: Vec<Token> = Vec::new();
    while let Some(event) = cur.peek().cloned() {
        match event {
            Event::Text(text) => {
                cur.next();
                tokens.push(Token::Text {
                    text: sanitize(&text),
                    em: modifiers,
                });
            }
            Event::Code(code) => {
                cur.next();
                tokens.push(Token::Code {
                    code: code.to_string(),
                    em: modifiers,
                });
            }
            Event::InlineHtml(html) => {
                cur.next();
                tokens.push(Token::Html {
                    html: html.to_string(),
                    em: modifiers,
                });
            }
            Event::SoftBreak => {
                cur.next();
                tokens.push(Token::Text {
                    text: " ".to_string(),
                    em: modifiers,
                });
            }
            Event::HardBreak => {
                cur.next();
                tokens.push(Token::Break { em: modifiers });
            }
            Event::TaskListMarker(done) => {
                cur.next();
                tokens.push(Token::TaskMarker(done));
            }
            Event::InlineMath(text) | Event::DisplayMath(text) => {
                cur.next();
                tokens.push(Token::Text {
                    text: sanitize(&text),
                    em: modifiers,
                });
            }
            Event::FootnoteReference(name) => {
                cur.next();
                tokens.push(Token::Text {
                    text: format!("[{name}]"),
                    em: modifiers,
                });
            }
            Event::Start(Tag::Emphasis) => {
                cur.next();
                let em = with_modifier(modifiers, Modifier::ITALIC);
                let inner = parse_inline(cur, em, InlineStop::End);
                tokens.extend(inner);
            }
            Event::Start(Tag::Strong) => {
                cur.next();
                let em = with_modifier(modifiers, Modifier::BOLD);
                let inner = parse_inline(cur, em, InlineStop::End);
                tokens.extend(inner);
            }
            Event::Start(Tag::Strikethrough) => {
                cur.next();
                let em = with_modifier(modifiers, Modifier::CROSSED_OUT);
                let inner = parse_inline(cur, em, InlineStop::End);
                tokens.extend(inner);
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                cur.next();
                let children = parse_inline(cur, modifiers, InlineStop::End);
                tokens.push(Token::Link {
                    url: dest_url.to_string(),
                    children,
                });
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                cur.next();
                let alt = parse_inline(cur, modifiers, InlineStop::End);
                tokens.push(Token::Image {
                    url: dest_url.to_string(),
                    alt,
                });
            }
            Event::Start(tag) => {
                if is_block_start(&tag) {
                    break;
                }
                cur.next();
            }
            Event::End(end) => match stop {
                InlineStop::End => {
                    cur.next();
                    break;
                }
                InlineStop::Item if matches!(end, TagEnd::Item) => break,
                _ => {
                    cur.next();
                }
            },
            _ => {
                cur.next();
            }
        }
    }
    tokens
}

fn sanitize(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

fn with_modifier(base: Modifier, modifier: Modifier) -> Modifier {
    base | modifier
}

fn normalize_blocks(blocks: Vec<Block>) -> Vec<Block> {
    blocks
        .into_iter()
        .filter_map(|block| match block {
            Block::Paragraph(tokens) => {
                let meaningful = tokens.iter().any(|token| match token {
                    Token::Text { text, .. } => !text.is_empty(),
                    Token::TaskMarker(_) => false,
                    Token::Html { html, .. } => !html.trim().is_empty(),
                    Token::Link { .. } => true,
                    _ => true,
                });
                meaningful.then_some(Block::Paragraph(tokens))
            }
            Block::Quote(inner) => {
                let inner = normalize_blocks(inner);
                (!inner.is_empty()).then_some(Block::Quote(inner))
            }
            other => Some(other),
        })
        .collect()
}

fn split_code_lines(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<String> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned())
        .collect();
    if lines.len() > 1 && lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    lines
}

fn render_blocks(
    blocks: &[Block],
    width: usize,
    chrome: Chrome,
    ctx: RenderContext,
) -> Vec<Logical> {
    let mut out = Vec::new();
    for block in blocks {
        let lines = match block {
            Block::Paragraph(tokens) => render_paragraph(
                tokens,
                width,
                chrome,
                ParagraphOptions {
                    indent: ctx.indent,
                    hang: ctx.indent,
                    base_style: Style::new(),
                    marker: None,
                    italic_prose: ctx.italic_prose,
                },
            ),
            Block::Heading { level, tokens } => render_paragraph(
                tokens,
                width,
                chrome,
                ParagraphOptions {
                    indent: ctx.indent,
                    hang: ctx.indent,
                    base_style: style_of(*level, chrome),
                    marker: None,
                    italic_prose: false,
                },
            ),
            Block::Rule => render_rule(width, chrome, ctx),
            Block::Code { lang, text } => render_code(lang, text, width, chrome, ctx),
            Block::Quote(inner) => render_quote(inner, width, chrome, ctx),
            Block::List(list) => render_list(list, width, chrome, ctx),
            Block::Table(table) => render_table(table, width, chrome, ctx),
            Block::Html(html) => render_paragraph(
                &[Token::Html {
                    html: html.clone(),
                    em: Modifier::empty(),
                }],
                width,
                chrome,
                ParagraphOptions {
                    indent: ctx.indent,
                    hang: ctx.indent,
                    base_style: Style::new(),
                    marker: None,
                    italic_prose: false,
                },
            ),
        };
        if !lines.is_empty() {
            out.extend(lines);
            out.push(Logical {
                indent: 0,
                spans: Vec::new(),
                literal: false,
                hangs: None,
            });
        }
    }
    while out.last().is_some_and(|line| line.spans.is_empty()) {
        out.pop();
    }
    out
}

#[derive(Clone, Copy)]
struct RenderContext {
    indent: usize,
    italic_prose: bool,
    right_margin: usize,
}

struct ParagraphOptions<'a> {
    indent: usize,
    hang: usize,
    base_style: Style,
    marker: Option<&'a [Span<'static>]>,
    italic_prose: bool,
}

fn clamp_indent(indent: usize) -> usize {
    indent.min(MAX_INDENT)
}

fn render_rule(width: usize, chrome: Chrome, ctx: RenderContext) -> Vec<Logical> {
    let indent = clamp_indent(ctx.indent);
    let len = width.saturating_sub(indent).clamp(1, 40);
    let mut spans = Vec::new();
    if let Some(spaces) = spaces_span(indent) {
        spans.push(spaces);
    }
    spans.push(Span::styled("─".repeat(len), chrome.faint));
    vec![final_line(spans)]
}

fn final_line(spans: Vec<Span<'static>>) -> Logical {
    Logical {
        indent: 0,
        spans,
        literal: true,
        hangs: None,
    }
}

fn append_styled(out: &mut Vec<Span<'static>>, text: &str, style: Style) {
    if text.is_empty() {
        return;
    }
    let clean = sanitize(text);
    if let Some(last) = out.last_mut()
        && last.style == style
    {
        last.content.to_mut().push_str(&clean);
        return;
    }
    out.push(Span::styled(clean, style));
}

fn spaces_span(n: usize) -> Option<Span<'static>> {
    (n > 0).then(|| Span::raw(" ".repeat(n)))
}

fn trim_spans_end(spans: &[Span<'static>]) -> Vec<Span<'static>> {
    let mut out = spans.to_vec();
    while let Some(last) = out.last_mut() {
        let trimmed = last.content.trim_end();
        if trimmed.is_empty() {
            out.pop();
        } else {
            if trimmed.len() != last.content.len() {
                last.content = trimmed.to_owned().into();
            }
            break;
        }
    }
    out
}

fn trim_spans_start(spans: &[Span<'static>]) -> Vec<Span<'static>> {
    let mut out = spans.to_vec();
    while !out.is_empty() {
        let trimmed = out[0].content.trim_start();
        if trimmed.is_empty() {
            out.remove(0);
        } else {
            if trimmed.len() != out[0].content.len() {
                out[0].content = trimmed.to_owned().into();
            }
            break;
        }
    }
    out
}

fn spans_width(spans: &[Span<'static>]) -> usize {
    width_of(spans.iter().map(|span| span.content.as_ref()))
}

fn split_spans_by_cells(spans: &[Span<'static>], room: usize) -> Vec<Vec<Span<'static>>> {
    let mut chunks = Vec::new();
    let mut cur: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;
    for span in spans {
        for ch in span.content.chars() {
            let w = ch.width().unwrap_or(0);
            if used > 0 && used + w > room {
                if !cur.is_empty() {
                    chunks.push(std::mem::take(&mut cur));
                }
                used = 0;
            }
            let mut buf = [0u8; 4];
            append_styled(&mut cur, ch.encode_utf8(&mut buf), span.style);
            used += w;
        }
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    if chunks.is_empty() {
        chunks.push(Vec::new());
    }
    chunks
}

fn clip_spans(spans: &[Span<'static>], max_cells: usize) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let mut cur: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;
    for span in spans {
        for ch in span.content.chars() {
            let w = ch.width().unwrap_or(0);
            if used + w > max_cells {
                if !cur.is_empty() {
                    out.extend(cur);
                }
                return out;
            }
            let mut buf = [0u8; 4];
            append_styled(&mut cur, ch.encode_utf8(&mut buf), span.style);
            used += w;
        }
    }
    if !cur.is_empty() {
        out.extend(cur);
    }
    out
}

fn tokens_plain_text(tokens: &[Token]) -> String {
    let mut text = String::new();
    for token in tokens {
        match token {
            Token::Text { text: part, .. } => text.push_str(part),
            Token::TaskMarker(_) => {}
            Token::Code { code, .. } => text.push_str(code),
            Token::Html { html, .. } => text.push_str(html.trim()),
            Token::Link { children, .. } => text.push_str(&tokens_plain_text(children)),
            Token::Image { alt, .. } => text.push_str(&tokens_plain_text(alt)),
            Token::Break { .. } => text.push(' '),
        }
    }
    text
}

fn decorate(base: Style, em: Modifier, underline: bool, italic: bool) -> Style {
    let mut style = base.add_modifier(em);
    if underline {
        style = style.add_modifier(Modifier::UNDERLINED);
    }
    if italic {
        style = style.add_modifier(Modifier::ITALIC);
    }
    style
}

fn inline_spans(
    tokens: &[Token],
    base_style: Style,
    chrome: Chrome,
    underline: bool,
    italic_prose: bool,
) -> Vec<Span<'static>> {
    let mut out: Vec<Span<'static>> = Vec::new();
    for token in tokens {
        match token {
            Token::TaskMarker(_) => {}
            Token::Text { text, em } => {
                let style = decorate(base_style, *em, underline, italic_prose);
                append_styled(&mut out, text, style);
            }
            Token::Code { code, em } => {
                if let Some(spans) = shortcut_spans(code, base_style, chrome, *em, underline) {
                    out.extend(spans);
                } else {
                    let code_style =
                        decorate(base_style.patch(chrome.accent), *em, underline, false);
                    if let Some((name, args)) = usage(code) {
                        append_styled(&mut out, name, code_style);
                        let args_style =
                            decorate(base_style.patch(chrome.dim), *em, underline, false);
                        append_styled(&mut out, &format!(" [{args}]"), args_style);
                    } else {
                        append_styled(&mut out, code, code_style);
                    }
                }
            }
            Token::Html { html, em } => {
                let trimmed = html.trim();
                if !trimmed.is_empty() {
                    let style = decorate(base_style.patch(chrome.dim), *em, underline, false);
                    append_styled(&mut out, trimmed, style);
                }
            }
            Token::Link { url, children } => {
                let label = tokens_plain_text(children);
                let label = label.trim();
                let link_spans = inline_spans(children, base_style, chrome, true, italic_prose);
                out.extend(link_spans);
                if !url.is_empty() && label != url {
                    append_styled(&mut out, &format!(" ({url})"), chrome.dim);
                }
            }
            Token::Image { url, alt } => {
                let alt_spans = inline_spans(alt, base_style, chrome, underline, italic_prose);
                out.extend(alt_spans);
                if !url.is_empty() {
                    append_styled(&mut out, &format!(" ({url})"), chrome.dim);
                }
            }
            Token::Break { em } => {
                let style = decorate(base_style, *em, underline, italic_prose);
                append_styled(&mut out, " ", style);
            }
        }
    }
    out
}

fn render_paragraph(
    tokens: &[Token],
    width: usize,
    chrome: Chrome,
    opts: ParagraphOptions<'_>,
) -> Vec<Logical> {
    let segments = split_token_breaks(tokens);
    let mut out = Vec::new();
    let mut saw_content = false;
    for segment in &segments {
        let has_content = segment.iter().any(|token| match token {
            Token::Break { .. } => false,
            Token::Text { text, .. } => !text.is_empty(),
            _ => true,
        });
        if !has_content {
            continue;
        }
        let first = !saw_content;
        let indent = if first { opts.indent } else { opts.hang };
        let segment_opts = ParagraphOptions {
            indent,
            hang: opts.hang,
            base_style: opts.base_style,
            marker: if first { opts.marker } else { None },
            italic_prose: opts.italic_prose,
        };
        out.extend(render_token_segment(segment, width, chrome, &segment_opts));
        saw_content = true;
    }
    if out.is_empty()
        && let Some(marker) = opts.marker
    {
        let indent = clamp_indent(opts.indent);
        let logical = Logical {
            indent,
            spans: marker.to_vec(),
            literal: false,
            hangs: Some(clamp_indent(opts.hang)),
        };
        return wrap(vec![logical], width);
    }
    out
}

fn render_token_segment(
    segment: &[Token],
    width: usize,
    chrome: Chrome,
    opts: &ParagraphOptions<'_>,
) -> Vec<Logical> {
    let indent = clamp_indent(opts.indent);
    let mut spans = Vec::new();
    if let Some(marker) = opts.marker {
        spans.extend(marker.iter().cloned());
    }
    spans.extend(inline_spans(
        segment,
        opts.base_style,
        chrome,
        false,
        opts.italic_prose,
    ));
    let has_content = spans.iter().any(|span| !span.content.trim().is_empty());
    if !has_content {
        return Vec::new();
    }
    let logical = Logical {
        indent,
        spans,
        literal: false,
        hangs: Some(clamp_indent(opts.hang)),
    };
    wrap(vec![logical], width)
}

fn split_token_breaks(tokens: &[Token]) -> Vec<Vec<Token>> {
    let mut segments: Vec<Vec<Token>> = vec![Vec::new()];
    for token in tokens {
        match token {
            Token::Break { .. } => segments.push(Vec::new()),
            Token::Link { url, children } => {
                let parts = split_token_breaks(children);
                push_nested_token(&mut segments, parts, url, |url, children| Token::Link {
                    url,
                    children,
                });
            }
            Token::Image { url, alt } => {
                let parts = split_token_breaks(alt);
                push_nested_token(&mut segments, parts, url, |url, alt| Token::Image {
                    url,
                    alt,
                });
            }
            _ => {
                if let Some(current) = segments.last_mut() {
                    current.push(token.clone());
                }
            }
        }
    }
    segments
}

fn push_nested_token(
    segments: &mut Vec<Vec<Token>>,
    parts: Vec<Vec<Token>>,
    url: &str,
    make: impl Fn(String, Vec<Token>) -> Token,
) {
    let last = parts.len().saturating_sub(1);
    for (index, children) in parts.into_iter().enumerate() {
        if index > 0 {
            segments.push(Vec::new());
        }
        let target = if index == last {
            url.to_owned()
        } else {
            String::new()
        };
        if children.is_empty() && target.is_empty() {
            continue;
        }
        if let Some(current) = segments.last_mut() {
            current.push(make(target, children));
        }
    }
}

fn join_parts(parts: Vec<Vec<Logical>>, separate: bool) -> Vec<Logical> {
    let mut out = Vec::new();
    let mut first = true;
    for lines in parts {
        if lines.is_empty() {
            continue;
        }
        if !first && separate {
            out.push(Logical {
                indent: 0,
                spans: Vec::new(),
                literal: false,
                hangs: None,
            });
        }
        out.extend(lines);
        first = false;
    }
    out
}

fn render_code(
    lang: &str,
    text: &str,
    width: usize,
    chrome: Chrome,
    ctx: RenderContext,
) -> Vec<Logical> {
    let source_lines = split_code_lines(text);
    let highlighted: Vec<Vec<Span<'static>>> =
        crate::highlight::lines(syntaxes(), lang, &source_lines)
            .into_iter()
            .enumerate()
            .map(|(index, styled)| match styled {
                Some(tokens) => styled_spans(&tokens, chrome),
                None => vec![Span::styled(source_lines[index].clone(), Style::new())],
            })
            .collect();

    let base = clamp_indent(ctx.indent);
    if width < 5 {
        let mut out = Vec::new();
        for spans in highlighted {
            if spans.is_empty() {
                out.push(Logical {
                    indent: 0,
                    spans: Vec::new(),
                    literal: false,
                    hangs: None,
                });
                continue;
            }
            out.extend(wrap(
                vec![Logical {
                    indent: base.min(width.saturating_sub(1)),
                    spans,
                    literal: true,
                    hangs: None,
                }],
                width,
            ));
        }
        return out;
    }

    let box_left = base.min(width.saturating_sub(5));
    let box_width = width.saturating_sub(box_left).max(2);
    let content_width = box_width.saturating_sub(4).max(1);
    let border_style = chrome.dim.add_modifier(Modifier::DIM);
    let border = |text: &str| Span::styled(text.to_owned(), border_style);

    let mut lines = Vec::new();

    let mut top = Vec::new();
    if let Some(spaces) = spaces_span(box_left) {
        top.push(spaces);
    }
    top.push(border("╭"));
    let inner = box_width.saturating_sub(2);
    let mut labeled = false;
    if !lang.is_empty() && inner >= 5 {
        let label = clip_spans(
            &[Span::styled(lang.to_owned(), chrome.dim)],
            inner.saturating_sub(4),
        );
        let label_width = spans_width(&label);
        let left = inner.saturating_sub(label_width + 3);
        if label_width > 0 && left >= 1 {
            top.push(border(&"─".repeat(left)));
            top.push(border(" "));
            top.extend(label);
            top.push(border(" "));
            top.push(border("─"));
            top.push(border("╮"));
            labeled = true;
        }
    }
    if !labeled {
        top.push(border(&"─".repeat(inner)));
        top.push(border("╮"));
    }
    lines.push(final_line(top));

    let mut outlined_row = |content: Vec<Span<'static>>| {
        let mut spans = Vec::new();
        if let Some(spaces) = spaces_span(box_left) {
            spans.push(spaces);
        }
        spans.push(border("│"));
        spans.push(Span::raw(" "));
        let content_width_drawn = spans_width(&content);
        spans.extend(content);
        let pad = content_width.saturating_sub(content_width_drawn);
        if pad > 0 {
            spans.push(Span::raw(" ".repeat(pad)));
        }
        spans.push(Span::raw(" "));
        spans.push(border("│"));
        lines.push(final_line(spans));
    };

    for spans in highlighted {
        if spans.is_empty() {
            outlined_row(Vec::new());
            continue;
        }
        for chunk in split_spans_by_cells(&spans, content_width) {
            outlined_row(chunk);
        }
    }

    let mut bottom = Vec::new();
    if let Some(spaces) = spaces_span(box_left) {
        bottom.push(spaces);
    }
    bottom.push(border(&format!(
        "╰{}╯",
        "─".repeat(box_width.saturating_sub(2))
    )));
    lines.push(final_line(bottom));
    lines
}

fn styled_spans(tokens: &[crate::highlight::Styled], chrome: Chrome) -> Vec<Span<'static>> {
    let mut spans = Vec::with_capacity(tokens.len());
    for token in tokens {
        // `Code::ALL` is in discriminant order, which a test in the SDK holds.
        let mut style = chrome.code[token.group as usize];
        if token.group.italic() {
            style = style.add_modifier(Modifier::ITALIC);
        }
        spans.push(Span::styled(token.text.clone(), style));
    }
    spans
}

fn render_quote(
    blocks: &[Block],
    width: usize,
    chrome: Chrome,
    ctx: RenderContext,
) -> Vec<Logical> {
    let width = width.max(1);
    let indent = clamp_indent(ctx.indent);
    let max_prefix = width.saturating_sub(1);
    let spine = max_prefix >= 1;
    let gap = max_prefix >= 2;
    let furniture = usize::from(spine) + usize::from(gap);
    let indent = indent.min(max_prefix - furniture);
    let inner_width = width - (indent + furniture);
    let inner = render_blocks(
        blocks,
        inner_width,
        chrome,
        RenderContext {
            indent: 0,
            italic_prose: true,
            right_margin: ctx.right_margin,
        },
    );
    let mut out = Vec::new();
    for line in inner {
        let mut spans = Vec::new();
        if let Some(spaces) = spaces_span(indent) {
            spans.push(spaces);
        }
        if spine {
            spans.push(Span::styled("│", chrome.faint));
        }
        if gap {
            spans.push(Span::raw(" "));
        }
        spans.extend(line.spans);
        out.push(Logical {
            indent: 0,
            spans,
            literal: line.literal,
            hangs: None,
        });
    }
    out
}

fn render_list(list: &ListBlock, width: usize, chrome: Chrome, ctx: RenderContext) -> Vec<Logical> {
    let base = clamp_indent(ctx.indent);
    let mut number = list.start.unwrap_or(1);
    let mut items_out = Vec::new();
    for item in &list.items {
        let marker = build_list_marker(list, item, number, chrome);
        number += 1;
        let marker_width = spans_width(&marker);
        let content_indent = clamp_indent(base + marker_width);
        let mut item_parts: Vec<Vec<Logical>> = Vec::new();
        let mut first_block = true;
        for block in item {
            match block {
                Block::Paragraph(tokens) => {
                    if first_block {
                        item_parts.push(render_paragraph(
                            tokens,
                            width,
                            chrome,
                            ParagraphOptions {
                                indent: base,
                                hang: content_indent,
                                base_style: Style::new(),
                                marker: Some(&marker),
                                italic_prose: ctx.italic_prose,
                            },
                        ));
                    } else {
                        item_parts.push(render_paragraph(
                            tokens,
                            width,
                            chrome,
                            ParagraphOptions {
                                indent: content_indent,
                                hang: content_indent,
                                base_style: Style::new(),
                                marker: None,
                                italic_prose: ctx.italic_prose,
                            },
                        ));
                    }
                }
                Block::Heading { level, tokens } if first_block => {
                    item_parts.push(render_paragraph(
                        tokens,
                        width,
                        chrome,
                        ParagraphOptions {
                            indent: base,
                            hang: content_indent,
                            base_style: style_of(*level, chrome),
                            marker: Some(&marker),
                            italic_prose: false,
                        },
                    ));
                }
                Block::List(nested) => {
                    let mut rendered = if first_block && !marker.is_empty() {
                        marker_lines(base, &marker, width)
                    } else {
                        Vec::new()
                    };
                    rendered.extend(render_list(
                        nested,
                        width,
                        chrome,
                        RenderContext {
                            indent: content_indent,
                            italic_prose: ctx.italic_prose,
                            right_margin: ctx.right_margin,
                        },
                    ));
                    item_parts.push(rendered);
                }
                other => {
                    let mut rendered = if first_block && !marker.is_empty() {
                        marker_lines(base, &marker, width)
                    } else {
                        Vec::new()
                    };
                    rendered.extend(render_blocks(
                        std::slice::from_ref(other),
                        width,
                        chrome,
                        RenderContext {
                            indent: content_indent,
                            italic_prose: ctx.italic_prose,
                            right_margin: ctx.right_margin,
                        },
                    ));
                    item_parts.push(rendered);
                }
            }
            first_block = false;
        }
        let mut item_lines = join_parts(item_parts, list.loose);
        if item_lines.is_empty() && !marker.is_empty() {
            item_lines = marker_lines(base, &marker, width);
        }
        items_out.push(item_lines);
    }
    join_parts(items_out, list.loose)
}

fn marker_lines(base: usize, marker: &[Span<'static>], width: usize) -> Vec<Logical> {
    let mut spans = Vec::new();
    if let Some(spaces) = spaces_span(base) {
        spans.push(spaces);
    }
    spans.extend(marker.iter().cloned());
    let trimmed = trim_spans_end(&spans);
    wrap(
        vec![Logical {
            indent: 0,
            spans: trimmed,
            literal: false,
            hangs: None,
        }],
        width,
    )
}

fn build_list_marker(
    list: &ListBlock,
    item: &[Block],
    number: u64,
    chrome: Chrome,
) -> Vec<Span<'static>> {
    let task = find_task_marker(item);
    let mut marker = Vec::new();
    if list.start.is_some() {
        append_styled(&mut marker, &format!("{number}. "), chrome.dim);
    }
    match task {
        Some(done) => {
            if done {
                marker.push(Span::styled("✓", chrome.accent));
            } else {
                marker.push(Span::styled("○", chrome.dim));
            }
            marker.push(Span::raw(" "));
        }
        None => {
            if list.start.is_none() {
                append_styled(&mut marker, "• ", chrome.dim);
            }
        }
    }
    marker
}

fn find_task_marker(item: &[Block]) -> Option<bool> {
    let Some(Block::Paragraph(tokens)) = item.first() else {
        return None;
    };
    tokens.iter().find_map(|token| match token {
        Token::TaskMarker(done) => Some(*done),
        _ => None,
    })
}

fn render_table(
    table: &TableBlock,
    width: usize,
    chrome: Chrome,
    ctx: RenderContext,
) -> Vec<Logical> {
    let width = width.max(1);
    let indent = clamp_indent(ctx.indent).min(width.saturating_sub(1));
    let mut rendered_rows = Vec::new();
    for row in &table.rows {
        let base_style = if row.header {
            Style::new().add_modifier(Modifier::BOLD)
        } else {
            Style::new()
        };
        let cells: Vec<Vec<Span<'static>>> = row
            .cells
            .iter()
            .map(|tokens| inline_spans(tokens, base_style, chrome, false, ctx.italic_prose))
            .collect();
        let empty = cells.iter().all(|cell| spans_width(cell) == 0);
        if empty {
            continue;
        }
        rendered_rows.push((row.header, cells));
    }
    if rendered_rows.is_empty() {
        return Vec::new();
    }
    let columns = table.col_count.max(
        rendered_rows
            .iter()
            .map(|(_, cells)| cells.len())
            .max()
            .unwrap_or(0),
    );
    if columns == 0 {
        return Vec::new();
    }
    for (_, cells) in &mut rendered_rows {
        while cells.len() < columns {
            cells.push(Vec::new());
        }
    }
    let available = width
        .saturating_sub(indent)
        .saturating_sub(ctx.right_margin);
    let min_grid = columns.saturating_mul(4).saturating_add(1);
    if available < min_grid {
        let gaps = columns.saturating_sub(1);
        let gap: usize = if available >= columns.saturating_add(2usize.saturating_mul(gaps)) {
            2
        } else if available >= columns.saturating_add(gaps) {
            1
        } else {
            0
        };
        if gap > 0 {
            let overhead = gap.saturating_mul(gaps);
            let widths = fit_table_widths(&rendered_rows, columns, available, overhead);
            return render_borderless_table(&rendered_rows, &widths, columns, gap, indent, table);
        }
        return render_stacked_table(&rendered_rows, available, indent);
    }
    let overhead = 3usize.saturating_mul(columns).saturating_add(1);
    let widths = fit_table_widths(&rendered_rows, columns, available, overhead);
    let segments: Vec<String> = widths.iter().map(|width| "─".repeat(width + 2)).collect();
    let top = format!("╭{}╮", segments.join("┬"));
    let mid = format!("├{}┤", segments.join("┼"));
    let bottom = format!("╰{}╯", segments.join("┴"));
    let border_style = chrome.faint;
    let rule_line = |text: &str| {
        let mut spans = Vec::new();
        if let Some(spaces) = spaces_span(indent) {
            spans.push(spaces);
        }
        spans.push(Span::styled(text.to_owned(), border_style));
        final_line(spans)
    };
    let mut out = vec![rule_line(&top)];
    for (header, cells) in &rendered_rows {
        let wrapped: Vec<Vec<Vec<Span<'static>>>> = cells
            .iter()
            .enumerate()
            .map(|(index, cell)| wrap_spans_to_cell(cell, widths[index]))
            .collect();
        let height = wrapped.iter().map(Vec::len).max().unwrap_or(1).max(1);
        for line_index in 0..height {
            let mut spans = Vec::new();
            if let Some(spaces) = spaces_span(indent) {
                spans.push(spaces);
            }
            for (index, &column_width) in widths.iter().enumerate().take(columns) {
                let cell_line = wrapped
                    .get(index)
                    .and_then(|lines| lines.get(line_index))
                    .cloned()
                    .unwrap_or_default();
                let cell_width = spans_width(&cell_line);
                let pad = column_width.saturating_sub(cell_width);
                let align = table.align.get(index).copied().unwrap_or(Alignment::None);
                let (pad_left, pad_right) = match align {
                    Alignment::Right => (pad, 0),
                    Alignment::Center => (pad / 2, pad - pad / 2),
                    _ => (0, pad),
                };
                spans.push(Span::styled("│", border_style));
                spans.push(Span::raw(" "));
                if pad_left > 0 {
                    spans.push(Span::raw(" ".repeat(pad_left)));
                }
                spans.extend(cell_line);
                if pad_right > 0 {
                    spans.push(Span::raw(" ".repeat(pad_right)));
                }
                spans.push(Span::raw(" "));
            }
            spans.push(Span::styled("│", border_style));
            out.push(final_line(spans));
        }
        if *header {
            out.push(rule_line(&mid));
        }
    }
    out.push(rule_line(&bottom));
    out
}

fn fit_table_widths(
    rendered_rows: &[(bool, Vec<Vec<Span<'static>>>)],
    columns: usize,
    available: usize,
    overhead: usize,
) -> Vec<usize> {
    let mut widths = vec![1usize; columns];
    for (_, cells) in rendered_rows {
        for (index, cell) in cells.iter().enumerate().take(columns) {
            widths[index] = widths[index].max(spans_width(cell).max(1));
        }
    }
    while widths.iter().sum::<usize>().saturating_add(overhead) > available {
        let mut wide: Option<usize> = None;
        let mut wide_val = 1usize;
        for (index, width) in widths.iter().enumerate() {
            if *width > wide_val {
                wide = Some(index);
                wide_val = *width;
            }
        }
        let Some(index) = wide else {
            break;
        };
        widths[index] -= 1;
    }
    let used = widths.iter().sum::<usize>().saturating_add(overhead);
    if let Some(last) = widths.last_mut() {
        *last += available.saturating_sub(used);
    }
    widths
}

fn render_borderless_table(
    rendered_rows: &[(bool, Vec<Vec<Span<'static>>>)],
    widths: &[usize],
    columns: usize,
    gap: usize,
    indent: usize,
    table: &TableBlock,
) -> Vec<Logical> {
    let mut out = Vec::new();
    for (_, cells) in rendered_rows {
        let wrapped: Vec<Vec<Vec<Span<'static>>>> = cells
            .iter()
            .enumerate()
            .take(columns)
            .map(|(index, cell)| wrap_spans_to_cell(cell, widths[index]))
            .collect();
        let height = wrapped.iter().map(Vec::len).max().unwrap_or(1).max(1);
        for line_index in 0..height {
            let mut spans = Vec::new();
            if let Some(spaces) = spaces_span(indent) {
                spans.push(spaces);
            }
            for (index, &column_width) in widths.iter().enumerate().take(columns) {
                if index > 0 && gap > 0 {
                    spans.push(Span::raw(" ".repeat(gap)));
                }
                let cell_line = wrapped
                    .get(index)
                    .and_then(|lines| lines.get(line_index))
                    .cloned()
                    .unwrap_or_default();
                let cell_width = spans_width(&cell_line);
                let pad = column_width.saturating_sub(cell_width);
                let align = table.align.get(index).copied().unwrap_or(Alignment::None);
                let (pad_left, pad_right) = match align {
                    Alignment::Right => (pad, 0),
                    Alignment::Center => (pad / 2, pad - pad / 2),
                    _ => (0, pad),
                };
                if pad_left > 0 {
                    spans.push(Span::raw(" ".repeat(pad_left)));
                }
                spans.extend(cell_line);
                if pad_right > 0 {
                    spans.push(Span::raw(" ".repeat(pad_right)));
                }
            }
            out.push(final_line(spans));
        }
    }
    out
}

fn render_stacked_table(
    rendered_rows: &[(bool, Vec<Vec<Span<'static>>>)],
    available: usize,
    indent: usize,
) -> Vec<Logical> {
    let mut out = Vec::new();
    let mut first_row = true;
    for (_, cells) in rendered_rows {
        let has_content = cells.iter().any(|cell| spans_width(cell) > 0);
        if !has_content {
            continue;
        }
        if !first_row {
            out.push(Logical {
                indent: 0,
                spans: Vec::new(),
                literal: false,
                hangs: None,
            });
        }
        for cell in cells {
            if spans_width(cell) == 0 {
                continue;
            }
            for cell_line in wrap_spans_to_cell(cell, available) {
                let mut spans = Vec::new();
                if let Some(spaces) = spaces_span(indent) {
                    spans.push(spaces);
                }
                spans.extend(cell_line);
                out.push(final_line(spans));
            }
        }
        first_row = false;
    }
    out
}

fn wrap_spans_to_cell(spans: &[Span<'static>], col_width: usize) -> Vec<Vec<Span<'static>>> {
    if spans.is_empty() {
        return vec![Vec::new()];
    }
    let logical = Logical {
        indent: 0,
        spans: spans.to_vec(),
        literal: false,
        hangs: Some(0),
    };
    let rows = wrap(vec![logical], col_width.max(1));
    rows.into_iter()
        .map(|row| trim_spans_start(&trim_spans_end(&row.spans)))
        .collect()
}

/// Shortcut keys in inline code carry their own semantic roles: special prompt
/// prefixes, and the caps of a key chord (with `+` and `/` left in prose).
fn shortcut_spans(
    code: &str,
    base: Style,
    chrome: Chrome,
    em: Modifier,
    underline: bool,
) -> Option<Vec<Span<'static>>> {
    let role = match code {
        "@" => "mention",
        "!" => "shell",
        _ => "",
    };
    if !role.is_empty() {
        let style = if role == "mention" {
            base.patch(chrome.mention)
        } else {
            base.patch(chrome.shell)
        };
        return Some(vec![Span::styled(
            code.to_owned(),
            decorate(style, em, underline, false),
        )]);
    }
    if !is_key_chord(code) {
        return None;
    }
    let mut spans = Vec::new();
    let mut word = String::new();
    let key_style = decorate(base.patch(chrome.key), em, underline, false);
    let prose_style = decorate(base.patch(chrome.prose), em, underline, false);
    for ch in code.chars() {
        if ch == '+' || ch == '/' {
            append_styled(&mut spans, &word, key_style);
            word.clear();
            append_styled(&mut spans, &ch.to_string(), prose_style);
        } else {
            word.push(ch);
        }
    }
    append_styled(&mut spans, &word, key_style);
    Some(spans)
}

fn is_key_chord(code: &str) -> bool {
    if !code.contains('+') && !code.contains('/') {
        return is_key_name(code);
    }
    let mut words = Vec::new();
    let mut word = String::new();
    let mut has_plus = false;
    for ch in code.chars() {
        if ch == '+' || ch == '/' {
            if word.trim().is_empty() {
                return false;
            }
            words.push(word.trim().to_owned());
            word.clear();
            has_plus |= ch == '+';
        } else {
            word.push(ch);
        }
    }
    if word.trim().is_empty() {
        return false;
    }
    words.push(word.trim().to_owned());
    let modifier = |word: &str| matches!(word, "Ctrl" | "Alt" | "Shift" | "Cmd" | "Option");
    let key = |word: &str| is_key_name(word) || word.chars().count() == 1;
    (has_plus
        && words.iter().any(|word| modifier(word))
        && words.iter().all(|word| modifier(word) || key(word)))
        || (!has_plus && words.iter().all(|word| is_key_name(word)))
}

fn is_key_name(word: &str) -> bool {
    matches!(
        word,
        "Enter"
            | "Esc"
            | "Tab"
            | "Space"
            | "Backspace"
            | "Delete"
            | "Insert"
            | "Up"
            | "Down"
            | "Left"
            | "Right"
            | "Home"
            | "End"
            | "PageUp"
            | "PageDown"
    ) || word
        .strip_prefix('F')
        .is_some_and(|n| n.parse::<u8>().is_ok_and(|n| (1..=12).contains(&n)))
}

/// `/help` spells a command with its arguments — a space and a bracketed
/// placeholder, `` `/resume [session-id]` `` — and the name is what is typed,
/// the placeholder what comes after it. Only a trailing bracket is a
/// placeholder, so `` `arr[0]` `` and `` `grep [a-z] out` `` stay whole.
fn usage(code: &str) -> Option<(&str, &str)> {
    let (name, args) = code.split_once(" [")?;
    let args = args.strip_suffix(']')?;
    (!name.is_empty() && !args.is_empty()).then_some((name, args))
}

/// The style a heading level is drawn in.
fn style_of(level: HeadingLevel, chrome: Chrome) -> Style {
    let base = match level {
        HeadingLevel::H1 | HeadingLevel::H3 | HeadingLevel::H5 => chrome.steer,
        HeadingLevel::H2 | HeadingLevel::H4 | HeadingLevel::H6 => chrome.heading,
    };
    let style = base.add_modifier(Modifier::BOLD);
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
#[cfg(test)]
fn highlight(code: &str, language: &str, chrome: Chrome) -> Vec<Vec<Span<'static>>> {
    let source: Vec<String> = code.lines().map(str::to_owned).collect();
    crate::highlight::lines(syntaxes(), language, &source)
        .into_iter()
        .enumerate()
        .map(|(index, styled)| match styled {
            Some(tokens) => styled_spans(&tokens, chrome),
            None => vec![Span::styled(source[index].clone(), Style::new())],
        })
        .collect()
}

fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    // Highlighted a line at a time, so the set is the one without newlines: a set
    // built for whole newline-terminated files lets a newline-delimited scope, a
    // line comment most of all, carry into the lines after the one that opened it.
    // `two-face` adds the grammars syntect's defaults leave out, TypeScript among
    // them, under the same pure-Rust regex engine.
    SET.get_or_init(two_face::syntax::extra_no_newlines)
}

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
    use ratatui::style::Color;
    use servo_agent_sdk::palette::Role;

    /// One palette for every test: what a line says does not depend on the
    /// terminal it will be said on, and a test that checks a hue checks the hue
    /// a dark 24-bit terminal gets.
    fn palette() -> &'static servo_agent_sdk::palette::Palette {
        static ONCE: OnceLock<servo_agent_sdk::palette::Palette> = OnceLock::new();
        ONCE.get_or_init(|| {
            servo_agent_sdk::palette::Palette::new(
                servo_agent_sdk::palette::Theme::dark(),
                true,
                false,
            )
        })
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
    /// own violet-pink and italic, a string is red. A regression to a bundled
    /// theme fails this on the first token.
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

    /// A snippet's hues are the active theme's: a keyword in the light
    /// high-contrast theme is that theme's keyword tone, in the same highlighter's
    /// classification as the dark one, and on a terminal with sixteen colours it is
    /// the slot the keyword belongs to.
    #[test]
    fn a_snippet_is_drawn_in_the_tones_of_the_theme() {
        let keyword = |palette: servo_agent_sdk::palette::Palette| {
            let lines = highlight("let s = 1;", "rust", Chrome::new(&palette));
            lines[0]
                .iter()
                .find(|span| span.content.contains("let"))
                .expect("the keyword is on the line")
                .style
        };
        let theme =
            |name: &str| servo_agent_sdk::palette::Theme::builtin(name).expect("a built-in");
        let exact = keyword(servo_agent_sdk::palette::Palette::new(
            theme("light-high-contrast"),
            true,
            false,
        ));
        assert_eq!(exact.fg, Some(Color::Rgb(0xa2, 0x06, 0x7e)));
        assert!(exact.add_modifier.contains(Modifier::ITALIC));
        let slots = keyword(servo_agent_sdk::palette::Palette::new(
            theme("dark"),
            false,
            false,
        ));
        assert_eq!(
            slots.fg,
            Some(Color::Magenta),
            "a slot, not a guess at a tone"
        );
        let ansi = keyword(servo_agent_sdk::palette::Palette::new(
            theme("ansi"),
            true,
            false,
        ));
        assert_eq!(
            ansi.fg,
            Some(Color::Magenta),
            "ansi never asks for an exact tone"
        );
    }

    /// A frame with no colour keeps the scheme's attributes, because an italic
    /// keyword is still a keyword when the hue is gone.
    #[test]
    fn a_block_in_a_frame_without_colour_keeps_the_attributes() {
        let plain = Chrome::new(&servo_agent_sdk::palette::Palette::new(
            servo_agent_sdk::palette::Theme::dark(),
            false,
            true,
        ));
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
        let paper = Chrome::new(&servo_agent_sdk::palette::Palette::new(
            servo_agent_sdk::palette::Theme::builtin("light").expect("a built-in"),
            true,
            false,
        ));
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
        assert_eq!(
            text(&render("```\na  b\n```\n", 10)),
            ["╭────────╮", "│ a  b   │", "╰────────╯"]
        );
    }

    /// A hard break is a line break inside one block, so the line it starts is
    /// drawn where the one before it was: a quoted line's break does not leave
    /// the quote, and an item's continuation stays under its text.
    #[test]
    fn a_hard_break_keeps_the_line_it_breaks_out_of() {
        assert_eq!(
            text(&render("> first  \n> second", 80)),
            ["│ first", "│ second"]
        );
        assert_eq!(
            text(&render("- a\n  - one  \n  two", 80)),
            ["• a", "  • one", "    two"]
        );
    }

    /// Code is cells, not words: a run of spaces in it is the text, so a wrap
    /// neither drops one nor turns one into a gap, and the rows after the first
    /// keep the block's margin -- the indent is the line's, not its text's.
    #[test]
    fn a_fenced_block_wraps_its_cells_and_keeps_its_margin() {
        assert_eq!(
            text(&render("```\nabcdefghij\n```\n", 10)),
            ["╭────────╮", "│ abcdef │", "│ ghij   │", "╰────────╯"]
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
        let said: String = rows.join("\n");
        assert_eq!(
            said, "a  b",
            "a box too narrow to draw is plain code: {rows:?}"
        );
    }

    /// A fenced block is drawn as an outlined box whose language sits in the
    /// top border at the right, interrupting it, and whose border is half the
    /// prompt field's opacity: the field's dim role taken down with DIM.
    #[test]
    fn a_fenced_block_is_outlined_with_its_language_in_the_top_border() {
        let lines = render("```rust\nfn main() {}\n```\n", 30);
        let rows = text(&lines);
        assert_eq!(rows[0], format!("╭{} rust ─╮", "─".repeat(21)), "{rows:?}");
        assert_eq!(rows.last().unwrap(), &format!("╰{}╯", "─".repeat(28)));
        let border = span_of(&lines, "╭");
        assert_eq!(border.style.fg, hue(Role::Dim));
        assert!(
            border.style.add_modifier.contains(Modifier::DIM),
            "the outline is dimmer than the prompt field"
        );
        let label = span_of(&lines, "rust");
        assert_eq!(label.style.fg, hue(Role::Dim));
        assert!(!label.style.add_modifier.contains(Modifier::DIM));

        // A label longer than the room left in the border is clipped, and one
        // that would leave no dash on the left is dropped rather than crowding
        // the corner.
        let clipped = text(&render("```javascript\nx\n```\n", 10));
        assert_eq!(clipped[0], "╭─ java ─╮", "{clipped:?}");
        let too_narrow = text(&render("```rust\nx\n```\n", 5));
        assert_eq!(too_narrow[0], "╭───╮", "{too_narrow:?}");
    }

    /// An empty fenced block still has an outline; it has no rows between the
    /// top and bottom rules.
    #[test]
    fn an_empty_fenced_block_is_only_its_outline() {
        assert_eq!(
            text(&render("```\n```\n", 10)),
            ["╭────────╮", "╰────────╯"]
        );
    }

    /// Task items show a checkmark when done and a hollow circle when not, in
    /// place of the bullet.
    #[test]
    fn a_task_list_uses_check_and_circle_glyphs() {
        let lines = render("- [x] done\n- [ ] todo\n", 80);
        assert_eq!(text(&lines), ["✓ done", "○ todo"]);
        assert_eq!(span_of(&lines, "✓").style.fg, hue(Role::Accent));
        assert_eq!(span_of(&lines, "○").style.fg, hue(Role::Dim));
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
        let lines = text(&render("| a | b |\n| - | - |\n| 1 | two |\n", 11));
        assert_eq!(
            lines,
            [
                "╭───┬─────╮",
                "│ a │ b   │",
                "├───┼─────┤",
                "│ 1 │ two │",
                "╰───┴─────╯",
            ]
        );
    }

    /// A table spans the width it is given, its last column taking what the
    /// cells do not need, and a right margin keeps its frame off the edge while
    /// leaving prose's room alone.
    #[test]
    fn a_table_fills_the_width_it_is_given_and_honours_a_right_margin() {
        let rows = text(&render("| a | b |\n| - | - |\n| 1 | two |\n", 20));
        assert_eq!(
            rows,
            [
                "╭───┬──────────────╮",
                "│ a │ b            │",
                "├───┼──────────────┤",
                "│ 1 │ two          │",
                "╰───┴──────────────╯",
            ],
            "{rows:?}"
        );
        assert!(rows.iter().all(|row| display_width(row) == 20));
        let rows = text(&render_with_margin(
            "| a | b |\n| - | - |\n| 1 | two |\n",
            20,
            chrome(),
            3,
        ));
        assert_eq!(
            rows,
            [
                "╭───┬───────────╮",
                "│ a │ b         │",
                "├───┼───────────┤",
                "│ 1 │ two       │",
                "╰───┴───────────╯",
            ],
            "{rows:?}"
        );
        assert!(rows.iter().all(|row| display_width(row) == 17));
        let prose = text(&render_with_margin(&"x".repeat(20), 20, chrome(), 3));
        assert_eq!(display_width(&prose[0]), 20);
    }

    /// A tight nested list breaks where each item starts and indents the first
    /// row of one, so a child reads under its parent rather than beside it.
    #[test]
    fn a_tight_nested_list_indents_its_children() {
        let lines = text(&render("- parent\n  - child\n", 80));
        assert_eq!(lines, ["• parent", "  • child"]);
    }

    /// A quote is not a paragraph: its spine is drawn at the indent its depth
    /// sets, and nested quotes add a spine of their own.
    #[test]
    fn a_quote_is_indented_by_its_depth() {
        let lines = text(&render("plain\n\n> quoted\n>\n> > nested\n", 80));
        assert_eq!(lines, ["plain", "", "│ quoted", "│", "│ │ nested"]);
    }

    /// A quote's spine is the faint rule, and only its prose turns italic: code
    /// and metadata inside it keep their own faces.
    #[test]
    fn a_quote_sets_its_prose_in_italic_and_leaves_the_rest_alone() {
        let lines = render("> prose and `code` and [a link](https://x)\n", 80);
        let spine = span_of(&lines, "│");
        assert_eq!(spine.style.fg, hue(Role::Faint));
        assert!(!spine.style.add_modifier.contains(Modifier::ITALIC));
        let prose = span_of(&lines, "prose");
        assert_eq!(prose.style.fg, None);
        assert!(prose.style.add_modifier.contains(Modifier::ITALIC));
        let code = span_of(&lines, "code");
        assert_eq!(code.style.fg, hue(Role::Accent));
        assert!(!code.style.add_modifier.contains(Modifier::ITALIC));
        let target = span_of(&lines, "(https://x)");
        assert_eq!(target.style.fg, hue(Role::Dim));
        assert!(!target.style.add_modifier.contains(Modifier::ITALIC));
    }

    /// A blank line inside a fenced block is one of its lines, not spacing.
    #[test]
    fn a_blank_line_is_kept_inside_a_code_block() {
        let lines = text(&render("```\na\n\nb\n```\n", 10));
        assert_eq!(
            lines,
            [
                "╭────────╮",
                "│ a      │",
                "│        │",
                "│ b      │",
                "╰────────╯"
            ]
        );
    }

    /// The span that says `needle`, with the style it carries the first time.
    fn span_of<'a>(lines: &'a [Line<'static>], needle: &str) -> &'a Span<'static> {
        lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content == needle)
            .unwrap_or_else(|| {
                let said: Vec<&str> = lines
                    .iter()
                    .flat_map(|line| line.spans.iter())
                    .map(|span| span.content.as_ref())
                    .collect();
                panic!("no span saying {needle:?} in {said:?}")
            })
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
            "# title\n\n## section\n\n- one\n\n> quoted\n\nsee [the spec](spec/index.md) and `x`\n",
            80,
        );
        assert_eq!(span_of(&lines, "title").style.fg, hue(Role::Steer));
        assert_eq!(span_of(&lines, "section").style.fg, hue(Role::Heading));
        assert_eq!(span_of(&lines, "•").style.fg, hue(Role::Dim));
        assert_eq!(span_of(&lines, "x").style.fg, hue(Role::Accent));
        assert_eq!(
            span_of(&lines, "(spec/index.md)").style.fg,
            hue(Role::Dim),
            "a link's target is metadata"
        );
        let quoted = span_of(&lines, "quoted").style;
        assert_eq!(quoted.fg, None, "quoted prose draws in the terminal's ink");
        assert!(
            quoted.add_modifier.contains(Modifier::ITALIC),
            "quoted prose is set in italic"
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
        let code = text(&render("text\n\n    a  b\n", 10));
        assert_eq!(
            code,
            ["text", "", "╭────────╮", "│ a  b   │", "╰────────╯"],
            "the indented block is drawn as a code box"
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
        assert_eq!(said, "see a chart (chart.png) here");
        assert_eq!(
            span_of(&lines, "(chart.png)").style.fg,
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

    /// Headings alternate blue and green down the levels, and none carries a
    /// hash on the page: the colour and weight are the hierarchy.
    #[test]
    fn heading_levels_alternate_blue_and_green_without_hashes() {
        let lines = render("# One\n\n## Two\n\n### Three\n\n#### Four\n", 80);
        assert_eq!(text(&lines), ["One", "", "Two", "", "Three", "", "Four"]);
        for (title, role) in [
            ("One", Role::Steer),
            ("Two", Role::Heading),
            ("Three", Role::Steer),
            ("Four", Role::Heading),
        ] {
            assert_eq!(span_of(&lines, title).style.fg, hue(role), "{title}");
        }
    }

    /// A table can say it has no headers: GFM wants a header row, so the row is
    /// written as empty cells, and drawing it would leave a row of gaps above a
    /// table that is all body.
    #[test]
    fn a_table_with_an_empty_header_draws_no_header_row() {
        let lines = render("| | |\n| - | - |\n| `/help` | say what |\n", 20);
        let said = text(&lines);
        assert_eq!(
            said,
            [
                "╭───────┬──────────╮",
                "│ /help │ say what │",
                "╰───────┴──────────╯",
            ],
            "{said:?}"
        );
    }

    /// A table is a rounded grid whose header row is bold and whose body rows
    /// are not.
    #[test]
    fn a_table_aligns_its_columns_and_bolds_the_header() {
        let lines = render("| name | cost |\n| - | - |\n| a | two |\n", 15);
        assert_eq!(
            text(&lines),
            [
                "╭──────┬──────╮",
                "│ name │ cost │",
                "├──────┼──────┤",
                "│ a    │ two  │",
                "╰──────┴──────╯",
            ]
        );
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

    /// Formatting nest inside a table cell as it does in a paragraph: a bold
    /// code span keeps its weight and hue, and a code span used as link text keeps
    /// the underline as well as its hue.
    #[test]
    fn nested_formatting_survives_in_table_cells() {
        let lines = render(
            "| **`name`** | **[link](u)** | [`code`](u) |\n| - | - | - |\n| **`body`** | **<b>tag</b>** | ~~gone~~ |\n",
            80,
        );
        let header_code = span_of(&lines, "name");
        assert_eq!(header_code.style.fg, Some(Color::Rgb(0x49, 0xc0, 0xb6)));
        assert!(header_code.style.add_modifier.contains(Modifier::BOLD));
        let header_link = span_of(&lines, "link");
        assert!(header_link.style.add_modifier.contains(Modifier::BOLD));
        assert!(
            header_link
                .style
                .add_modifier
                .contains(Modifier::UNDERLINED)
        );
        let link_code = span_of(&lines, "code");
        assert_eq!(link_code.style.fg, Some(Color::Rgb(0x49, 0xc0, 0xb6)));
        assert!(link_code.style.add_modifier.contains(Modifier::UNDERLINED));
        let body_code = span_of(&lines, "body");
        assert_eq!(body_code.style.fg, Some(Color::Rgb(0x49, 0xc0, 0xb6)));
        assert!(body_code.style.add_modifier.contains(Modifier::BOLD));
        let tag = span_of(&lines, "<b>");
        assert!(tag.style.add_modifier.contains(Modifier::BOLD));
        let gone = span_of(&lines, "gone");
        assert!(gone.style.add_modifier.contains(Modifier::CROSSED_OUT));
    }

    /// A hard break inside bold text keeps the bold on the line it breaks to, and
    /// inline HTML nested in emphasis keeps its emphasis.
    #[test]
    fn nested_formatting_survives_a_hard_break_and_inline_html() {
        let lines = render("**bold\\\nnext**\n\n**<b>tag</b>**", 80);
        assert_eq!(text(&lines), ["bold", "next", "", "<b>tag</b>"]);
        assert!(
            span_of(&lines, "next")
                .style
                .add_modifier
                .contains(Modifier::BOLD)
        );
        let tag = span_of(&lines, "<b>");
        assert!(tag.style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(tag.style.fg, hue(Role::Dim));
    }

    /// Column alignment pads each cell on the side its rule asks for.
    #[test]
    fn a_table_honours_left_center_and_right_alignment() {
        let lines = render(
            "| left | center | right |\n| :--- | :---: | ---: |\n| a | b | c |\n",
            25,
        );
        assert_eq!(
            text(&lines),
            [
                "╭──────┬────────┬───────╮",
                "│ left │ center │ right │",
                "├──────┼────────┼───────┤",
                "│ a    │   b    │     c │",
                "╰──────┴────────┴───────╯",
            ]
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
            19,
        );
        assert_eq!(
            text(&lines),
            [
                "╭──────┬──────┬───╮",
                "│ a    │ b    │ c │",
                "├──────┼──────┼───┤",
                "│ aaaa │ b    │ c │",
                "│ a    │ bbbb │ c │",
                "╰──────┴──────┴───╯",
            ]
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
        assert_eq!(
            text(&lines),
            [
                "╭─────────┬──────────────────╮",
                "│ command │ description      │",
                "├─────────┼──────────────────┤",
                "│ /new    │ Start a new      │",
                "│         │ session          │",
                "│ /resume │ Resume a         │",
                "│         │ session, the     │",
                "│         │ list of which is │",
                "│         │ drawn beside it  │",
                "╰─────────┴──────────────────╯",
            ]
        );
    }

    /// A table wider than the terminal shrinks its widest columns until the
    /// grid fits, then wraps each cell in its own column so the rows stay within
    /// the margin.
    #[test]
    fn a_table_column_past_the_edge_wraps_at_the_margin() {
        let table = "| command | description |\n| - | - |\n| `/a-command-with-a-long-name` | Start a session |\n";
        let rows = text(&render(table, 30));
        assert_eq!(
            rows,
            [
                "╭─────────────┬──────────────╮",
                "│ command     │ description  │",
                "├─────────────┼──────────────┤",
                "│ /a-command- │ Start a      │",
                "│ with-a-long │ session      │",
                "│ -name       │              │",
                "╰─────────────┴──────────────╯",
            ],
            "{rows:?}"
        );
        let rows = text(&render(table, 40));
        assert_eq!(
            rows,
            [
                "╭────────────────────┬─────────────────╮",
                "│ command            │ description     │",
                "├────────────────────┼─────────────────┤",
                "│ /a-command-with-a- │ Start a session │",
                "│ long-name          │                 │",
                "╰────────────────────┴─────────────────╯",
            ],
            "{rows:?}"
        );
    }
    /// Combining marks have no display width, so a cell wrap keeps one with the
    /// character it modifies rather than moving it to a row of its own.
    #[test]
    fn a_combining_mark_stays_with_its_base_character_when_code_wraps() {
        let rows = text(&render("```\nabcdef\u{0301}\n```\n", 10));
        assert_eq!(
            rows,
            ["╭────────╮", "│ abcdef\u{0301} │", "╰────────╯"],
            "{rows:?}"
        );
    }

    /// Quote italics belong to prose by role, not to whatever happened to have no
    /// foreground colour: a no-colour frame still leaves code, HTML and
    /// placeholders upright like a coloured one does.
    #[test]
    fn a_quote_keeps_code_html_and_placeholders_out_of_italics_without_colour() {
        let plain = Chrome::new(&servo_agent_sdk::palette::Palette::new(
            servo_agent_sdk::palette::Theme::dark(),
            false,
            true,
        ));
        let lines = super::render(
            "> prose and `code` and <b>tag</b> and `/run [arg]`\n",
            80,
            plain,
        );
        let style_of = |needle: &str| {
            lines
                .iter()
                .flat_map(|line| line.spans.iter())
                .find(|span| span.content.contains(needle))
                .unwrap_or_else(|| panic!("no span containing {needle:?}"))
                .style
        };
        assert!(style_of("prose").add_modifier.contains(Modifier::ITALIC));
        for needle in ["code", "<b>", "/run", "[arg]"] {
            assert!(
                !style_of(needle).add_modifier.contains(Modifier::ITALIC),
                "{needle:?} keeps its role face without colour"
            );
        }
    }

    /// A hard break inside a link label or image alt split its container rather
    /// than turning into a space, and the target still follows the last line.
    #[test]
    fn a_hard_break_inside_a_link_or_image_keeps_both_lines() {
        let lines = render("[first\\\nsecond](https://x)", 80);
        assert_eq!(text(&lines), ["first", "second (https://x)"]);
        assert!(
            span_of(&lines, "first")
                .style
                .add_modifier
                .contains(Modifier::UNDERLINED)
        );
        assert!(
            span_of(&lines, "second")
                .style
                .add_modifier
                .contains(Modifier::UNDERLINED)
        );
        assert_eq!(span_of(&lines, "(https://x)").style.fg, hue(Role::Dim));

        let alt = render("![first\\\nsecond](chart.png)", 80);
        assert_eq!(text(&alt), ["first", "second (chart.png)"]);
    }

    /// A quote at a margin too narrow for its indent and two-cell spine collapses
    /// its furniture until the prose still has a cell to sit in.
    #[test]
    fn a_quote_collapses_its_furniture_when_the_margin_is_too_narrow() {
        let rows = text(&render("> > nested", 4));
        assert_eq!(
            rows,
            ["│ │n", "│ │e", "│ │s", "│ │t", "│ │e", "│ │d"],
            "{rows:?}"
        );
        for row in &rows {
            assert!(
                display_width(row) <= 4,
                "no row is drawn past its width: {row:?}"
            );
        }
        let list_quote = text(&render("- > quoted", 4));
        for row in &list_quote {
            assert!(
                display_width(row) <= 4,
                "no row is drawn past its width: {row:?}"
            );
        }
    }

    /// A list item whose first block is not a paragraph still says it is an item:
    /// a heading takes the marker inline, and a structural block follows a marker
    /// row of its own.
    #[test]
    fn a_list_item_starting_with_a_non_paragraph_keeps_its_marker() {
        assert_eq!(text(&render("1. # First", 80)), ["1. First"]);
        assert_eq!(
            text(&render("- > quoted", 80)),
            ["•", "  │ quoted"],
            "a quote starts on the row after the marker"
        );
        let code = text(&render("- ```\n  let x = 1;\n  ```", 30));
        assert_eq!(code[0], "•");
        assert!(code[1].starts_with("  ╭"), "{code:?}");
        assert!(
            code.iter().any(|row| row.contains("let x = 1;")),
            "{code:?}"
        );
        assert_eq!(text(&render("- - child", 80)), ["•", "  • child"]);
    }

    /// A table whose border grid cannot fit its minimum width falls back to a
    /// borderless layout, and to stacked cells when even that cannot fit.
    #[test]
    fn a_table_too_narrow_for_borders_falls_back_without_clipping() {
        let lines = render("| a | b |\n| - | - |\n| 1 | two |\n", 8);
        assert_eq!(text(&lines), ["a  b", "1  two"]);
        for line in &lines {
            let row: String = line
                .spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect();
            assert!(
                display_width(&row) <= 8,
                "no row is drawn past its width: {row:?}"
            );
        }

        let stacked = render(
            "| a | b | c | d |\n| - | - | - | - |\n| 1 | 2 | 3 | 4 |\n",
            5,
        );
        let rows = text(&stacked);
        assert_eq!(
            rows,
            ["a", "b", "c", "d", "", "1", "2", "3", "4"],
            "{rows:?}"
        );
        for line in &stacked {
            let row: String = line
                .spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect();
            assert!(
                display_width(&row) <= 5,
                "no row is drawn past its width: {row:?}"
            );
        }
    }

    /// Inline code in the shortcut list reads as what each gesture is: `@` is a
    /// mention, `!` a shell command, `/` the accent, and a key chord is green with
    /// its `+` and `/` left in the prose ink.
    #[test]
    fn shortcut_keys_are_coloured_by_what_they_do() {
        let lines = render(
            "`@` mentions, `!` shell, `/` commands, `Ctrl+E` edit, `Up / Down` move",
            120,
        );
        let style_of = |text: &str| {
            lines
                .iter()
                .flat_map(|line| line.spans.iter())
                .find(|span| span.content == text)
                .unwrap_or_else(|| panic!("no span {text:?}: {lines:#?}"))
                .style
        };
        let chrome = chrome();
        assert_eq!(style_of("@").fg, chrome.mention.fg);
        assert_eq!(style_of("!").fg, chrome.shell.fg);
        assert_eq!(style_of("/").fg, chrome.accent.fg);
        assert_eq!(style_of("Ctrl").fg, chrome.key.fg);
        assert_eq!(style_of("E").fg, chrome.key.fg);
        assert_eq!(style_of("+").fg, chrome.prose.fg);
        assert_eq!(style_of("Up").fg, chrome.key.fg);
        assert_eq!(style_of("Down").fg, chrome.key.fg);
    }
}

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

use std::borrow::Cow;
use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::sync::OnceLock;

use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, CowStr, Event, HeadingLevel, Options, Parser, Tag,
    TagEnd,
};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use servo_agent_plugin_sdk::Rgb;
use syntect::parsing::SyntaxSet;

use crate::diagram::Part;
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
    pub shell: Style,
    pub warn: Style,
    pub agent: Style,
    pub alert: Style,
    pub workflow: Style,
    /// The hue of each token group of a snippet, in the order of `Code::ALL`.
    /// The theme decides them, so a frame with no colour has none, and a snippet
    /// keeps its shapes and drops its hues.
    pub code: [Style; 14],
    /// Lay code out without reading its syntax. The rows are the same ones,
    /// which is what lets a transcript be measured without paying for the
    /// colours of rows nobody is looking at.
    pub unhighlighted: bool,
    /// Mark the language over a snippet with which snippet it is, for a click on it. Who
    /// draws the rows takes the mark off with [`take_tag`].
    pub tags_code: bool,
}

impl Chrome {
    pub(crate) fn new(palette: &servo_agent_plugin_sdk::palette::Palette) -> Self {
        use servo_agent_plugin_sdk::palette::{Code, Role};
        Self {
            dim: palette.style(Role::Dim),
            faint: palette.style(Role::Faint),
            accent: palette.style(Role::Accent),
            heading: palette.style(Role::Heading),
            steer: palette.style(Role::Steer),
            prose: palette.style(Role::Prose),
            key: palette.style(Role::Key),
            shell: palette.style(Role::Shell),
            warn: palette.style(Role::Warn),
            agent: palette.style(Role::Agent),
            alert: palette.style(Role::Alert),
            workflow: palette.style(Role::Workflow),
            code: Code::ALL.map(|group| palette.code_style(group)),
            unhighlighted: false,
            tags_code: false,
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
            shell: Style::new(),
            warn: Style::new(),
            agent: Style::new(),
            alert: Style::new(),
            workflow: Style::new(),
            code: [Style::new(); 14],
            unhighlighted: self.unhighlighted,
            tags_code: false,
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
#[cfg(test)]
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
    render_chunk(text, width, chrome, base, right_margin)
}

/// `text` with each line break kept, as GitHub does in a comment. Otherwise a single one only
/// parts two words.
pub(crate) fn with_line_breaks(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut fence: Option<(char, usize)> = None;
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        kept.push_str(line);
        let Some(next) = lines.peek() else { break };
        let trimmed = line.trim();
        let mark = trimmed.chars().next().filter(|it| matches!(it, '`' | '~'));
        let count = mark.map_or(0, |mark| {
            trimmed.chars().take_while(|it| *it == mark).count()
        });
        let was_open = fence.is_some();
        match (fence, mark) {
            (Some((open, least)), Some(mark))
                if mark == open && count >= least && trimmed.chars().count() == count =>
            {
                fence = None;
            }
            (None, Some(mark)) if count >= 3 => fence = Some((mark, count)),
            _ => {}
        }
        let is_code = was_open || fence.is_some();
        if !is_code && !trimmed.is_empty() && !trimmed.starts_with('|') && !next.trim().is_empty() {
            kept.push_str("  ");
        }
        kept.push('\n');
    }
    kept
}

fn render_chunk(
    text: &str,
    width: usize,
    chrome: Chrome,
    base: Style,
    right_margin: usize,
) -> Vec<Line<'static>> {
    let width = width.max(1);
    let mut cur = Cursor::new(text);
    let blocks = normalize_blocks(parse_blocks(&mut cur));
    let logicals = render_blocks(&blocks, width, chrome, RenderContext::top(right_margin));
    logicals
        .into_iter()
        .map(|line| to_line(line, base))
        .collect()
}

fn to_line(line: Logical, base: Style) -> Line<'static> {
    let mut spans = line.spans;
    for span in &mut spans {
        span.style = base.patch(span.style);
    }
    Line::from(spans)
}

enum Block {
    Paragraph(Vec<Token>),
    Heading {
        level: HeadingLevel,
        tokens: Vec<Token>,
    },
    Quote(Vec<Block>),
    /// A quote that says what it is for, as in `> [!NOTE]`.
    Alert {
        kind: BlockQuoteKind,
        blocks: Vec<Block>,
    },
    List(ListBlock),
    Code {
        lang: String,
        text: String,
        /// Whether the text ran out before the fence closed.
        open: bool,
    },
    Table(TableBlock),
    Footnote {
        label: String,
        blocks: Vec<Block>,
    },
    Html(String),
    Rule,
}

struct ListBlock {
    start: Option<u64>,
    /// Whether its items stand apart. `None` when no item has text of its own, which is
    /// what tells.
    loose: Option<bool>,
    items: Vec<Vec<Block>>,
}

struct TableBlock {
    align: Vec<Alignment>,
    col_count: usize,
    rows: Vec<TableRow>,
}

/// A row's cells as they are drawn, and whether it is the heading.
type TableCells = (bool, Vec<Vec<Span<'static>>>);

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
    Footnote { label: String, em: Modifier },
    Link { url: String, children: Vec<Token> },
    Image { url: String, alt: Vec<Token> },
    Break { em: Modifier },
}

struct Cursor<'a> {
    events: VecDeque<Event<'a>>,
    /// Whether the text stops inside a code fence, as a reply still arriving does.
    stops_in_a_fence: bool,
    /// Where each block that is in no other one is.
    ranges: Vec<Range<usize>>,
    /// Where the items of the last of those start, when it is a list.
    items: Vec<usize>,
    /// Whether the text defines a link or a footnote, which text far from it can use.
    defines: bool,
}

impl<'a> Cursor<'a> {
    fn new(text: &'a str) -> Self {
        let options = Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_TABLES
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_FOOTNOTES
            | Options::ENABLE_GFM;
        let end = text.trim_end().len();
        let mut stops_in_a_fence = false;
        let (mut ranges, mut items) = (Vec::new(), Vec::new());
        let mut depth = 0_usize;
        let parser = Parser::new_ext(text, options);
        let mut defines = parser.reference_definitions().iter().next().is_some();
        let events = parser.into_offset_iter().map(|(event, range)| {
            match &event {
                Event::End(_) => depth = depth.saturating_sub(1),
                Event::Start(_) | Event::Rule if depth == 0 => {
                    ranges.push(range.clone());
                    items.clear();
                }
                Event::Start(Tag::Item) if depth == 1 => items.push(range.start),
                _ => {}
            }
            if let Event::Start(tag) = &event {
                depth += 1;
                defines |= matches!(tag, Tag::FootnoteDefinition(_));
            }
            if matches!(
                event,
                Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(_)))
            ) {
                stops_in_a_fence = range.end >= end && !closes_its_fence(&text[range]);
            }
            event
        });
        let events = bounded(events).map(shown).collect();
        Self {
            events,
            stops_in_a_fence,
            ranges,
            items,
            defines,
        }
    }

    fn peek(&self) -> Option<&Event<'a>> {
        self.events.front()
    }

    fn next(&mut self) -> Option<Event<'a>> {
        self.events.pop_front()
    }
}

/// How many quotes, lists and marks can be inside one another. What nests deeper is
/// read as part of the last one that does, which is far past what a row can show.
const MAX_DEPTH: usize = 32;

/// `events` without the containers past `MAX_DEPTH`, so that nothing that walks the
/// blocks goes deeper than that.
fn bounded<'a>(events: impl Iterator<Item = Event<'a>>) -> impl Iterator<Item = Event<'a>> {
    // Whether each open container is passed on.
    let mut open: Vec<bool> = Vec::new();
    let mut depth = 0_usize;
    events.filter(move |event| match event {
        Event::Start(tag) => {
            let nests = matches!(
                tag,
                Tag::BlockQuote(_)
                    | Tag::List(_)
                    | Tag::Emphasis
                    | Tag::Strong
                    | Tag::Strikethrough
                    | Tag::Link { .. }
                    | Tag::Image { .. }
                    | Tag::FootnoteDefinition(_)
            );
            let kept = match tag {
                // An item goes with its list.
                Tag::Item => open.last().copied().unwrap_or(true),
                _ => !nests || depth < MAX_DEPTH,
            };
            depth += usize::from(nests);
            open.push(kept);
            kept
        }
        Event::End(end) => {
            let nests = matches!(
                end,
                TagEnd::BlockQuote(_)
                    | TagEnd::List(_)
                    | TagEnd::Emphasis
                    | TagEnd::Strong
                    | TagEnd::Strikethrough
                    | TagEnd::Link
                    | TagEnd::Image
                    | TagEnd::FootnoteDefinition
            );
            depth = depth.saturating_sub(usize::from(nests));
            open.pop().unwrap_or(true)
        }
        _ => true,
    })
}

/// `event` with its words as they may be drawn. The parser turns a character
/// reference into the character it names, after the text was cleaned.
fn shown(event: Event<'_>) -> Event<'_> {
    fn text(words: CowStr<'_>) -> CowStr<'_> {
        // Only what has to change is copied.
        let changed = match crate::cells::drawn(&words) {
            Cow::Borrowed(same) if same.len() == words.len() => None,
            changed => Some(changed.into_owned()),
        };
        changed.map_or(words, CowStr::from)
    }
    match event {
        Event::Text(words) => Event::Text(text(words)),
        Event::Code(words) => Event::Code(text(words)),
        Event::Html(words) => Event::Html(text(words)),
        Event::InlineHtml(words) => Event::InlineHtml(text(words)),
        Event::InlineMath(words) => Event::InlineMath(text(words)),
        Event::DisplayMath(words) => Event::DisplayMath(text(words)),
        Event::FootnoteReference(words) => Event::FootnoteReference(text(words)),
        Event::Start(Tag::Link {
            link_type,
            dest_url,
            title,
            id,
        }) => Event::Start(Tag::Link {
            link_type,
            dest_url: text(dest_url),
            title,
            id,
        }),
        Event::Start(Tag::Image {
            link_type,
            dest_url,
            title,
            id,
        }) => Event::Start(Tag::Image {
            link_type,
            dest_url: text(dest_url),
            title,
            id,
        }),
        Event::Start(Tag::FootnoteDefinition(label)) => {
            Event::Start(Tag::FootnoteDefinition(text(label)))
        }
        Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) => {
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(text(info))))
        }
        other => other,
    }
}

/// Whether a fenced block's source ends with the line that closes it, behind
/// whatever quote or list indent it sits in.
fn closes_its_fence(block: &str) -> bool {
    let mut lines = block.trim_end().lines();
    lines.next();
    lines.next_back().is_some_and(|last| {
        let last = last.trim_start_matches([' ', '\t', '>']);
        last.len() >= 3 && (last.bytes().all(|b| b == b'`') || last.bytes().all(|b| b == b'~'))
    })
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
    parse_blocks_until(cur, None)
}

/// The blocks up to the event that closes `end`, or to the end of the text.
fn parse_blocks_until(cur: &mut Cursor<'_>, end: Option<TagEnd>) -> Vec<Block> {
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
                Tag::BlockQuote(kind) => {
                    let inner = parse_blocks_until(cur, Some(TagEnd::BlockQuote(kind)));
                    blocks.push(quote(kind, inner));
                }
                Tag::CodeBlock(kind) => blocks.push(parse_code(cur, kind)),
                Tag::HtmlBlock => {
                    blocks.push(Block::Html(parse_html_text(cur)));
                }
                Tag::List(start) => {
                    blocks.push(Block::List(parse_list(cur, start)));
                }
                Tag::Table(align) => {
                    blocks.push(Block::Table(parse_table(cur, align)));
                }
                Tag::FootnoteDefinition(label) => {
                    blocks.push(parse_footnote(cur, &label));
                }
                _ => {}
            },
            Event::Rule => blocks.push(Block::Rule),
            Event::End(closed) if end.is_none_or(|end| closed == end) => break,
            _ => {}
        }
    }
    blocks
}

fn quote(kind: Option<BlockQuoteKind>, blocks: Vec<Block>) -> Block {
    match kind {
        Some(kind) => Block::Alert { kind, blocks },
        None => Block::Quote(blocks),
    }
}

fn parse_footnote(cur: &mut Cursor<'_>, label: &str) -> Block {
    Block::Footnote {
        label: sanitize(label),
        blocks: parse_blocks_until(cur, Some(TagEnd::FootnoteDefinition)),
    }
}

fn parse_code(cur: &mut Cursor<'_>, kind: CodeBlockKind<'_>) -> Block {
    let lang = match kind {
        CodeBlockKind::Fenced(info) => language_name(&info),
        CodeBlockKind::Indented => String::new(),
    };
    let text = parse_code_text(cur);
    // Only the last block of a text can still be open.
    let open = cur.stops_in_a_fence
        && !cur
            .events
            .iter()
            .any(|event| matches!(event, Event::Start(Tag::CodeBlock(_))));
    Block::Code { lang, text, open }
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
    let mut loose = None;
    while let Some(event) = cur.next() {
        match event {
            Event::Start(Tag::Item) => {
                let (blocks, item_loose) = parse_item(cur);
                loose = loose.max(item_loose);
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

fn parse_item(cur: &mut Cursor<'_>) -> (Vec<Block>, Option<bool>) {
    let mut blocks = Vec::new();
    let mut loose = None;
    loop {
        let Some(event) = cur.peek().cloned() else {
            break;
        };
        match event {
            Event::Start(Tag::Paragraph) => {
                cur.next();
                loose = Some(true);
                let tokens = parse_inline(cur, Modifier::empty(), InlineStop::End);
                blocks.push(Block::Paragraph(tokens));
            }
            Event::Start(Tag::Heading { level, .. }) => {
                cur.next();
                let tokens = parse_inline(cur, Modifier::empty(), InlineStop::End);
                blocks.push(Block::Heading { level, tokens });
            }
            Event::Start(Tag::BlockQuote(kind)) => {
                cur.next();
                let inner = parse_blocks_until(cur, Some(TagEnd::BlockQuote(kind)));
                blocks.push(quote(kind, inner));
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                cur.next();
                blocks.push(parse_code(cur, kind));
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
            Event::Start(Tag::FootnoteDefinition(label)) => {
                cur.next();
                blocks.push(parse_footnote(cur, &label));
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
                    loose = loose.max(Some(false));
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

/// The inline content of a block, with the addresses written out in it made links.
fn parse_inline(cur: &mut Cursor<'_>, modifiers: Modifier, stop: InlineStop) -> Vec<Token> {
    link_addresses(parse_tokens(cur, modifiers, stop))
}

/// `tokens` with every bare web address in their text as a link to itself.
///
/// Only the top level is read, so an address used as the words of a link still
/// opens what that link names. The parser cuts text at any character that might
/// have been markup, such as the `_` of an address, so texts that follow one
/// another in one style are joined before they are read.
fn link_addresses(tokens: Vec<Token>) -> Vec<Token> {
    let mut joined: Vec<Token> = Vec::with_capacity(tokens.len());
    for token in tokens {
        if let Token::Text { text, em } = &token
            && let Some(Token::Text {
                text: before,
                em: same,
            }) = joined.last_mut()
            && same == em
        {
            before.push_str(text);
            continue;
        }
        joined.push(token);
    }

    let mut out = Vec::with_capacity(joined.len());
    for token in joined {
        let Token::Text { text, em } = token else {
            out.push(token);
            continue;
        };
        let words = |part: &str| Token::Text {
            text: part.to_owned(),
            em,
        };
        let mut shown = 0;
        for address in crate::links::addresses(&text) {
            if address.start > shown {
                out.push(words(&text[shown..address.start]));
            }
            out.push(Token::Link {
                url: text[address.clone()].to_owned(),
                children: vec![words(&text[address.clone()])],
            });
            shown = address.end;
        }
        if shown < text.len() || shown == 0 {
            out.push(words(&text[shown..]));
        }
    }
    out
}

fn parse_tokens(cur: &mut Cursor<'_>, modifiers: Modifier, stop: InlineStop) -> Vec<Token> {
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
            Event::FootnoteReference(label) => {
                cur.next();
                tokens.push(Token::Footnote {
                    label: sanitize(&label),
                    em: modifiers,
                });
            }
            Event::Start(Tag::Emphasis) => {
                cur.next();
                let em = with_modifier(modifiers, Modifier::ITALIC);
                let inner = parse_tokens(cur, em, InlineStop::End);
                tokens.extend(inner);
            }
            Event::Start(Tag::Strong) => {
                cur.next();
                let em = with_modifier(modifiers, Modifier::BOLD);
                let inner = parse_tokens(cur, em, InlineStop::End);
                tokens.extend(inner);
            }
            Event::Start(Tag::Strikethrough) => {
                cur.next();
                let em = with_modifier(modifiers, Modifier::CROSSED_OUT);
                let inner = parse_tokens(cur, em, InlineStop::End);
                tokens.extend(inner);
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                cur.next();
                let children = parse_tokens(cur, modifiers, InlineStop::End);
                tokens.push(Token::Link {
                    url: dest_url.to_string(),
                    children,
                });
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                cur.next();
                let alt = parse_tokens(cur, modifiers, InlineStop::End);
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
            Block::Alert { kind, blocks } => Some(Block::Alert {
                kind,
                blocks: normalize_blocks(blocks),
            }),
            Block::Footnote { label, blocks } => Some(Block::Footnote {
                label,
                blocks: normalize_blocks(blocks),
            }),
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
    let mut footnoted = false;
    for block in blocks {
        let mut lines = match block {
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
            Block::Code { lang, text, open } => (!open && lang == "mermaid")
                .then(|| render_diagram(text, width, chrome, ctx))
                .flatten()
                .unwrap_or_else(|| render_code(lang, text, width, chrome, ctx)),
            Block::Quote(inner) => render_quote(inner, None, width, chrome, ctx),
            Block::Alert { kind, blocks } => render_quote(blocks, Some(*kind), width, chrome, ctx),
            Block::List(list) => render_list(list, width, chrome, ctx),
            Block::Table(table) => render_table(table, width, chrome, ctx),
            Block::Footnote { label, blocks } => {
                let mut marker = Vec::new();
                append_styled(&mut marker, &format!("[{label}] "), chrome.dim);
                render_item(blocks, &marker, false, width, chrome, ctx)
            }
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
        // So that a block looks the same whether or not another follows it.
        while lines.last().is_some_and(|line| line.spans.is_empty()) {
            lines.pop();
        }
        if !lines.is_empty() {
            // Footnotes read as one list, so none of them stands apart.
            if footnoted && matches!(block, Block::Footnote { .. }) {
                out.pop();
            }
            footnoted = matches!(block, Block::Footnote { .. });
            out.extend(lines);
            out.push(Logical {
                indent: 0,
                spans: Vec::new(),
                literal: false,
                hangs: None,
            });
        }
    }
    out.pop();
    out
}

#[derive(Clone, Copy)]
struct RenderContext {
    indent: usize,
    italic_prose: bool,
    right_margin: usize,
}

impl RenderContext {
    /// A block that is in no other one.
    fn top(right_margin: usize) -> Self {
        Self {
            indent: 0,
            italic_prose: false,
            right_margin,
        }
    }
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
        for (ch, w) in crate::cells::steps(&span.content) {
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
        for (ch, w) in crate::cells::steps(&span.content) {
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
            Token::Footnote { label, .. } => {
                text.push('[');
                text.push_str(label);
                text.push(']');
            }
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
            Token::Footnote { label, em } => {
                let style = decorate(base_style.patch(chrome.dim), *em, underline, false);
                append_styled(&mut out, &format!("[{label}]"), style);
            }
            Token::Link { url, children } => {
                let label = tokens_plain_text(children);
                let label = label.trim();
                let mut spans = inline_spans(children, base_style, chrome, true, italic_prose);
                if !url.is_empty() && label != url {
                    spans.push(Span::styled(format!(" ({url})"), chrome.dim));
                }
                out.extend(linked(spans, url));
            }
            Token::Image { url, alt } => {
                let mut spans = inline_spans(alt, base_style, chrome, underline, italic_prose);
                if !url.is_empty() {
                    spans.push(Span::styled(format!(" ({url})"), chrome.dim));
                }
                out.extend(linked(spans, url));
            }
            Token::Break { em } => {
                let style = decorate(base_style, *em, underline, italic_prose);
                append_styled(&mut out, " ", style);
            }
        }
    }
    out
}

/// `spans` tagged to open `url` where it is one a click may open.
fn linked(mut spans: Vec<Span<'static>>, url: &str) -> Vec<Span<'static>> {
    if let Some(tag) = crate::links::tag(url) {
        for span in &mut spans {
            span.style = span.style.underline_color(tag);
        }
    }
    spans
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

/// The rows of a Mermaid diagram by itself, or `None` when it cannot be drawn in `width` cells.
pub(crate) fn diagram(source: &str, width: usize, chrome: Chrome) -> Option<Vec<Line<'static>>> {
    let ctx = RenderContext {
        indent: 0,
        italic_prose: false,
        right_margin: 0,
    };
    let rows = render_diagram(source, width, chrome, ctx)?;
    Some(rows.into_iter().map(|row| Line::from(row.spans)).collect())
}

/// A diagram's rows at the block's indent, or `None` for [`render_code`] to
/// show its source instead.
fn render_diagram(
    source: &str,
    width: usize,
    chrome: Chrome,
    ctx: RenderContext,
) -> Option<Vec<Logical>> {
    let indent = clamp_indent(ctx.indent).min(width.saturating_sub(1));
    let rows = crate::diagram::draw(source, width - indent)?;
    Some(
        rows.into_iter()
            .map(|row| Logical {
                indent,
                spans: row
                    .into_iter()
                    .map(|piece| {
                        let mut style =
                            diagram_style(piece.part, chrome).add_modifier(piece.emphasis);
                        // A bar that a line crosses goes on behind it.
                        style.bg = piece.behind.and_then(|bar| diagram_style(bar, chrome).fg);
                        Span::styled(piece.text, style)
                    })
                    .collect(),
                literal: true,
                hangs: None,
            })
            .collect(),
    )
}

/// The tone of one part of a diagram: a hue for each kind of node, quiet lines, and
/// plain text beside them.
fn diagram_style(part: Part, chrome: Chrome) -> Style {
    match part {
        Part::Text => Style::new(),
        Part::Line => chrome.dim,
        Part::Group | Part::Done => chrome.faint,
        Part::GroupTitle => chrome.dim.add_modifier(Modifier::BOLD),
        Part::Step => chrome.steer,
        Part::Decision => chrome.warn,
        Part::Terminal => chrome.heading,
        Part::Store | Part::Active | Part::Code => chrome.accent,
        Part::Other => chrome.agent,
        Part::Critical => chrome.alert,
        Part::Syntax(group) => chrome.code[group as usize],
        Part::Good => chrome.heading,
        Part::Bad => chrome.alert,
        Part::Caution => chrome.warn,
        Part::Info => chrome.steer,
        Part::Series(index) => {
            let tones = [
                chrome.steer,
                chrome.heading,
                chrome.warn,
                chrome.agent,
                chrome.accent,
                chrome.shell,
            ];
            tones[usize::from(index) % tones.len()]
        }
        Part::Shaded(index, step) => darker(diagram_style(Part::Series(index), chrome), step),
    }
}

/// `style` a little darker for each step. Only an exact tone has a darker one: a terminal
/// with sixteen colours shows the bars alike, and the numbers beside them tell them apart.
fn darker(style: Style, step: u8) -> Style {
    let Some(Color::Rgb(red, green, blue)) = style.fg else {
        return style;
    };
    let share = 100 - 8 * u16::from(step.min(crate::diagram::kinds::SHADES));
    let dim = |part: u8| u8::try_from(u16::from(part) * share / 100).unwrap_or(part);
    style.fg(Color::Rgb(dim(red), dim(green), dim(blue)))
}

/// What a label that is marked has besides the tag, which nothing that is drawn has.
const TAGGED: Modifier = Modifier::RAPID_BLINK;

/// The name of the snippet `text` among those of one reply.
fn code_tag(text: &str) -> Rgb {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    let [r, g, b, ..] = hasher.finish().to_be_bytes();
    (r, g, b)
}

/// `style` for the picture at `place` among those of one block, which [`take_tag`] gives
/// back as `(0, 0, place)`.
pub(crate) fn picture_tagged(style: Style, place: usize) -> Style {
    let place = u8::try_from(place).unwrap_or(u8::MAX);
    style
        .underline_color(Color::Rgb(0, 0, place))
        .add_modifier(TAGGED)
}

/// Take the mark off a label, and say which snippet it named.
pub(crate) fn take_tag(span: &mut Span<'_>) -> Option<Rgb> {
    if !span.style.add_modifier.contains(TAGGED) {
        return None;
    }
    span.style.add_modifier.remove(TAGGED);
    match span.style.underline_color.take() {
        Some(Color::Rgb(r, g, b)) => Some((r, g, b)),
        _ => None,
    }
}

/// The snippet of the reply `text` that `tag` names.
pub(crate) fn code_tagged(text: &str, tag: Rgb) -> Option<String> {
    let mut cur = Cursor::new(text);
    while let Some(event) = cur.next() {
        if matches!(event, Event::Start(Tag::CodeBlock(_))) {
            let code = parse_code_text(&mut cur);
            if code_tag(&code) == tag {
                return Some(code);
            }
        }
    }
    None
}

fn render_code(
    lang: &str,
    text: &str,
    width: usize,
    chrome: Chrome,
    ctx: RenderContext,
) -> Vec<Logical> {
    let source_lines = split_code_lines(text);
    let known = (!chrome.unhighlighted).then(|| crate::snippets::read(text, &source_lines));
    let known = known.flatten();
    let highlighted: Vec<Vec<Span<'static>>> = if chrome.unhighlighted {
        source_lines.iter().map(|line| plain_code(line)).collect()
    } else if let Some(known) = &known {
        let lines = known.lines.iter();
        lines
            .map(|line| crate::snippets::spans(line, known.tone, chrome))
            .collect()
    } else {
        crate::highlight::lines(syntaxes(), lang, &source_lines)
            .into_iter()
            .enumerate()
            .map(|(index, styled)| match styled {
                Some(tokens) => styled_spans(&tokens, chrome),
                None => vec![Span::styled(source_lines[index].clone(), Style::new())],
            })
            .collect()
    };

    let Some(frame) = CodeBox::new(width, chrome, ctx) else {
        let base = clamp_indent(ctx.indent);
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
    };

    let mut lines = Vec::new();
    let mut top = match &known {
        Some(known) => frame.top(&known.kind, crate::snippets::named(known.tone, chrome)),
        None => frame.top(lang, chrome.dim),
    };
    if chrome.tags_code
        && top.spans.len() > 5
        && let Some(label) = top.spans.iter_mut().rev().nth(4)
    {
        let (r, g, b) = code_tag(text);
        label.style = label
            .style
            .underline_color(Color::Rgb(r, g, b))
            .add_modifier(TAGGED);
    }
    lines.push(top);
    for spans in highlighted {
        lines.extend(frame.rows(&spans));
    }
    lines.push(frame.bottom());
    lines
}

/// The outline of a fenced code block: where it sits, how wide its content is,
/// and the style its border is drawn in. Keeping it apart from the rows lets a
/// streaming block draw only the code lines that changed.
#[derive(Clone, Copy)]
struct CodeBox {
    box_left: usize,
    box_width: usize,
    content_width: usize,
    border_style: Style,
}

impl CodeBox {
    fn new(width: usize, chrome: Chrome, ctx: RenderContext) -> Option<Self> {
        if width < 5 {
            return None;
        }
        let base = clamp_indent(ctx.indent);
        let box_left = base.min(width.saturating_sub(5));
        let box_width = width.saturating_sub(box_left).max(2);
        let content_width = box_width.saturating_sub(4).max(1);
        Some(Self {
            box_left,
            box_width,
            content_width,
            border_style: chrome.dim.add_modifier(Modifier::DIM),
        })
    }

    fn border(&self, text: &str) -> Span<'static> {
        Span::styled(text.to_owned(), self.border_style)
    }

    fn top(&self, lang: &str, style: Style) -> Logical {
        let mut top = Vec::new();
        if let Some(spaces) = spaces_span(self.box_left) {
            top.push(spaces);
        }
        top.push(self.border("╭"));
        let inner = self.box_width.saturating_sub(2);
        let mut labeled = false;
        if !lang.is_empty() && inner >= 5 {
            let label = clip_spans(
                &[Span::styled(lang.to_owned(), style)],
                inner.saturating_sub(4),
            );
            let label_width = spans_width(&label);
            let left = inner.saturating_sub(label_width + 3);
            if label_width > 0 && left >= 1 {
                top.push(self.border(&"─".repeat(left)));
                top.push(self.border(" "));
                top.extend(label);
                top.push(self.border(" "));
                top.push(self.border("─"));
                top.push(self.border("╮"));
                labeled = true;
            }
        }
        if !labeled {
            top.push(self.border(&"─".repeat(inner)));
            top.push(self.border("╮"));
        }
        top.push(crate::rows::edge());
        final_line(top)
    }

    fn bottom(&self) -> Logical {
        let mut bottom = Vec::new();
        if let Some(spaces) = spaces_span(self.box_left) {
            bottom.push(spaces);
        }
        bottom.push(self.border(&format!(
            "╰{}╯",
            "─".repeat(self.box_width.saturating_sub(2))
        )));
        bottom.push(crate::rows::edge());
        final_line(bottom)
    }

    /// A row with `content`, and the mark of what it goes on with.
    fn row(&self, content: Vec<Span<'static>>, goes_on: Option<Span<'static>>) -> Logical {
        let mut spans = Vec::new();
        if let Some(spaces) = spaces_span(self.box_left) {
            spans.push(spaces);
        }
        spans.push(self.border("│"));
        spans.push(Span::raw(" "));
        spans.push(crate::rows::begins());
        let content_width_drawn = spans_width(&content);
        spans.extend(content);
        spans.push(crate::rows::ends());
        let pad = self.content_width.saturating_sub(content_width_drawn);
        if pad > 0 {
            spans.push(Span::raw(" ".repeat(pad)));
        }
        spans.push(Span::raw(" "));
        spans.push(self.border("│"));
        spans.extend(goes_on);
        final_line(spans)
    }

    fn rows(&self, spans: &[Span<'static>]) -> Vec<Logical> {
        if spans.is_empty() {
            return vec![self.row(Vec::new(), None)];
        }
        let mut chunks = split_spans_by_cells(spans, self.content_width)
            .into_iter()
            .peekable();
        let text = |chunk: &[Span<'_>]| chunk.iter().map(|span| &*span.content).collect::<String>();
        let mut rows = Vec::new();
        while let Some(chunk) = chunks.next() {
            let next = chunks.peek().map(|next| text(next));
            let goes_on = next.map(|next| crate::rows::goes_on_to(&text(&chunk), &next));
            rows.push(self.row(chunk, goes_on));
        }
        rows
    }
}

/// One line of code as it is drawn without its syntax: the text it holds, and
/// nothing at all for a line that holds none, which is what the highlighter
/// gives for one.
fn plain_code(line: &str) -> Vec<Span<'static>> {
    if line.is_empty() {
        return Vec::new();
    }
    vec![Span::styled(line.to_owned(), Style::new())]
}

/// The next line of a fence that is still open.
fn code_line(
    highlighter: &mut crate::highlight::Highlighter,
    line: &str,
    chrome: Chrome,
) -> Vec<Span<'static>> {
    let line = &*line.replace('\t', crate::cells::TAB);
    if chrome.unhighlighted {
        return plain_code(line);
    }
    match highlighter.line(line, syntaxes()) {
        Some(tokens) => styled_spans(&tokens, chrome),
        None => vec![Span::styled(line.to_owned(), Style::new())],
    }
}

pub(crate) fn styled_spans(
    tokens: &[crate::highlight::Styled],
    chrome: Chrome,
) -> Vec<Span<'static>> {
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

/// What an alert is called and the tone that tells it from the others.
fn alert_look(kind: BlockQuoteKind, chrome: Chrome) -> (&'static str, Style) {
    match kind {
        BlockQuoteKind::Note => ("Note", chrome.steer),
        BlockQuoteKind::Tip => ("Tip", chrome.heading),
        BlockQuoteKind::Important => ("Important", chrome.agent),
        BlockQuoteKind::Warning => ("Warning", chrome.warn),
        BlockQuoteKind::Caution => ("Caution", chrome.alert),
    }
}

/// A quote behind its spine. An alert also has its name on top, and its prose stands upright,
/// because nobody is quoted.
fn render_quote(
    blocks: &[Block],
    alert: Option<BlockQuoteKind>,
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
    let alert = alert.map(|kind| alert_look(kind, chrome));
    let tone = alert.map_or(chrome.faint, |(_, tone)| tone);
    let title = alert.map(|(name, tone)| Logical {
        indent: 0,
        spans: vec![Span::styled(name, tone.add_modifier(Modifier::BOLD))],
        literal: false,
        hangs: None,
    });
    let inner = render_blocks(
        blocks,
        inner_width,
        chrome,
        RenderContext {
            indent: 0,
            italic_prose: alert.is_none(),
            right_margin: ctx.right_margin,
        },
    );
    let mut out = Vec::new();
    for line in title.into_iter().chain(inner) {
        let mut spans = Vec::new();
        if let Some(spaces) = spaces_span(indent) {
            spans.push(spaces);
        }
        if spine {
            spans.push(Span::styled("│", tone));
        }
        if gap {
            spans.push(Span::raw(" "));
        }
        spans.push(crate::rows::begins());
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
    let mut number = list.start.unwrap_or(1);
    let loose = list.loose == Some(true);
    let mut items_out = Vec::new();
    for item in &list.items {
        let marker = build_list_marker(list, item, number, chrome);
        number += 1;
        items_out.push(render_item(item, &marker, loose, width, chrome, ctx));
    }
    join_parts(items_out, loose)
}

/// The blocks of one item after its marker, every row under the first starting
/// where the marker ends.
fn render_item(
    item: &[Block],
    marker: &[Span<'static>],
    loose: bool,
    width: usize,
    chrome: Chrome,
    ctx: RenderContext,
) -> Vec<Logical> {
    let base = clamp_indent(ctx.indent);
    let content_indent = clamp_indent(base + spans_width(marker));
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
                            marker: Some(marker),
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
                        marker: Some(marker),
                        italic_prose: false,
                    },
                ));
            }
            Block::List(nested) => {
                let mut rendered = if first_block && !marker.is_empty() {
                    marker_lines(base, marker, width)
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
                    marker_lines(base, marker, width)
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
    let mut item_lines = join_parts(item_parts, loose);
    if item_lines.is_empty() && !marker.is_empty() {
        item_lines = marker_lines(base, marker, width);
    }
    item_lines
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

/// The rows of a table that hold anything, and whether each is a heading.
fn table_cells(table: &TableBlock, chrome: Chrome, ctx: RenderContext) -> Vec<TableCells> {
    let mut rows = Vec::new();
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
        if cells.iter().any(|cell| spans_width(cell) != 0) {
            rows.push((row.header, cells));
        }
    }
    rows
}

fn render_table(
    table: &TableBlock,
    width: usize,
    chrome: Chrome,
    ctx: RenderContext,
) -> Vec<Logical> {
    let width = width.max(1);
    let indent = clamp_indent(ctx.indent).min(width.saturating_sub(1));
    let mut rendered_rows = table_cells(table, chrome, ctx);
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
    let overhead = grid_overhead(columns);
    let widths = fit_table_widths(&rendered_rows, columns, available, overhead);
    let grid = Grid {
        align: &table.align,
        widths: &widths,
        indent,
        border: chrome.faint,
    };
    let mut out = vec![grid.top()];
    for row in &rendered_rows {
        grid.row(row, &mut out);
    }
    out.push(grid.bottom());
    out
}

/// What the lines and the spaces of a grid take of its width.
fn grid_overhead(columns: usize) -> usize {
    3usize.saturating_mul(columns).saturating_add(1)
}

/// A table with a line around each cell.
struct Grid<'a> {
    align: &'a [Alignment],
    widths: &'a [usize],
    indent: usize,
    border: Style,
}

impl Grid<'_> {
    fn top(&self) -> Logical {
        self.rule("╭", "┬", "╮")
    }

    fn bottom(&self) -> Logical {
        self.rule("╰", "┴", "╯")
    }

    fn rule(&self, left: &str, cross: &str, right: &str) -> Logical {
        let segments: Vec<String> = self.widths.iter().map(|w| "─".repeat(w + 2)).collect();
        let mut spans = Vec::new();
        if let Some(spaces) = spaces_span(self.indent) {
            spans.push(spaces);
        }
        let text = format!("{left}{}{right}", segments.join(cross));
        spans.push(Span::styled(text, self.border));
        final_line(spans)
    }

    fn row(&self, (header, cells): &TableCells, out: &mut Vec<Logical>) {
        let wrapped: Vec<Vec<Vec<Span<'static>>>> = cells
            .iter()
            .zip(self.widths)
            .map(|(cell, width)| wrap_spans_to_cell(cell, *width))
            .collect();
        let height = wrapped.iter().map(Vec::len).max().unwrap_or(1).max(1);
        for line_index in 0..height {
            let mut spans = Vec::new();
            if let Some(spaces) = spaces_span(self.indent) {
                spans.push(spaces);
            }
            for (index, &column_width) in self.widths.iter().enumerate() {
                let cell_line = wrapped
                    .get(index)
                    .and_then(|lines| lines.get(line_index))
                    .cloned()
                    .unwrap_or_default();
                let cell_width = spans_width(&cell_line);
                let pad = column_width.saturating_sub(cell_width);
                let align = self.align.get(index).copied().unwrap_or(Alignment::None);
                let (pad_left, pad_right) = match align {
                    Alignment::Right => (pad, 0),
                    Alignment::Center => (pad / 2, pad - pad / 2),
                    _ => (0, pad),
                };
                spans.push(Span::styled("│", self.border));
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
            spans.push(Span::styled("│", self.border));
            out.push(final_line(spans));
        }
        if *header {
            out.push(self.rule("├", "┼", "┤"));
        }
    }
}

fn fit_table_widths(
    rendered_rows: &[TableCells],
    columns: usize,
    available: usize,
    overhead: usize,
) -> Vec<usize> {
    let mut widths = vec![1usize; columns];
    widen(&mut widths, rendered_rows);
    fit_widths(widths, available, overhead)
}

/// Make each column at least as wide as its widest cell in `rows`.
fn widen(widths: &mut [usize], rows: &[TableCells]) {
    for (_, cells) in rows {
        for (width, cell) in widths.iter_mut().zip(cells) {
            *width = (*width).max(spans_width(cell));
        }
    }
}

/// Take from the widest columns until the table fits.
fn fit_widths(mut widths: Vec<usize>, available: usize, overhead: usize) -> Vec<usize> {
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
    widths
}

fn render_borderless_table(
    rendered_rows: &[TableCells],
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
    rendered_rows: &[TableCells],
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
    // A cell is not the end of its row, so it says nothing of the next.
    rows.into_iter()
        .map(|mut row| {
            row.spans.retain(|span| !crate::rows::is_mark(span));
            trim_spans_start(&trim_spans_end(&row.spans))
        })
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
        "@" => "steer",
        "!" => "shell",
        _ => "",
    };
    if !role.is_empty() {
        let style = if role == "steer" {
            base.patch(chrome.steer)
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

/// Loads the syntax set away from the UI task, so the first fenced block in a
/// reply does not pay for building it while a frame is due.
pub(crate) fn warm_syntaxes() {
    let set = syntaxes();
    let _ = crate::highlight::lines(set, "rust", &["fn main() {}".to_owned()]);
}

/// The same on a thread of its own, the first time it is asked for: a reply may have a
/// fenced block, and comes some time after the turn starts.
pub(crate) fn warm_soon() {
    static ASKED: std::sync::Once = std::sync::Once::new();
    ASKED.call_once(|| {
        let name = "servo-syntaxes".to_owned();
        // Without the thread the first block builds what it needs.
        let _ = std::thread::Builder::new().name(name).spawn(warm_syntaxes);
    });
}

/// A growing markdown document rendered incrementally.
///
/// Text that is appended changes only the last top-level block, so the rows of
/// the blocks before it are kept and the text from there on is parsed again. A
/// long last block is kept in part: the items of a list before its last one, the
/// complete rows of a table, and the complete lines of a code fence with its
/// highlighter's state.
#[derive(Default)]
pub(crate) struct MarkdownCache {
    state: Option<MarkdownState>,
}

impl MarkdownCache {
    pub(crate) fn render(
        &mut self,
        text: &str,
        width: usize,
        chrome: Chrome,
        base: Style,
        right_margin: usize,
    ) -> &[Line<'static>] {
        let width = width.max(1);
        let reuse = match self.state.as_ref() {
            Some(state) => {
                state.width == width
                    && state.chrome == chrome
                    && state.base == base
                    && state.right_margin == right_margin
                    && text.starts_with(&state.source)
            }
            None => false,
        };
        if !reuse {
            let mut state = MarkdownState::new(width, chrome, base, right_margin);
            state.absorb(text);
            self.state = Some(state);
        } else if let Some(state) = self.state.as_mut() {
            state.absorb(text);
        }
        self.state
            .as_ref()
            .map(|state| state.lines.as_slice())
            .unwrap_or(&[])
    }

    /// How many rows the last render took.
    pub(crate) fn height(&self) -> usize {
        self.state.as_ref().map_or(0, |state| state.lines.len())
    }
}

struct MarkdownState {
    width: usize,
    chrome: Chrome,
    base: Style,
    /// Cells kept clear on the right of every table.
    right_margin: usize,
    source: String,
    /// Where the text that is parsed again on every frame starts.
    prefix_end: usize,
    /// How many of `lines` the text up to `prefix_end` drew.
    settled: usize,
    /// Whether the text defines a link or a footnote. Text anywhere can use it, so
    /// nothing is kept.
    whole: bool,
    fence: Option<OpenFence>,
    list: Option<OpenList>,
    table: Option<OpenTable>,
    lines: Vec<Line<'static>>,
    #[cfg(test)]
    parsed_bytes: usize,
}

/// A list whose first items are settled. What is parsed starts with the one after them.
#[derive(Clone, Copy)]
struct OpenList {
    /// Where the list starts in the text, and how many lines are above it.
    start: usize,
    above: usize,
    /// The number of the first item that is not settled.
    number: u64,
    /// Whether the settled items were drawn apart.
    loose: bool,
}

/// A table whose first rows are settled. What is parsed starts with the row after them.
struct OpenTable {
    /// Its first two lines, without which a row does not read as one.
    head: String,
    align: Vec<Alignment>,
    rows: Vec<TableCells>,
    /// The width of the widest settled cell of each column.
    natural: Vec<usize>,
    /// The widths that the settled rows are drawn with.
    widths: Vec<usize>,
    /// Which line is its top.
    top: usize,
}

struct OpenFence {
    marker: char,
    len: usize,
    frame: CodeBox,
    chrome: Chrome,
    base: Style,
    highlighter: crate::highlight::Highlighter,
    header: Line<'static>,
    body: Vec<Line<'static>>,
    /// Where in `lines` the rows of `body` start, and how many of them are there.
    drawn: Option<(usize, usize)>,
    footer: Line<'static>,
    pending: String,
    #[cfg(test)]
    highlighted: usize,
}

impl MarkdownState {
    fn new(width: usize, chrome: Chrome, base: Style, right_margin: usize) -> Self {
        Self {
            width,
            chrome,
            base,
            right_margin,
            source: String::new(),
            prefix_end: 0,
            settled: 0,
            whole: false,
            fence: None,
            list: None,
            table: None,
            lines: Vec::new(),
            #[cfg(test)]
            parsed_bytes: 0,
        }
    }

    fn absorb(&mut self, text: &str) {
        // The cache is only reused when `text` starts with `source`, so the
        // source only ever grows: appending the new bytes avoids copying the
        // whole reply into the cache on every frame.
        let delta = &text[self.source.len()..];
        self.source.push_str(delta);
        if let Some(fence) = self.fence.as_mut() {
            fence.pending.push_str(delta);
            self.drain_fence();
        }
        if self.fence.is_none() && !self.whole && delta.contains('\n') {
            self.settle(text);
        }
        self.compose(text);
    }

    /// The blocks of `text`, the part of the reply from `prefix_end` on.
    fn parse(&mut self, text: &str) -> Parsed {
        let head = self.table.as_ref().map_or("", |table| table.head.as_str());
        #[cfg(test)]
        {
            self.parsed_bytes += text.len();
        }
        let joined;
        let whole = if head.is_empty() {
            text
        } else {
            joined = format!("{head}{text}");
            &joined
        };
        let mut cur = Cursor::new(whole);
        let blocks = parse_blocks(&mut cur);
        // A block that starts behind an indent is cut at the start of its line.
        let line_of = |at: usize| whole[..at].rfind('\n').map_or(0, |end| end + 1);
        let in_text = |at: usize| line_of(at).saturating_sub(head.len());
        Parsed {
            starts: cur
                .ranges
                .iter()
                .map(|range| in_text(range.start))
                .collect(),
            items: cur.items.iter().map(|at| in_text(*at)).collect(),
            end: cur
                .ranges
                .last()
                .map_or(0, |range| range.end.saturating_sub(head.len())),
            defines: cur.defines,
            blocks,
        }
    }

    /// Keep the rows of what no text after the last complete line can change.
    fn settle(&mut self, text: &str) {
        let lines_end = text.rfind('\n').map_or(0, |end| end + 1);
        if lines_end <= self.prefix_end {
            return;
        }
        let tail = &text[self.prefix_end..lines_end];
        let mut parsed = self.parse(tail);
        if parsed.defines {
            self.keep_nothing();
            return;
        }
        if self.list_was_misread(&parsed, tail) {
            self.reopen_list();
            self.settle(text);
            return;
        }
        let ended = parsed.has_ended(tail);
        let Some(last) = parsed.blocks.pop() else {
            return;
        };
        // Everything before the last block is over.
        let before = parsed.blocks;
        let from = parsed.starts.last().copied().unwrap_or(0);
        if ended {
            let mut all = before;
            all.push(last);
            self.settle_blocks(all);
            self.prefix_end = lines_end;
            return;
        }
        if !before.is_empty() {
            self.settle_blocks(before);
        }
        self.prefix_end += from;
        match last {
            Block::List(list) => self.settle_items(list, &parsed.items, from, tail),
            Block::Table(table) => self.settle_rows(&table, &tail[from..], lines_end),
            Block::Code { .. } => self.try_start_fence(text),
            _ => {}
        }
    }

    /// Draw `blocks` for good. Nothing of an open list or table stays open after them.
    fn settle_blocks(&mut self, blocks: Vec<Block>) {
        self.lines.truncate(self.settled);
        self.draw(blocks);
        self.settled = self.lines.len();
        self.list = None;
        self.table = None;
    }

    /// Settle the items of the open list before its last one. `items` says where each
    /// starts in `tail`, and the list starts at `from`.
    fn settle_items(&mut self, mut list: ListBlock, items: &[usize], from: usize, tail: &str) {
        let open = match (self.list, list.loose) {
            (Some(open), _) => open,
            (None, Some(loose)) => OpenList {
                start: self.prefix_end,
                above: self.settled,
                number: list.start.unwrap_or(1),
                loose,
            },
            // What comes next can still say that all of them stand apart.
            (None, None) => return,
        };
        let Some(last) = items.last().copied().filter(|last| *last > from) else {
            return;
        };
        // On its own it would read as code.
        if tail[last..].starts_with("    ") || tail[last..].starts_with('\t') {
            return;
        }
        list.items.pop();
        let settled = u64::try_from(list.items.len()).unwrap_or(u64::MAX);
        self.lines.truncate(self.settled);
        self.draw(vec![Block::List(list)]);
        self.settled = self.lines.len();
        self.prefix_end += last - from;
        self.list = Some(OpenList {
            number: open.number.saturating_add(settled),
            ..open
        });
    }

    /// Settle the complete rows of the open table, whose text is `lines` where it is new.
    fn settle_rows(&mut self, table: &TableBlock, lines: &str, lines_end: usize) {
        let ctx = RenderContext::top(self.right_margin);
        let mut rows = table_cells(table, self.chrome, ctx);
        self.lines.truncate(self.settled);
        // The heading is parsed again with each new row.
        if self.table.is_some() {
            rows.retain(|(header, _)| !header);
        } else {
            let columns = table.col_count;
            let available = self.width.saturating_sub(self.right_margin);
            let grid = columns > 0 && available > columns.saturating_mul(4);
            let mut ends = lines.match_indices('\n').map(|(at, _)| at + 1);
            let head = ends.nth(1).map(|end| lines[..end].to_owned());
            let (true, Some(head), Some((true, _))) = (grid, head, rows.first()) else {
                return;
            };
            if !self.lines.is_empty() {
                self.lines.push(Line::default());
            }
            self.table = Some(OpenTable {
                head,
                align: table.align.clone(),
                rows: Vec::new(),
                natural: vec![1; columns],
                widths: Vec::new(),
                top: self.lines.len(),
            });
        }
        self.fit_table(&rows);
        if let Some(open) = self.table.as_mut() {
            let drawn = open.draw(&rows, self.chrome);
            self.lines
                .extend(drawn.into_iter().map(|line| to_line(line, self.base)));
            widen(&mut open.natural, &rows);
            open.rows.extend(rows);
        }
        self.settled = self.lines.len();
        self.prefix_end = lines_end;
    }

    /// Draw the settled rows of the open table anew where `rows` make a column wider.
    fn fit_table(&mut self, rows: &[TableCells]) {
        let Some(open) = self.table.as_mut() else {
            return;
        };
        let mut natural = open.natural.clone();
        widen(&mut natural, rows);
        let available = self.width.saturating_sub(self.right_margin);
        let widths = fit_widths(natural, available, grid_overhead(open.align.len()));
        if widths == open.widths {
            return;
        }
        open.widths = widths;
        let mut drawn = vec![open.grid(self.chrome).top()];
        drawn.extend(open.draw(&open.rows, self.chrome));
        self.lines.truncate(open.top);
        self.lines
            .extend(drawn.into_iter().map(|line| to_line(line, self.base)));
        self.settled = self.lines.len();
    }

    /// Whether what follows the settled items of a list says that they are drawn wrong. A
    /// blank line between any two items sets all of them apart.
    fn list_was_misread(&self, parsed: &Parsed, tail: &str) -> bool {
        let Some(open) = &self.list else {
            return false;
        };
        let Some(Block::List(list)) = parsed.blocks.first() else {
            return true;
        };
        let blank = || {
            let mut lines = tail.trim_end().lines();
            lines.any(|line| line.trim().is_empty())
        };
        !open.loose && (list.loose == Some(true) || (list.loose.is_none() && blank()))
    }

    /// Go back to where the open list starts.
    fn reopen_list(&mut self) {
        if let Some(open) = self.list.take() {
            self.prefix_end = open.start;
            self.settled = open.above;
            self.lines.truncate(open.above);
        }
    }

    /// Parse the whole reply from here on: what arrived can change how any
    /// earlier line reads, so none of it can be kept.
    fn keep_nothing(&mut self) {
        self.whole = true;
        self.settled = 0;
        self.prefix_end = 0;
        self.fence = None;
        self.list = None;
        self.table = None;
    }

    fn drain_fence(&mut self) {
        let Some(fence) = self.fence.as_mut() else {
            return;
        };
        let pending = std::mem::take(&mut fence.pending);
        let mut rest = pending.as_str();
        while let Some(pos) = rest.find('\n') {
            let line = rest[..pos].strip_suffix('\r').unwrap_or(&rest[..pos]);
            if is_fence_close(line, fence.marker, fence.len) {
                self.fence = None;
                return;
            }
            fence.push_line(line);
            rest = &rest[pos + 1..];
        }
        fence.pending = rest.to_owned();
    }

    fn try_start_fence(&mut self, text: &str) {
        let tail = &text[self.prefix_end..];
        let Some(nl) = tail.find('\n') else {
            return;
        };
        let first = &tail[..nl];
        let first = first.strip_suffix('\r').unwrap_or(first);
        if first.starts_with([' ', '\t']) {
            return;
        }
        let Some((marker, len, info)) = fence_open_line(first) else {
            return;
        };
        let body = &tail[nl + 1..];
        if body.lines().any(|line| is_fence_close(line, marker, len)) {
            return;
        }
        let ctx = RenderContext::top(self.right_margin);
        let Some(frame) = CodeBox::new(self.width, self.chrome, ctx) else {
            return;
        };
        let language = language_name(&info);
        let header = to_line(frame.top(&language, self.chrome.dim), self.base);
        let footer = to_line(frame.bottom(), self.base);
        self.fence = Some(OpenFence {
            marker,
            len,
            frame,
            chrome: self.chrome,
            base: self.base,
            highlighter: crate::highlight::Highlighter::new(syntaxes(), &language),
            header,
            body: Vec::new(),
            drawn: None,
            footer,
            pending: body.to_owned(),
            #[cfg(test)]
            highlighted: 0,
        });
        self.drain_fence();
    }

    /// Draw `blocks` under the lines that are there, the first of them going on from an open
    /// list or table.
    fn draw(&mut self, mut blocks: Vec<Block>) {
        let ctx = RenderContext::top(self.right_margin);
        if self.table.is_some()
            && matches!(blocks.first(), Some(Block::Table(_)))
            && let Block::Table(table) = blocks.remove(0)
        {
            let mut rows = table_cells(&table, self.chrome, ctx);
            rows.retain(|(header, _)| !header);
            self.fit_table(&rows);
            if let Some(open) = &self.table {
                let mut drawn = open.draw(&rows, self.chrome);
                drawn.push(open.grid(self.chrome).bottom());
                self.lines
                    .extend(drawn.into_iter().map(|line| to_line(line, self.base)));
            }
        }
        let mut apart = true;
        if let (Some(open), Some(Block::List(list))) = (&self.list, blocks.first_mut()) {
            list.start = list.start.map(|_| open.number);
            list.loose = Some(open.loose);
            apart = open.loose;
        }
        let blocks = normalize_blocks(blocks);
        let rows = render_blocks(&blocks, self.width, self.chrome, ctx);
        if rows.is_empty() {
            return;
        }
        if apart && !self.lines.is_empty() {
            self.lines.push(Line::default());
        }
        self.lines
            .extend(rows.into_iter().map(|line| to_line(line, self.base)));
    }

    /// Draw what comes after the rows that stand. Those are left where they are, so a
    /// frame costs what its open end does and not what the whole reply does.
    fn compose(&mut self, text: &str) {
        if let Some(open) = self.fence.as_mut() {
            let pending_line = open.pending.strip_suffix('\r').unwrap_or(&open.pending);
            if !is_fence_close(pending_line, open.marker, open.len) {
                let (from, had) = open.drawn.unwrap_or_else(|| {
                    self.lines.truncate(self.settled);
                    if !self.lines.is_empty() {
                        self.lines.push(Line::default());
                    }
                    self.lines.push(open.header.clone());
                    (self.lines.len(), 0)
                });
                self.lines.truncate(from + had);
                self.lines.extend(open.body[had..].iter().cloned());
                open.drawn = Some((from, open.body.len()));
                open.preview_into(&mut self.lines);
                self.lines.push(open.footer.clone());
                return;
            }
            // Drawn as closed below, which takes these rows away.
            open.drawn = None;
        }
        let mut parsed = self.parse(&text[self.prefix_end..]);
        if !self.whole && parsed.defines {
            self.keep_nothing();
            parsed = self.parse(text);
        } else if self.list_was_misread(&parsed, &text[self.prefix_end..]) {
            self.reopen_list();
            parsed = self.parse(&text[self.prefix_end..]);
        }
        self.lines.truncate(self.settled);
        self.draw(parsed.blocks);
    }
}

/// The blocks of a text, and where in it they are. Each place is the start of a line.
struct Parsed {
    blocks: Vec<Block>,
    starts: Vec<usize>,
    /// The items of the last block, when it is a list.
    items: Vec<usize>,
    /// Where the last block ends.
    end: usize,
    /// Whether it defines a link or a footnote.
    defines: bool,
}

impl Parsed {
    /// Whether no line after `text` can belong to its last block, because a blank one
    /// follows it.
    fn has_ended(&self, text: &str) -> bool {
        let ends = match self.blocks.last() {
            Some(
                Block::Paragraph(_)
                | Block::Heading { .. }
                | Block::Quote(_)
                | Block::Alert { .. }
                | Block::Table(_)
                | Block::Rule,
            ) => true,
            Some(Block::Code { .. }) => self.starts.last().is_some_and(|start| {
                let first = text[*start..].lines().next().unwrap_or("");
                fence_open_line(first).is_some()
            }),
            _ => false,
        };
        let end = self.end.min(text.len());
        let after = text[end..].matches('\n').count();
        // Some blocks end before the end of their last line.
        let in_line = end > 0 && !text[..end].ends_with('\n');
        ends && after > usize::from(in_line)
    }
}

impl OpenTable {
    fn grid(&self, chrome: Chrome) -> Grid<'_> {
        Grid {
            align: &self.align,
            widths: &self.widths,
            indent: 0,
            border: chrome.faint,
        }
    }

    fn draw(&self, rows: &[TableCells], chrome: Chrome) -> Vec<Logical> {
        let grid = self.grid(chrome);
        let mut out = Vec::new();
        for row in rows {
            grid.row(row, &mut out);
        }
        out
    }
}

impl OpenFence {
    fn push_line(&mut self, line: &str) {
        let spans = code_line(&mut self.highlighter, line, self.chrome);
        #[cfg(test)]
        {
            self.highlighted += 1;
        }
        for row in self.frame.rows(&spans) {
            self.body.push(to_line(row, self.base));
        }
    }

    fn preview_into(&self, out: &mut Vec<Line<'static>>) {
        let line = self.pending.strip_suffix('\r').unwrap_or(&self.pending);
        // The parser does not emit a final line that is only up to three
        // spaces wide at the end of the document; it waits for the line to
        // complete first.
        if line.len() <= 3 && line.chars().all(|ch| ch == ' ') {
            return;
        }
        let spans = code_line(&mut self.highlighter.clone(), line, self.chrome);
        for row in self.frame.rows(&spans) {
            out.push(to_line(row, self.base));
        }
    }
}

fn fence_open_line(line: &str) -> Option<(char, usize, String)> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let marker @ ('`' | '~') = trimmed.chars().next()? else {
        return None;
    };
    let run = trimmed.chars().take_while(|ch| *ch == marker).count();
    if run < 3 {
        return None;
    }
    let info = trimmed[run..].trim();
    if marker == '`' && info.contains('`') {
        return None;
    }
    Some((marker, run, info.to_owned()))
}

fn is_fence_close(line: &str, marker: char, len: usize) -> bool {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return false;
    }
    if !trimmed.starts_with(marker) {
        return false;
    }
    let run = trimmed.chars().take_while(|ch| *ch == marker).count();
    run >= len && trimmed[run..].trim().is_empty()
}

pub(crate) fn syntaxes() -> &'static SyntaxSet {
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
            row.break_row(gap_width);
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
    /// this one started unless the line named a column. `gap` is how many spaces are not
    /// drawn for it.
    fn break_row(&mut self, gap: usize) {
        self.current.push(crate::rows::goes_on(gap));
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
        for (ch, width) in crate::cells::steps(&span.content) {
            if self.used > 0 && self.used + width > self.room {
                if !piece.is_empty() {
                    self.current
                        .push(Span::styled(std::mem::take(&mut piece), style));
                }
                self.break_row(0);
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
    text.map(crate::cells::width).sum()
}

#[cfg(test)]
mod tests;

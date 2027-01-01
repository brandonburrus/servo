//! What each cell of a drawing is part of, and the outlines Servo draws in place of
//! the renderer's.
//!
//! The renderer says of a cell only that it is a node's border, a line, or text. The
//! kind of a node is read back from the border around it, which is also where the
//! slanted corners are: `╱` and `╲` run from corner to corner of their cell, so they
//! never meet the lines beside them.

use ratatui::style::Modifier;
use vt_mermaid::{Canvas, Emphasis, GlyphSet, Paint, Role};

use servo_agent_plugin_sdk::palette::Code;

use super::labels::Labels;
use super::members::Members;
use crate::cells;

/// What a piece of a diagram is, which decides its tone.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Part {
    /// Text outside a node's name, and the space between things.
    Text,
    /// A line between nodes, its arrow heads, and the border of a node.
    Line,
    /// The frame around a group of nodes, or around a note.
    Group,
    /// The name of a group, a section, or a branch.
    GroupTitle,
    /// The name of a plain node: a box, a state, a participant, a class.
    Step,
    /// The name of a node that asks something.
    Decision,
    /// Where a flow starts or ends.
    Terminal,
    /// A database.
    Store,
    /// A node of any other shape.
    Other,
    /// Text a label marks as code.
    Code,
    /// A word of a class's member or an entity's attribute, as a snippet has it.
    Syntax(Code),
    /// The bar of a task that is done.
    Done,
    /// The bar of a task under way.
    Active,
    /// The bar of a critical task.
    Critical,
    /// One of several things that only their tone tells apart, from 0 to 5.
    Series(u8),
    /// A bar right under another one of its series, and how much darker it is, from 0 to
    /// [`super::kinds::SHADES`].
    Shaded(u8, u8),
    /// A word that says that something went well, such as `valid`.
    Good,
    /// A word that says that something went wrong, or a request that removes something.
    Bad,
    /// A word that asks for care, such as `retry`.
    Caution,
    /// A request that only reads.
    Info,
}

/// Neighbouring cells of one row that are drawn alike.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Piece {
    pub text: String,
    pub part: Part,
    pub emphasis: Modifier,
    /// The bar that it is drawn across, which goes on behind it.
    pub behind: Option<Part>,
}

/// One column of one row.
#[derive(Clone)]
pub(super) struct Cell {
    /// The character and what combines with it. Empty in the second column of a wide
    /// one.
    pub(super) text: String,
    pub(super) role: Role,
    pub(super) part: Part,
    pub(super) emphasis: Modifier,
    /// Whether it belongs to a node with an outline.
    pub(super) framed: bool,
    /// Whether it is inside of a node's outline, or on it.
    pub(super) inside: bool,
    /// The bar that it is drawn across.
    pub(super) behind: Option<Part>,
}

impl Cell {
    pub(super) fn new(text: String, part: Part, emphasis: Modifier) -> Self {
        Self {
            text,
            role: Role::Plain,
            part,
            emphasis,
            framed: false,
            inside: false,
            behind: None,
        }
    }

    pub(super) fn blank() -> Self {
        Self::new(" ".to_owned(), Part::Text, Modifier::empty())
    }

    pub(super) fn glyph(&self) -> char {
        self.text.chars().next().unwrap_or(' ')
    }

    fn is_border(&self) -> bool {
        self.role == Role::Node && self.glyph() != ' '
    }

    fn set(&mut self, glyph: char) {
        self.text.clear();
        self.text.push(glyph);
    }
}

/// A node's border, by its first and last columns and rows.
#[derive(Clone, Copy)]
struct Outline {
    left: usize,
    right: usize,
    top: usize,
    bottom: usize,
}

/// The rows of `canvas`, with every node's kind known, every slant rounded, and its
/// `labels` put back, and the texts of `under` below. `None` when a label is not whole.
pub(super) fn pieces(
    canvas: &Canvas<Paint>,
    labels: Option<&Labels>,
    members: Option<Members>,
    under: &[String],
) -> Option<Vec<Vec<Piece>>> {
    let mut grid = cells(canvas);
    let mut found: Vec<Outline> = Vec::new();
    for top in 0..grid.len() {
        for left in 0..grid[top].len() {
            let inside = |node: &Outline| {
                (node.left..=node.right).contains(&left) && (node.top..=node.bottom).contains(&top)
            };
            if found.iter().any(inside) {
                continue;
            }
            if let Some(node) = outline_at(&grid, left, top) {
                draw_node(&mut grid, node, labels, members);
                found.push(node);
            }
        }
    }
    for cell in grid.iter_mut().flatten() {
        if matches!(cell.role, Role::Edge | Role::Group) || !cell.framed {
            cell.set_rounded();
        }
    }
    grid.extend(super::numbered::cells(under));
    if let Some(labels) = labels {
        labels.restore(&mut grid)?;
    }
    grid.iter_mut().for_each(|row| tone_words(row));
    Some(grid.into_iter().map(joined).collect())
}

impl Cell {
    /// Put `glyph` in place of a bracket or a slant. A line that joins the side stays.
    fn close(&mut self, glyph: char) {
        if matches!(self.glyph(), '(' | ')' | '<' | '>' | '╱' | '╲') {
            self.set(glyph);
        }
    }

    /// Round a corner of a line or a frame, and give a mark its full size.
    fn set_rounded(&mut self) {
        let glyph = match self.glyph() {
            '┌' => '╭',
            '┐' => '╮',
            '└' => '╰',
            '┘' => '╯',
            '▴' => '▲',
            '▸' => '▶',
            '▾' => '▼',
            '◂' => '◀',
            '▵' => '△',
            '▹' => '▷',
            '▿' => '▽',
            '◃' => '◁',
            '⬦' => '◇',
            '⬥' => '◆',
            '⬤' => '●',
            _ => return,
        };
        self.set(glyph);
    }
}

fn cells(canvas: &Canvas<Paint>) -> Vec<Vec<Cell>> {
    canvas
        .rows(GlyphSet::Unicode)
        .map(|runs| {
            let mut row: Vec<Cell> = Vec::new();
            for run in runs {
                let role = run.role.role;
                let emphasis = emphasis_of(run.emphasis);
                for glyph in cells::clusters(&run.text) {
                    let width = cells::width(glyph);
                    if width == 0 {
                        if let Some(before) = row.iter_mut().rfind(|cell| !cell.text.is_empty()) {
                            before.text.push_str(glyph);
                        }
                        continue;
                    }
                    let cell = Cell {
                        text: glyph.to_owned(),
                        role,
                        part: part_of(role, glyph.chars().next().unwrap_or(' ')),
                        emphasis,
                        framed: role != Role::Node,
                        inside: false,
                        behind: None,
                    };
                    let rest = Cell {
                        text: String::new(),
                        ..cell.clone()
                    };
                    row.push(cell);
                    row.extend(std::iter::repeat_n(rest, width - 1));
                }
            }
            row
        })
        .collect()
}

/// What a cell is before it is known which node it belongs to.
fn part_of(role: Role, glyph: char) -> Part {
    match role {
        Role::Edge => Part::Line,
        Role::Group if glyph.is_alphanumeric() => Part::GroupTitle,
        Role::Group => Part::Group,
        Role::Code => Part::Code,
        Role::Done => Part::Done,
        Role::Active => Part::Active,
        Role::Critical => Part::Critical,
        // A dot where a state diagram starts or ends.
        Role::Node if matches!(glyph, '⬤' | '◉') => Part::Terminal,
        Role::Node if glyph == '⬥' => Part::Decision,
        // The border of a node is as quiet as the lines. The kind is in its name's tone.
        Role::Node => Part::Line,
        _ => Part::Text,
    }
}

fn emphasis_of(emphasis: Emphasis) -> Modifier {
    [
        (emphasis.is_bold(), Modifier::BOLD),
        (emphasis.is_italic(), Modifier::ITALIC),
        (emphasis.is_strikethrough(), Modifier::CROSSED_OUT),
        (emphasis.is_underline(), Modifier::UNDERLINED),
    ]
    .into_iter()
    .filter(|(set, _)| *set)
    .fold(Modifier::empty(), |all, (_, one)| all | one)
}

/// The border whose top left corner is at this cell, if one is.
fn outline_at(grid: &[Vec<Cell>], left: usize, top: usize) -> Option<Outline> {
    let border = |x: usize, y: usize| {
        grid.get(y)
            .and_then(|row| row.get(x))
            .filter(|cell| cell.is_border())
            .map(Cell::glyph)
    };
    if !matches!(border(left, top)?, '┌' | '┏' | '╭' | '╱' | '╲') {
        return None;
    }
    let mut right = left + 1;
    while !matches!(border(right, top)?, '┐' | '┓' | '╮' | '╱' | '╲') {
        right += 1;
    }
    let mut bottom = top + 1;
    // A slanted side has the same characters as a corner, but a space beside them.
    while !(matches!(border(left, bottom)?, '└' | '┗' | '╰' | '╱' | '╲')
        && border(left + 1, bottom).is_some())
    {
        bottom += 1;
    }
    Some(Outline {
        left,
        right,
        top,
        bottom,
    })
}

/// Give a node's cells its kind, and redraw its slants.
fn draw_node(
    grid: &mut [Vec<Cell>],
    node: Outline,
    labels: Option<&Labels>,
    members: Option<Members>,
) {
    let Outline {
        left,
        right,
        top,
        bottom,
    } = node;
    let glyph = |x: usize, y: usize| grid[y].get(x).map_or(' ', Cell::glyph);
    let rule = (top + 1..bottom).find(|y| glyph(left, *y) == '├' && glyph(left + 1, *y) == '─');
    let side = glyph(left, top.midpoint(bottom));
    let slanted = |glyph: char| matches!(glyph, '╱' | '╲');
    let part = match (glyph(left, top), glyph(right, top)) {
        ('╱', '╲') if side == '│' || side == '┤' => Part::Decision,
        (one, other) if slanted(one) || slanted(other) => Part::Other,
        ('╭', _) if side == '(' => Part::Terminal,
        ('╭', _) if rule == Some(top + 1) => Part::Store,
        ('┌', _) if glyph(left + 1, top) == '┬' && glyph(left + 1, top + 1) == '│' => {
            Part::Other
        }
        _ => Part::Step,
    };
    // Every outline that is not a plain box is one closed line with round corners.
    // The kind of the node is in the tone of its name.
    if part == Part::Decision || part == Part::Terminal || slanted(glyph(left, top)) {
        for row in &mut grid[top + 1..bottom] {
            for (x, cell) in row.iter_mut().enumerate().take(right + 1).skip(left) {
                if cell.role == Role::Node {
                    // The second bracket of a double circle has no line to join.
                    let inner = x != left && x != right;
                    cell.close(if inner { ' ' } else { '│' });
                }
            }
        }
        for (x, y, corner) in [
            (left, top, '╭'),
            (right, top, '╮'),
            (left, bottom, '╰'),
            (right, bottom, '╯'),
        ] {
            grid[y][x].set(corner);
        }
    }
    let inside = grid[top..=bottom]
        .iter()
        .flat_map(|row| &row[left.min(row.len())..row.len().min(right + 1)]);
    let own = inside.into_iter().find_map(|cell| labels?.node_of(cell));
    let part = own.unwrap_or(part);
    // Below the rule of a class or an entity are its members, not its name.
    let name_ends = rule
        .filter(|_| own.is_some() || part == Part::Step)
        .unwrap_or(bottom);
    for (y, row) in grid.iter_mut().enumerate().take(bottom + 1).skip(top) {
        // What a class is, over its name.
        let says_kind = (left + 1..right)
            .map(|x| row[x].glyph())
            .find(|glyph| *glyph != ' ')
            == Some('«');
        let tone = if says_kind { Part::Line } else { part };
        for cell in row.iter_mut().take(right + 1).skip(left) {
            cell.framed = true;
            cell.inside = true;
            if cell.role == Role::Label && y < name_ends {
                cell.part = tone;
            }
        }
        // The labels that Servo wrote have their own tones.
        if let Some(members) = members.filter(|_| labels.is_none() && y > name_ends) {
            tone_members(&mut row[left + 1..right], members);
        }
    }
}

/// Give one row of a node, without its sides, the tones of what the node lists.
fn tone_members(row: &mut [Cell], members: Members) {
    // The rule between two sections, or the bottom of the node.
    if row.iter().any(|cell| cell.role == Role::Node) {
        return;
    }
    let mut glyphs: Vec<char> = Vec::new();
    for cell in row.iter() {
        // The second column of a wide character goes on with the word that it is in.
        let glyph = if cell.text.is_empty() {
            glyphs.last().copied()
        } else {
            None
        };
        glyphs.push(glyph.unwrap_or_else(|| cell.glyph()));
    }
    for (cell, part) in row.iter_mut().zip(members.parts(&glyphs)) {
        cell.part = part;
    }
}

/// Give the words that say something by themselves their tone, outside of the nodes.
fn tone_words(row: &mut [Cell]) {
    let is_text = |cell: &Cell| {
        !cell.inside && matches!(cell.part, Part::Text | Part::GroupTitle | Part::Group)
    };
    // What is no text ends a word, so a word is not read across a line.
    let glyphs: Vec<char> = row
        .iter()
        .map(|cell| if is_text(cell) { cell.glyph() } else { '│' })
        .collect();
    // Two spaces part one text from the next.
    let mut start = 0;
    while start < glyphs.len() {
        let rest = &glyphs[start..];
        let ends = |at: &usize| rest[*at] == '│' || rest[*at..].starts_with(&[' ', ' ']);
        let end = start + (0..rest.len()).find(ends).unwrap_or(rest.len());
        for (from, to, part) in super::words::toned(&glyphs[start..end]) {
            for cell in &mut row[start + from..start + to] {
                if cell.part != Part::Text {
                    cell.emphasis |= Modifier::BOLD;
                }
                cell.part = part;
            }
        }
        start = end + 1;
    }
}

/// A row's cells with neighbours that are drawn alike put together, and without the
/// spaces at its end.
pub(super) fn joined(mut row: Vec<Cell>) -> Vec<Piece> {
    while row.last().is_some_and(|cell| cell.text == " ") {
        row.pop();
    }
    let mut pieces: Vec<Piece> = Vec::new();
    for cell in row {
        match pieces.last_mut() {
            Some(last)
                if last.part == cell.part
                    && last.emphasis == cell.emphasis
                    && last.behind == cell.behind =>
            {
                last.text.push_str(&cell.text);
            }
            _ => pieces.push(Piece {
                text: cell.text,
                part: cell.part,
                emphasis: cell.emphasis,
                behind: cell.behind,
            }),
        }
    }
    pieces
}

//! What is behind a row, as the lines of the screen it takes.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use serde::Deserialize;
use serde::de::{Deserializer, MapAccess, SeqAccess, Visitor};
use servo_agent_plugin_sdk::palette::{Palette, Role};
use servo_agent_plugin_sdk::{
    ChangeStatus, FileDiff, LineCounts, PageAct, PagePart, Sheet, SnippetSpan,
};

use crate::changed::{Body, MOST_COLORED};
use crate::highlight::{self, Styled};
use crate::list::{cells, fit, mid};
use crate::markdown::{self, Chrome};
use crate::pager::{TAB, UNKNOWN, one_line, spell, wrap};
use crate::palette_style::PaletteStyle;
use crate::snippets;

/// The least a name has beside what it names, so that a short list of them does not
/// stand closer than a long one.
const NAMES: usize = 13;

/// The name of a field of a record.
const KEYS: usize = 22;

/// What is before a line that belongs to the one over it.
const BLOCK: &str = "│ ";

/// The tone of a heading. No text, field, or link that stands under one has it.
pub(super) const HEADED: Role = Role::Steer;

/// How a stretch of a line is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Ink {
    pub(super) role: Role,
    pub(super) bold: bool,
    /// How Markdown has it, which takes the place of both.
    pub(super) drawn: Option<Style>,
    /// The tag of the address it leads to.
    pub(super) link: Option<Color>,
}

impl Ink {
    pub(super) fn style(self, palette: &Palette) -> Style {
        let mut style = match self.drawn {
            Some(drawn) => return drawn,
            None => palette.style(self.role),
        };
        if self.bold {
            style = style.add_modifier(Modifier::BOLD);
        }
        match self.link {
            Some(link) => style
                .add_modifier(Modifier::UNDERLINED)
                .underline_color(link),
            None => style,
        }
    }
}

pub(super) const fn ink(role: Role) -> Ink {
    Ink {
        role,
        bold: false,
        drawn: None,
        link: None,
    }
}

pub(super) const fn bold(role: Role) -> Ink {
    Ink {
        bold: true,
        ..ink(role)
    }
}

/// The rule that takes a heading of `said` cells to the edge. A time that stands there alone
/// has none, for it would lie right under the edge of the box.
pub(super) fn rule(said: usize, width: usize) -> (String, Ink) {
    let room = width.saturating_sub(said + 1);
    let line = match room {
        0 => String::new(),
        room if said == 0 => " ".repeat(room + 1),
        room => format!(" {}", "─".repeat(room)),
    };
    (line, ink(Role::Faint))
}

/// The stretches of one line.
pub(super) type Strip = Vec<(String, Ink)>;

/// What following a line does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Act {
    /// Go to a sheet of a row, or of this one.
    Go(Option<usize>, Option<Sheet>),
    /// Open or close the part at this place among the parts.
    Turn(Vec<usize>),
    /// Look at the rows this one is among.
    Into,
    /// Have the command do it, which is called this.
    Tell(PageAct, String),
}

#[derive(Clone, Debug)]
pub(super) struct Target {
    pub(super) line: usize,
    pub(super) act: Act,
}

/// The lines that a file's changed lines take. They are drawn as they come into view, since
/// a file can have more of them than anybody scrolls through.
#[derive(Clone, Debug)]
pub(super) struct Changed {
    pub(super) lines: Range<usize>,
    pub(super) width: usize,
    pub(super) body: Arc<Body>,
}

/// The parts of a sheet, made ready to lay out. It is made where the parts are read, because
/// colouring a long file takes longer than a frame has.
#[derive(Clone, Debug, Default)]
pub(crate) struct Read {
    pub(super) parts: Vec<PagePart>,
    /// The changed lines of the files among them, by their place.
    bodies: HashMap<Vec<usize>, Arc<Body>>,
    /// The lines of the code among them, by its place.
    code: HashMap<Vec<usize>, Arc<Vec<Code>>>,
}

/// A line of code, and its colors where it has any.
type Code = (String, Colors);

/// The colors of a line of code.
#[derive(Clone, Debug)]
enum Colors {
    None,
    Known(Vec<Styled>),
    /// Those of the plugin whose text it is, and the tone of its name.
    Own(Vec<SnippetSpan>, Role),
}

impl Read {
    pub(crate) fn of(parts: Vec<PagePart>) -> Self {
        let mut read = Self::default();
        read.parts = ready(parts, &mut Vec::new(), &mut read);
        read
    }

    pub(super) fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }
}

/// `parts` with everything a terminal would act on spelled out, and the files among them
/// taken into the bodies of `read`, and the code into its code.
fn ready(parts: Vec<PagePart>, path: &mut Vec<usize>, read: &mut Read) -> Vec<PagePart> {
    let mut made = Vec::with_capacity(parts.len());
    for (at, part) in parts.into_iter().enumerate() {
        path.push(at);
        made.push(match part {
            PagePart::Diff {
                path: file, diff, ..
            } => {
                read.bodies
                    .insert(path.clone(), Arc::new(Body::of(&file, diff)));
                // The lines are in the body now.
                let diff = FileDiff::Hunks { hunks: Vec::new() };
                PagePart::Diff {
                    path: file,
                    diff,
                    file: None,
                }
            }
            PagePart::Fold {
                name,
                preview,
                size,
                new,
                open,
                parts,
            } => PagePart::Fold {
                name,
                preview,
                size,
                new,
                open,
                parts: ready(parts, path, read),
            },
            PagePart::Text {
                text,
                marker,
                language: Some(language),
            } => {
                read.code
                    .insert(path.clone(), Arc::new(colored(&spell(&text), &language)));
                // The text is in the code now, exactly as it is.
                spelled(PagePart::Text {
                    text: String::new(),
                    marker,
                    language: Some(language),
                })
            }
            PagePart::Source {
                text,
                language,
                line,
            } => {
                let spelled = spell(&text);
                let code = colored(&spelled, language.as_deref().unwrap_or_default());
                read.code.insert(path.clone(), Arc::new(code));
                // The text stays for whoever copies it.
                PagePart::Source {
                    text,
                    language,
                    line,
                }
            }
            other => spelled(other),
        });
        path.pop();
    }
    made
}

/// The lines of `text`, with the colors of `language` unless it is too long to be read by them.
fn colored(text: &str, language: &str) -> Vec<Code> {
    let lines = text.lines().map(|line| line.replace('\t', TAB));
    let lines: Vec<_> = lines.collect();
    if lines.len() > MOST_COLORED {
        return lines.into_iter().map(|line| (line, Colors::None)).collect();
    }
    let whole = lines.join("\n");
    if let Some(known) = snippets::read(&whole, &lines) {
        let own = known.lines.into_iter();
        let own = own.map(|line| Colors::Own(line, known.tone));
        return lines.into_iter().zip(own).collect();
    }
    let colors = highlight::lines(markdown::syntaxes(), language, &lines);
    let colors = colors.into_iter();
    let colors = colors.map(|line| line.map_or(Colors::None, Colors::Known));
    lines.into_iter().zip(colors).collect()
}

/// Where a field stands.
#[derive(Clone, Copy)]
struct Columns {
    /// The cells its name has.
    names: usize,
    indent: usize,
    width: usize,
}

/// Lines, and which of them lead somewhere.
#[derive(Clone, Debug, Default)]
pub(super) struct Layout {
    pub(super) lines: Vec<Strip>,
    pub(super) targets: Vec<Target>,
    pub(super) changed: Vec<Changed>,
    /// The line that a file is opened at.
    pub(super) start: Option<usize>,
}

/// How to lay parts out.
pub(super) struct Way<'a> {
    pub(super) width: usize,
    /// Whether everything that opens is open.
    pub(super) all: bool,
    /// The ones that are the other way than they came, or than `all` says.
    pub(super) turned: &'a HashSet<Vec<usize>>,
    /// Whether a record is its line rather than laid out.
    pub(super) lines: bool,
    /// What Markdown is drawn in.
    pub(super) chrome: Chrome,
    /// What was made of the files among the parts.
    pub(super) read: &'a Read,
}

impl Layout {
    pub(super) fn of(way: &Way<'_>) -> Self {
        let mut layout = Self::default();
        layout.parts(&way.read.parts, way, &mut Vec::new());
        layout
    }

    pub(super) fn push(&mut self, strip: Strip) {
        self.lines.push(strip);
    }

    fn blank(&mut self) {
        let ends = |changed: &Changed| changed.lines.end == self.lines.len();
        if self.lines.last().is_some_and(|line| !line.is_empty())
            || self.changed.last().is_some_and(ends)
        {
            self.push(Vec::new());
        }
    }

    pub(super) fn target(&mut self, act: Act) {
        self.targets.push(Target {
            line: self.lines.len(),
            act,
        });
    }

    fn parts(&mut self, parts: &[PagePart], way: &Way<'_>, path: &mut Vec<usize>) {
        let width = way.width.max(1);
        // Fields that follow each other share the column of their names, and bars do too.
        let names = |here: &dyn Fn(&PagePart) -> Option<usize>, at: usize| {
            let run = parts[..at].iter().rev().map_while(here);
            let run = run.chain(parts[at..].iter().map_while(here));
            (run.max().unwrap_or(0) + 2)
                .max(NAMES)
                .min((width / 2).max(1))
        };
        for (at, part) in parts.iter().enumerate() {
            // A way to somewhere else is not the start of what is said here.
            let link = |part: &PagePart| matches!(part, PagePart::Link { .. });
            if !link(part) && parts[..at].last().is_some_and(link) {
                self.blank();
            }
            match part {
                PagePart::Text { text, marker, .. } => {
                    if let Some(marker) = marker {
                        self.push(vec![(fit(marker, width), ink(Role::Dim))]);
                    }
                    path.push(at);
                    match way.read.code.get(path) {
                        Some(code) => self.code(code, width, way.chrome, None),
                        None => self.prose(text, width, ink(Role::Prose)),
                    }
                    path.pop();
                }
                PagePart::Source { line, .. } => {
                    path.push(at);
                    if let Some(code) = way.read.code.get(path) {
                        self.code(code, width, way.chrome, Some(line.unwrap_or(0)));
                    }
                    path.pop();
                }
                PagePart::Note { text } | PagePart::KeyHint { text } => {
                    self.prose(text, width, ink(Role::Faint));
                }
                PagePart::Markdown { text } => self.markdown(text, width, way.chrome),
                PagePart::Spans { spans } => {
                    let strip = spans.iter().map(|span| {
                        let ink = Ink {
                            link: span.link.as_deref().and_then(crate::links::tag),
                            ..ink(span.role)
                        };
                        (one_line(&span.text), ink)
                    });
                    self.flow(strip.collect(), width);
                }
                PagePart::Rule => self.push(vec![("─".repeat(width), ink(Role::Faint))]),
                PagePart::Heading {
                    text,
                    note,
                    tone,
                    counts,
                } => {
                    self.blank();
                    let counts = counts.map(counted).unwrap_or_default();
                    self.heading(text, note.as_deref(), &counts, *tone, width);
                }
                PagePart::Field { name, value, tone } => {
                    let named = |part: &PagePart| match part {
                        PagePart::Field { name, .. } => Some(cells(name)),
                        _ => None,
                    };
                    self.field(
                        name,
                        value,
                        ink(*tone),
                        Columns {
                            names: names(&named, at),
                            indent: 0,
                            width,
                        },
                    );
                }
                PagePart::Command { text } => {
                    self.hanging(&[("$ ".to_owned(), ink(Role::Accent))], text, width);
                }
                PagePart::Output { text } => {
                    self.prose(&spell(&uncoloured(text)), width, ink(Role::Dim));
                }
                PagePart::Preview { title, text } => self.preview(title, text, width),
                PagePart::Bar {
                    name,
                    fill,
                    value,
                    tone,
                } => {
                    let named = |part: &PagePart| match part {
                        PagePart::Bar { name, .. } => Some(cells(name)),
                        _ => None,
                    };
                    let valued = |part: &PagePart| match part {
                        PagePart::Bar { value, .. } => Some(cells(value)),
                        _ => None,
                    };
                    let run = parts[..at].iter().rev().map_while(valued);
                    let run = run.chain(parts[at..].iter().map_while(valued));
                    let values = run.max().unwrap_or(0);
                    let name = one_line(name);
                    let names = names(&named, at);
                    let room = width.saturating_sub(names + values + 2);
                    self.push(vec![
                        (pad(&fit(&name, names - 1), names), ink(Role::Faint)),
                        (bar(fill, room), ink(*tone)),
                        (format!("  {value:>values$}"), ink(Role::Prose)),
                    ]);
                }
                PagePart::Link { text, row, sheet } => {
                    self.target(Act::Go(*row, *sheet));
                    self.push(vec![(fit(&one_line(text), width), ink(Role::Accent))]);
                }
                PagePart::Entry {
                    mark,
                    name,
                    text,
                    value,
                    action,
                    id,
                    label,
                } => {
                    let named = |part: &PagePart| match part {
                        PagePart::Entry { name, .. } => Some(cells(&one_line(name))),
                        _ => None,
                    };
                    let run = parts[..at].iter().rev().map_while(named);
                    let run = run.chain(parts[at..].iter().map_while(named));
                    let names = run.max().unwrap_or(0) + 2;
                    let act = PageAct::new(action, vec![id.clone()]);
                    self.target(Act::Tell(act, one_line(label)));
                    let value = one_line(value);
                    let room = width.saturating_sub(names + 4 + cells(&value));
                    let text = pad(&fit(&one_line(text), room), room);
                    self.push(vec![
                        (
                            format!("{} ", fit(&one_line(&mark.text), 1)),
                            ink(mark.tone),
                        ),
                        (pad(&one_line(name), names), ink(Role::Prose)),
                        (format!("{text}  "), ink(Role::Dim)),
                        (value, ink(Role::Prose)),
                    ]);
                }
                PagePart::Record {
                    seq,
                    kind,
                    clock,
                    json,
                } => self.record(*seq, kind, clock, json.as_deref(), way),
                PagePart::Fold {
                    name,
                    preview,
                    size,
                    new,
                    open,
                    parts,
                } => {
                    path.push(at);
                    let open = (*open || way.all) != way.turned.contains(path);
                    self.target(Act::Turn(path.clone()));
                    self.push(fold(name, preview, size, *new, open, width));
                    if open {
                        self.inside(parts, way, path);
                    }
                    path.pop();
                }
                PagePart::File {
                    path,
                    status,
                    note,
                    counts,
                } => {
                    let named = |part: &PagePart| match part {
                        PagePart::File { path, note, .. } => Some((cells(path), cells(note))),
                        _ => None,
                    };
                    let run = parts[..at].iter().rev().map_while(named);
                    let run = run.chain(parts[at..].iter().map_while(named));
                    let columns = run.fold((0, 0), |(paths, notes), (path, note)| {
                        (paths.max(path), notes.max(note))
                    });
                    self.push(file(path, *status, note, *counts, columns, width));
                }
                PagePart::Diff { .. } => {
                    path.push(at);
                    if let Some(body) = way.read.bodies.get(path) {
                        self.changed_lines(body, width);
                    }
                    path.pop();
                }
                // A kind of part a later SDK adds.
                _ => self.prose(UNKNOWN, width, ink(Role::Dim)),
            }
        }
    }

    /// The parts of one that is open, under it.
    fn inside(&mut self, parts: &[PagePart], way: &Way<'_>, path: &mut Vec<usize>) {
        let mut inner = Self::default();
        let way = Way {
            width: way.width.saturating_sub(cells(BLOCK)).max(1),
            ..*way
        };
        inner.parts(parts, &way, path);
        let from = self.lines.len();
        for mut changed in inner.changed {
            changed.lines = changed.lines.start + from..changed.lines.end + from;
            self.changed.push(changed);
        }
        for target in inner.targets {
            self.targets.push(Target {
                line: target.line + from,
                act: target.act,
            });
        }
        for mut line in inner.lines {
            line.insert(0, (BLOCK.to_owned(), ink(Role::Faint)));
            self.push(line);
        }
        self.push(Vec::new());
    }

    fn prose(&mut self, text: &str, width: usize, ink: Ink) {
        for line in wrap(text, width) {
            self.push(vec![(line, ink)]);
        }
    }

    /// A box as wide as the page, with the lines of `text` cut to what fits.
    fn preview(&mut self, title: &str, text: &str, width: usize) {
        let edge = ink(Role::Faint);
        let room = width.saturating_sub(4);
        if room < 4 {
            return self.prose(&spell(&uncoloured(text)), width, ink(Role::Dim));
        }
        let title = fit(&one_line(title), room.saturating_sub(2));
        let line = "─".repeat(width.saturating_sub(cells(&title) + 5));
        self.push(vec![
            ("╭─ ".to_owned(), edge),
            (title, ink(Role::Dim)),
            (format!(" {line}╮"), edge),
        ]);
        for line in spell(&uncoloured(text)).lines() {
            self.push(vec![
                ("│ ".to_owned(), edge),
                (pad(&fit(line, room), room), ink(Role::Dim)),
                (" │".to_owned(), edge),
            ]);
        }
        self.push(vec![(
            format!("╰{}╯", "─".repeat(width.saturating_sub(2))),
            edge,
        )]);
    }

    /// Code, broken where other text is, each line of it in its colors. With `opened` there is a
    /// number before each line, and the one with that number stands out.
    fn code(&mut self, code: &[Code], width: usize, chrome: Chrome, opened: Option<usize>) {
        let digits = opened.map(|_| code.len().to_string().len());
        // There is no room for numbers where they would leave none for the code.
        let digits = digits.filter(|digits| width >= digits + 2 + NAMES);
        let width = width - digits.map_or(0, |digits| digits + 2);
        for (at, (line, colors)) in code.iter().enumerate() {
            let is_opened = opened == Some(at + 1);
            if is_opened {
                self.start = Some(self.lines.len());
            }
            let mut number = digits.map(|digits| {
                let tone = if is_opened { Role::Steer } else { Role::Faint };
                (format!("{:>digits$}  ", at + 1), ink(tone))
            });
            let mut numbered = |strip: Strip| -> Strip {
                let blank = digits.map(|digits| (" ".repeat(digits + 2), ink(Role::Faint)));
                number.take().or(blank).into_iter().chain(strip).collect()
            };
            let spans = match colors {
                Colors::None => vec![Span::raw(line.clone())],
                Colors::Known(colors) => markdown::styled_spans(colors, chrome),
                Colors::Own(colors, tone) => snippets::spans(colors, *tone, chrome),
            };
            let strip = spans.into_iter().map(|span| {
                let drawn = Some(chrome.prose.patch(span.style));
                let ink = Ink {
                    drawn,
                    ..ink(Role::Prose)
                };
                (span.content.into_owned(), ink)
            });
            self.flow_with(strip.collect(), width, &mut numbered);
        }
    }

    /// One line, broken where other text is, with each stretch of it in its own ink.
    fn flow(&mut self, strip: Strip, width: usize) {
        self.flow_with(strip, width, &mut |row| row);
    }

    /// [`Layout::flow`], with what `begin` puts before each row.
    fn flow_with(&mut self, strip: Strip, width: usize, begin: &mut dyn FnMut(Strip) -> Strip) {
        let line: String = strip.iter().map(|(text, _)| text.as_str()).collect();
        let mut stretches = strip.into_iter();
        let mut left = stretches.next();
        for piece in wrap(&line, width) {
            let mut strip = Strip::new();
            let mut room = piece.len();
            while room > 0 {
                let Some((mut text, ink)) = left.take() else {
                    break;
                };
                match text.len() > room {
                    true => left = Some((text.split_off(room), ink)),
                    false => left = stretches.next(),
                }
                room -= text.len();
                strip.push((text, ink));
            }
            self.push(begin(strip));
        }
    }

    fn markdown(&mut self, text: &str, width: usize, chrome: Chrome) {
        for line in markdown::render(text, width, chrome) {
            let strip = line.spans.into_iter().map(|span| {
                let drawn = Some(chrome.prose.patch(line.style).patch(span.style));
                let ink = Ink {
                    drawn,
                    ..ink(Role::Prose)
                };
                (span.content.into_owned(), ink)
            });
            self.push(strip.collect());
        }
    }

    /// The lines of a file, or what is said when there are none to show.
    fn changed_lines(&mut self, body: &Arc<Body>, width: usize) {
        let Some(lines) = body.lines() else {
            return self.prose(body.said(), width, ink(Role::Dim));
        };
        let from = self.lines.len();
        let taken = lines.starts(lines.room(width), |starts| {
            starts.last().copied().unwrap_or(0)
        });
        self.lines.resize(from + taken, Vec::new());
        self.changed.push(Changed {
            lines: from..from + taken,
            width,
            body: Arc::clone(body),
        });
    }

    fn heading(
        &mut self,
        text: &str,
        note: Option<&str>,
        counts: &[(String, Ink)],
        tone: Role,
        width: usize,
    ) {
        // A heading that says nothing by its tone still never has the ink of what it heads.
        let tone = match tone {
            Role::Prose => HEADED,
            tone => tone,
        };
        let mut lines = wrap(text, width);
        let last = lines.pop().unwrap_or_default();
        for line in lines {
            self.push(vec![(line, bold(tone))]);
        }
        if !counts.is_empty() {
            let mut line = vec![(last, bold(tone))];
            if let Some(note) = note {
                line.push((format!("  {note}"), ink(Role::Dim)));
            }
            line.push((" ".to_owned(), ink(Role::Faint)));
            line.extend_from_slice(counts);
            return self.headed(line, width);
        }
        let Some(note) = note.filter(|note| !note.is_empty()) else {
            return self.headed(vec![(last, bold(tone))], width);
        };
        if cells(&last) + 2 + cells(note) <= width {
            let note = (format!("  {note}"), ink(Role::Dim));
            self.headed(vec![(last, bold(tone)), note], width);
        } else {
            self.headed(vec![(last, bold(tone))], width);
            self.prose(note, width, ink(Role::Dim));
        }
    }

    /// The last line of a heading, with a rule from its end to the edge, so that it stays a
    /// heading where there is no colour.
    fn headed(&mut self, mut line: Strip, width: usize) {
        line.push(rule(line.iter().map(|(text, _)| cells(text)).sum(), width));
        self.push(line);
    }

    /// `name` in its column, and `value` beside it.
    fn field(&mut self, name: &str, value: &str, tone: Ink, columns: Columns) {
        let Columns {
            names,
            indent,
            width,
        } = columns;
        let name = pad(&fit(&one_line(name), names - 1), names);
        let room = width.saturating_sub(indent + names).max(8);
        for (at, line) in wrap(value, room).into_iter().enumerate() {
            let before = match at {
                0 => format!("{}{name}", " ".repeat(indent)),
                _ => " ".repeat(indent + names),
            };
            self.push(vec![(before, ink(Role::Faint)), (line, tone)]);
        }
    }

    /// `text` beside `before`, the lines after the first one as far in as it.
    fn hanging(&mut self, before: &[(String, Ink)], text: &str, width: usize) {
        let taken: usize = before.iter().map(|(text, _)| cells(text)).sum();
        for (at, line) in wrap(text, width.saturating_sub(taken).max(1))
            .into_iter()
            .enumerate()
        {
            let mut strip = match at {
                0 => before.to_vec(),
                _ => vec![(" ".repeat(taken), ink(Role::Faint))],
            };
            strip.push((line, ink(Role::Prose)));
            self.push(strip);
        }
    }

    /// One record of the log, under its name.
    fn record(&mut self, seq: u64, kind: &str, clock: &str, json: Option<&str>, way: &Way<'_>) {
        let width = way.width.max(1);
        self.blank();
        let after = match clock.is_empty() {
            true => format!(" record {seq}"),
            false => format!(" {clock}  record {seq}"),
        };
        let room = width.saturating_sub(cells(&after));
        let kind = fit(&one_line(kind), room.saturating_sub(1));
        let line = rule(cells(&kind), room);
        self.push(vec![(kind, bold(HEADED)), line, (after, ink(Role::Faint))]);
        let Some(json) = json else {
            return self.prose("It is not in the log on disk", width, ink(Role::Dim));
        };
        match serde_json::from_str::<Tree>(json) {
            Ok(Tree::Map(fields)) if !way.lines => {
                for (name, value) in fields {
                    // What the line over it says.
                    if !matches!(name.as_str(), "seq" | "ts" | "type") {
                        self.value(&name, value, 0, width);
                    }
                }
            }
            // One that is no record is worth more as it is.
            _ => self.prose(&spell(json), width, ink(Role::Dim)),
        }
    }

    fn value(&mut self, name: &str, value: Tree, indent: usize, width: usize) {
        // A deeply nested value goes no further in than leaves it room.
        let indent = indent.min(width / 3);
        let mut name = name;
        let mut value = value;
        // The arguments of a call are JSON in a string, which is how the model wrote them.
        if name == "arguments_raw"
            && let Tree::Text(text) = &value
            && let Ok(read @ Tree::Map(_)) = serde_json::from_str::<Tree>(text)
        {
            (name, value) = ("arguments", read);
        }
        let title = |layout: &mut Self| {
            let title = format!("{}{}", " ".repeat(indent), spell(name));
            layout.push(vec![(fit(&title, width), ink(Role::Faint))]);
        };
        match value {
            Tree::Map(fields) if !fields.is_empty() => {
                title(self);
                for (name, value) in fields {
                    self.value(&name, value, indent + 2, width);
                }
            }
            Tree::List(items) if items.iter().any(|item| matches!(item, Tree::Map(_))) => {
                title(self);
                for (at, item) in items.into_iter().enumerate() {
                    if at > 0 {
                        self.blank();
                    }
                    match item {
                        Tree::Map(fields) => {
                            for (name, value) in fields {
                                self.value(&name, value, indent + 2, width);
                            }
                        }
                        other => self.value("", other, indent + 2, width),
                    }
                }
            }
            Tree::Text(text) if text.trim_end_matches('\n').contains('\n') => {
                title(self);
                let before = format!("{}{BLOCK}", " ".repeat(indent + 2));
                let room = width.saturating_sub(cells(&before)).max(1);
                for line in wrap(&spell(&uncoloured(text.trim_end_matches('\n'))), room) {
                    self.push(vec![
                        (before.clone(), ink(Role::Faint)),
                        (line, ink(Role::Prose)),
                    ]);
                }
            }
            leaf => {
                let (text, tone) = leaf.said();
                let names = KEYS.min(width / 2).max(2);
                self.field(
                    name,
                    &spell(&text),
                    ink(tone),
                    Columns {
                        names,
                        indent,
                        width,
                    },
                );
            }
        }
    }
}

/// The line of a part that opens.
fn fold(name: &str, preview: &str, size: &str, new: bool, open: bool, width: usize) -> Strip {
    let sign = if open { "▾ " } else { "▸ " };
    let mut after = Vec::new();
    if new {
        after.push(("New  ".to_owned(), ink(Role::Accent)));
    }
    after.push((one_line(size), ink(Role::Faint)));
    let behind: usize = after.iter().map(|(text, _)| cells(text)).sum();
    let room = width.saturating_sub(2 + behind + 2);
    let name = fit(&one_line(name), room);
    let left = room.saturating_sub(cells(&name) + 2);
    let preview = match open || left < 8 {
        true => String::new(),
        false => format!("  {}", fit(&one_line(preview), left)),
    };
    let gap = width.saturating_sub(2 + cells(&name) + cells(&preview) + behind);
    let mut strip = vec![
        (sign.to_owned(), ink(Role::Faint)),
        (name, bold(if new { Role::Prose } else { Role::Dim })),
        (preview, ink(Role::Faint)),
        (" ".repeat(gap), ink(Role::Faint)),
    ];
    strip.append(&mut after);
    strip
}

/// ` +3 -1`, without the side that is zero.
fn counted(counts: LineCounts) -> Strip {
    let mut strip = Vec::new();
    if counts.added > 0 {
        strip.push((format!(" +{}", counts.added), ink(Role::User)));
    }
    if counts.removed > 0 {
        strip.push((format!(" -{}", counts.removed), ink(Role::Alert)));
    }
    strip
}

/// The line of a changed file. `columns` are the cells that the longest name and the longest
/// note beside it take.
fn file(
    path: &str,
    status: ChangeStatus,
    note: &str,
    counts: Option<LineCounts>,
    columns: (usize, usize),
    width: usize,
) -> Strip {
    let (sign, tone) = match status {
        ChangeStatus::Added => ("+ ", Role::User),
        ChangeStatus::Deleted => ("✗ ", Role::Alert),
        ChangeStatus::Renamed => ("→ ", Role::Steer),
        _ => ("~ ", Role::Steer),
    };
    let counts = counts.map(counted).unwrap_or_default();
    let (paths, notes) = columns;
    // The room for counts of three digits each. A longer one is cut off by nothing.
    const COUNTS: usize = 10;
    let room = width.saturating_sub(2 + notes + 2 + COUNTS).max(8);
    let paths = paths.min(room);
    let mut strip = vec![
        (sign.to_owned(), ink(tone)),
        (pad(&mid(path, paths), paths), ink(Role::Prose)),
        (format!("  {}", pad(note, notes)), ink(Role::Dim)),
        (" ".to_owned(), ink(Role::Faint)),
    ];
    strip.extend(counts);
    strip
}

/// `fill` as `room` cells, where each stretch takes at least one.
fn bar(fill: &[(u16, u16)], room: usize) -> String {
    let mut drawn = vec![' '; room];
    for (from, long) in fill {
        let at = |share: usize| share * room / 1_000;
        let from_cell = at(usize::from(*from)).min(room.saturating_sub(1));
        let to = at(usize::from(*from) + usize::from(*long)).max(from_cell + 1);
        for cell in drawn.iter_mut().take(to).skip(from_cell) {
            *cell = '█';
        }
    }
    drawn.into_iter().collect()
}

pub(super) fn pad(text: &str, width: usize) -> String {
    format!("{text}{}", " ".repeat(width.saturating_sub(cells(text))))
}

/// `text` without the colours a command gave it, which say nothing once they are words.
fn uncoloured(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('\u{1b}') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let colour = after.strip_prefix('[').and_then(|codes| {
            let end = codes.find(|ch: char| !(ch.is_ascii_digit() || ch == ';' || ch == ':'))?;
            codes[end..].strip_prefix('m')
        });
        match colour {
            Some(after) => rest = after,
            None => {
                out.push('\u{1b}');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Prose of a page: spelled, with paths written from the home folder.
fn said(text: &str) -> String {
    spell(&servo_agent_plugin_sdk::tilde_said(text))
}

/// A part with everything a terminal would act on spelled out. A record and an
/// output keep theirs as they are, since that is what is copied, and are spelled where
/// they are drawn.
fn spelled(part: PagePart) -> PagePart {
    match part {
        PagePart::Text {
            text,
            marker,
            language,
        } => PagePart::Text {
            text: said(&text),
            marker: marker.map(|marker| one_line(&marker)),
            language,
        },
        PagePart::Note { text } => PagePart::Note { text: said(&text) },
        PagePart::KeyHint { text } => PagePart::KeyHint { text: said(&text) },
        PagePart::Markdown { text } => PagePart::Markdown { text: said(&text) },
        PagePart::Heading {
            text,
            note,
            tone,
            counts,
        } => PagePart::Heading {
            text: said(&text),
            note: note.map(|note| said(&note)),
            tone,
            counts,
        },
        PagePart::Field { name, value, tone } => PagePart::Field {
            name: one_line(&name),
            value: said(&value),
            tone,
        },
        PagePart::Command { text } => PagePart::Command { text: spell(&text) },
        PagePart::Bar {
            name,
            fill,
            value,
            tone,
        } => PagePart::Bar {
            name: one_line(&name),
            fill,
            value: one_line(&value),
            tone,
        },
        PagePart::File {
            path,
            status,
            note,
            counts,
        } => PagePart::File {
            path: one_line(&path),
            status,
            note: one_line(&note),
            counts,
        },
        other => other,
    }
}

/// What is copied of `parts`: the lines of the records, or the text of a body.
pub(super) fn copied(parts: &[PagePart]) -> String {
    let mut lines = Vec::new();
    for part in parts {
        match part {
            PagePart::Record {
                json: Some(json), ..
            } => lines.push(json.as_str()),
            PagePart::Output { text }
            | PagePart::Preview { text, .. }
            | PagePart::Source { text, .. } => lines.push(text),
            _ => {}
        }
    }
    lines.join("\n")
}

/// JSON with its fields in the order they were written, which `serde_json::Value` sorts.
#[derive(Clone, Debug, PartialEq)]
enum Tree {
    Map(Vec<(String, Tree)>),
    List(Vec<Tree>),
    Text(String),
    /// A number, `true`, `false` or `null`, as it is written.
    Bare(String),
}

impl Tree {
    /// What it says on one line, and how.
    fn said(&self) -> (String, Role) {
        match self {
            Self::Text(text) => {
                let hash = text.len() >= 64
                    && text
                        .trim_start_matches("sha256:")
                        .chars()
                        .all(|ch| ch.is_ascii_hexdigit());
                let tone = if hash { Role::Faint } else { Role::Prose };
                (text.trim_end_matches('\n').to_owned(), tone)
            }
            // A number this long is a hash.
            Self::Bare(text) if text.len() >= 16 => (text.clone(), Role::Faint),
            Self::Bare(text) => (text.clone(), Role::Accent),
            Self::Map(_) => ("{}".to_owned(), Role::Faint),
            Self::List(items) => {
                let items: Vec<String> = items.iter().map(|item| item.said().0).collect();
                match items.is_empty() {
                    true => ("[]".to_owned(), Role::Faint),
                    false => (items.join(", "), Role::Prose),
                }
            }
        }
    }
}

impl<'de> Deserialize<'de> for Tree {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(TreeVisitor)
    }
}

struct TreeVisitor;

impl<'de> Visitor<'de> for TreeVisitor {
    type Value = Tree;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON")
    }

    fn visit_bool<E>(self, value: bool) -> Result<Tree, E> {
        Ok(Tree::Bare(value.to_string()))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Tree, E> {
        Ok(Tree::Bare(value.to_string()))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Tree, E> {
        Ok(Tree::Bare(value.to_string()))
    }

    fn visit_f64<E>(self, value: f64) -> Result<Tree, E> {
        Ok(Tree::Bare(value.to_string()))
    }

    fn visit_unit<E>(self) -> Result<Tree, E> {
        Ok(Tree::Bare("null".to_owned()))
    }

    fn visit_str<E>(self, value: &str) -> Result<Tree, E> {
        Ok(Tree::Text(value.to_owned()))
    }

    fn visit_string<E>(self, value: String) -> Result<Tree, E> {
        Ok(Tree::Text(value))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Tree, A::Error> {
        let mut list = Vec::new();
        while let Some(item) = items.next_element()? {
            list.push(item);
        }
        Ok(Tree::List(list))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut fields: A) -> Result<Tree, A::Error> {
        let mut map = Vec::new();
        while let Some(field) = fields.next_entry()? {
            map.push(field);
        }
        Ok(Tree::Map(map))
    }
}

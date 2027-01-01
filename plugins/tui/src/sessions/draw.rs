//! How the screen is drawn: little on each row, and air between the groups.

use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_plugin_sdk::palette::{Palette, Role};
use unicode_width::UnicodeWidthStr;

use super::compose::{Compose, Folders};
use super::rows::{Group, Mark, Row};
use super::{Over, Screen, range};
use crate::app::shorten_on;
use crate::clicks::Zone;
use crate::input::Input;
use crate::keymap::{KeyAction, Keymap};
use crate::list;
use crate::palette_style::PaletteStyle;
use crate::picker;
use crate::view::{prompt_cursor, prompt_lines, spinner, wrap_guarded};
use crate::words::Words;

const MIN_WIDTH: u16 = 12;
const MIN_HEIGHT: u16 = 6;

/// A screen that is shorter gives up its blank rows, to show more sessions.
const AIRY: u16 = 14;

/// The cells of a row below which the line of a session is left out, and then its time.
const WITH_LINE: usize = 56;
const WITH_TIME: usize = 28;
/// And what is said ahead of the time.
const WITH_TAIL: usize = 40;

/// The cells between two columns.
const BETWEEN: usize = 3;

/// The cells between what is said of a session at the end of its row and the time.
const TAIL: usize = 2;

/// The most lines a notice takes.
const NOTICE: usize = 3;

/// One line of the list.
enum Drawn {
    Blank,
    Heading(String),
    Session(usize),
    /// What was found in a session, under its row.
    Said(usize),
}

/// Draw the screen over `area`, the band between the title and the status row, and say where
/// the caret goes.
pub(crate) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    screen: &Screen,
    palette: &Palette,
    keymap: &Keymap,
) -> Option<Position> {
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        return None;
    }
    frame.render_widget(Clear, area);
    // Clearing puts back the terminal's own background, which would leave a hole in a page
    // that the theme paints.
    frame.buffer_mut().set_style(area, palette.page_style());
    screen.clicks.clear();
    if let Some(compose) = &screen.compose {
        return match &compose.folders {
            Some(folders) => draw_folders(frame, area, screen, folders, palette, keymap),
            None => draw_task(frame, area, screen, compose, palette),
        };
    }
    if let Some(preview) = &screen.preview {
        let opening = match &screen.over {
            Some(Over::Opening(title)) => Some((format!("Opening {title}"), Role::Dim)),
            _ => None,
        };
        let said = opening.or_else(|| {
            let notice = screen.notice.as_ref()?;
            let role = if notice.refused {
                Role::Warn
            } else {
                Role::Dim
            };
            Some((notice.text.clone(), role))
        });
        let said = said.as_ref().map(|(text, role)| (&**text, *role));
        // It places the caret itself.
        preview.draw(frame, area, said, palette);
        return None;
    }
    if let Some(Over::Rename { was, name, .. }) = &screen.over {
        return Some(draw_rename(frame, area, was, name, palette));
    }
    let caret = draw_list(frame, area, screen, palette, keymap);
    if screen.over.is_some() {
        // What is over the list has the keyboard, and so the clicks.
        screen.clicks.clear();
    }
    if let Some(Over::More { picker, .. }) = &screen.over {
        let (area, rows) = picker::draw(frame, area, picker, palette, keymap);
        for (at, row) in rows.into_iter().enumerate() {
            screen.clicks.add_row(area, at + 1, Zone::Row(row));
        }
    }
    if let Some(Over::Delete(question)) = &screen.over
        && !question.is_short()
    {
        let answers = question.draw(frame, area, screen.now_ms, palette, keymap);
        screen.clicks.take(answers);
    }
    caret.filter(|_| screen.over.is_none())
}

pub(super) fn plain_row(width: usize, text: &str, role: Role, palette: &Palette) -> Line<'static> {
    let text = list::fit(text, width.saturating_sub(4));
    let said = vec![Span::styled(text, palette.style(role))];
    list::row(width, said, Vec::new(), false, palette)
}

/// The row of `field`, and how many cells into it the caret is. A text that is too long
/// shows the part that the caret is in.
fn field_row(width: usize, field: &Input, empty: &str, palette: &Palette) -> (Line<'static>, u16) {
    if field.is_empty() {
        return (plain_row(width, empty, Role::Faint, palette), 0);
    }
    let room = width.saturating_sub(5).max(1);
    let (text, at) = (field.text(), field.cursor());
    let mut from = 0;
    while text[from..at].width() > room {
        from += text[from..].chars().next().map_or(1, char::len_utf8);
    }
    let row = plain_row(width, &text[from..], Role::Prose, palette);
    (row, text[from..at].width() as u16)
}

fn draw_rename(
    frame: &mut Frame<'_>,
    area: Rect,
    was: &str,
    name: &Input,
    palette: &Palette,
) -> Position {
    let width = area.width as usize;
    let (field, caret) = field_row(width, name, "New name", palette);
    let blank = || plain_row(width, "", Role::Dim, palette);
    let title = format!("Rename {was}");
    let lines = vec![
        list::top(width, &title, "", palette),
        blank(),
        field,
        blank(),
        list::bottom(width, None, palette),
    ];
    frame.render_widget(Paragraph::new(lines), area);
    Position::new(area.x + 2 + caret, area.y + 2)
}

/// Draw the task of a new session, in a box that grows with it.
fn draw_task(
    frame: &mut Frame<'_>,
    area: Rect,
    screen: &Screen,
    compose: &Compose,
    palette: &Palette,
) -> Option<Position> {
    let (width, height) = (area.width as usize, area.height as usize);
    let blank = || plain_row(width, "", Role::Dim, palette);
    let mut said = notice(screen, width, palette);
    // The box has two edges and two blank rows, and what is said must leave a row to write in.
    said.truncate(height.saturating_sub(6));
    if !said.is_empty() {
        said.push(blank());
    }
    let room = width.saturating_sub(5).max(1);
    let text = compose.input().text();
    let (at, caret) = prompt_cursor(text, compose.input().cursor(), room);
    let most = height.saturating_sub(4 + said.len()).max(1);
    let first = (at + 1).saturating_sub(most);
    let mut lines = vec![list::top(width, "New session", "", palette), blank()];
    match text.is_empty() {
        true => lines.push(plain_row(width, "What should it do?", Role::Faint, palette)),
        false => {
            let rows = prompt_lines(text, room).into_iter().skip(first).take(most);
            lines.extend(rows.map(|row| plain_row(width, &row, Role::Prose, palette)));
        }
    }
    lines.push(blank());
    lines.extend(said);
    lines.push(list::bottom(width, None, palette));
    frame.render_widget(Paragraph::new(lines), area);
    let caret = Position::new(area.x + 2 + caret as u16, area.y + 2 + (at - first) as u16);
    compose.waits.is_none().then_some(caret)
}

/// Draw the folders a new session can work in.
fn draw_folders(
    frame: &mut Frame<'_>,
    area: Rect,
    screen: &Screen,
    folders: &Folders,
    palette: &Palette,
    keymap: &Keymap,
) -> Option<Position> {
    let (width, height) = (area.width as usize, area.height as usize);
    let airy = area.height >= AIRY;
    let machine = screen.machine().map(|machine| &**machine);
    let blank = || plain_row(width, "", Role::Dim, palette);
    let mut lines = vec![list::top(width, "New session \u{203a} Folder", "", palette)];
    if airy {
        lines.push(blank());
    }
    let caret_row = area.y + lines.len() as u16;
    let empty = match (folders.searching, keymap.first(KeyAction::SessionsSearch)) {
        (true, _) => "Name or path".to_owned(),
        (false, Some(key)) => format!("{} to search or type a path", key.spelled()),
        (false, None) => String::new(),
    };
    let (search, caret) = field_row(width, &folders.search, &empty, palette);
    screen.clicks.add_row(area, lines.len(), Zone::Find);
    lines.push(search);
    if airy {
        lines.push(blank());
    }
    let mut said = notice(screen, width, palette);
    said.truncate(height.saturating_sub(lines.len() + 2));
    let room = height.saturating_sub(lines.len() + said.len() + 1).max(1);
    folders.room.set(room);
    let shown = folders.shown();
    let mut window = list::Window {
        picked: folders.picked,
        first: folders.first.get(),
    };
    window.follow(|_| 1, room);
    window.first = window.first.min(shown.len().saturating_sub(room));
    folders.first.set(window.first);
    let rows = shown.iter().enumerate().skip(window.first).take(room);
    for (at, dir) in rows {
        screen.clicks.add_row(area, lines.len(), Zone::Row(at));
        let name = list::mid(&shorten_on(dir, machine), width.saturating_sub(4));
        let name = vec![Span::styled(name, palette.style(Role::Prose))];
        lines.push(list::row(
            width,
            name,
            Vec::new(),
            at == folders.picked,
            palette,
        ));
    }
    if shown.is_empty() {
        lines.push(plain_row(
            width,
            "No folder has that in its name",
            Role::Dim,
            palette,
        ));
    }
    while lines.len() + said.len() + 1 < height {
        lines.push(blank());
    }
    lines.extend(said);
    let last = (window.first + room).min(shown.len()).saturating_sub(1);
    let edge = range(window.first, last, shown.len());
    lines.push(list::bottom(width, edge, palette));
    frame.render_widget(Paragraph::new(lines), area);
    let caret = Position::new(area.x + 2 + caret, caret_row);
    folders.searching.then_some(caret)
}

/// Draw the list, and give the caret of the search while it has the keyboard.
fn draw_list(
    frame: &mut Frame<'_>,
    area: Rect,
    screen: &Screen,
    palette: &Palette,
    keymap: &Keymap,
) -> Option<Position> {
    let (width, height) = (area.width as usize, area.height as usize);
    let airy = area.height >= AIRY;
    let blank = || plain_row(width, "", Role::Dim, palette);
    let mut lines = vec![list::top_on(
        width,
        "Sessions",
        screen.machine().map(|it| &*it.name),
        palette,
    )];
    if airy {
        lines.push(blank());
    }
    let caret_row = area.y + lines.len() as u16;
    let empty = match (screen.searching, keymap.first(KeyAction::SessionsSearch)) {
        (true, _) => "Words from a title or a conversation".to_owned(),
        (false, Some(key)) => format!("{} to search", key.spelled()),
        (false, None) => String::new(),
    };
    let (mut search, caret) = field_row(width, &screen.search, &empty, palette);
    if screen.searching {
        search = scoped(width, screen, &empty, search, palette);
    }
    screen.clicks.add_row(area, lines.len(), Zone::Find);
    lines.push(search);
    if airy {
        lines.push(blank());
    }
    let mut said = notice(screen, width, palette);
    // What is said must leave a session to be seen.
    said.truncate(height.saturating_sub(lines.len() + 2));
    if airy && !said.is_empty() {
        said.insert(0, blank());
    }
    let room = height.saturating_sub(lines.len() + said.len() + 1);
    let all = listed(screen, airy);
    let first = first_line(screen, &all, room);
    let columns = Columns::of(screen, width.saturating_sub(4));
    let mut shown: Vec<usize> = Vec::new();
    for line in all.iter().skip(first).take(room) {
        if let Drawn::Session(at) | Drawn::Said(at) = line {
            screen.clicks.add_row(area, lines.len(), Zone::Row(*at));
        }
        lines.push(match line {
            Drawn::Blank => blank(),
            Drawn::Heading(text) => plain_row(width, text, Role::Dim, palette),
            Drawn::Session(at) => {
                shown.push(*at);
                let row = &screen.rows[*at];
                columns.row(row, screen, width, *at == screen.picked, palette)
            }
            Drawn::Said(at) => said_row(screen, *at, &columns.words, width, palette),
        });
    }
    screen.room.set(shown.len().max(1));
    if all.is_empty()
        && let Some(nothing) = nothing(screen, keymap)
    {
        lines.push(plain_row(width, &nothing, Role::Dim, palette));
    }
    // The box is the whole band however short the list is, so its edge stays where it is.
    while lines.len() + said.len() + 1 < height {
        lines.push(blank());
    }
    lines.extend(said);
    lines.push(list::bottom(width, edge(screen, &shown), palette));
    frame.render_widget(Paragraph::new(lines), area);
    let caret = Position::new(area.x + 2 + caret, caret_row);
    screen.searching.then_some(caret)
}

/// The row of the search with where it looks at its end, when there is room for both.
fn scoped(
    width: usize,
    screen: &Screen,
    empty: &str,
    field: Line<'static>,
    palette: &Palette,
) -> Line<'static> {
    let scope = match screen.only {
        true => "This project",
        false => "Every project",
    };
    let (text, role) = match screen.search.is_empty() {
        true => (empty, Role::Faint),
        false => (screen.search.text(), Role::Prose),
    };
    if text.width() + scope.len() + BETWEEN + 5 > width {
        return field;
    }
    let left = vec![Span::styled(text.to_owned(), palette.style(role))];
    let right = vec![Span::styled(scope, palette.style(Role::Dim))];
    list::row(width, left, right, false, palette)
}

/// The line that was found in the session at `at`, with the words marked.
fn said_row(
    screen: &Screen,
    at: usize,
    words: &Words,
    width: usize,
    palette: &Palette,
) -> Line<'static> {
    let Some(said) = &screen.rows[at].said else {
        return plain_row(width, "", Role::Dim, palette);
    };
    let more = match said.more {
        0 => String::new(),
        more => format!("+{more} more"),
    };
    let taken = 6 + if more.is_empty() {
        0
    } else {
        more.len() + BETWEEN
    };
    let text = around(&said.text, words, width.saturating_sub(taken));
    let text = vec![Span::styled(text, palette.style(Role::Dim))];
    let mut left = vec![Span::raw("  ")];
    left.extend(words.marked(text, palette.match_style()));
    let right = vec![Span::styled(more, palette.style(Role::Faint))];
    list::row(width, left, right, at == screen.picked, palette)
}

/// As much of `text` as fits in `room` cells, from a little before the first of `words`.
fn around(text: &str, words: &Words, room: usize) -> String {
    let first = words.places(text).first().cloned().unwrap_or(0..0);
    if text[..first.end].width() <= room {
        return list::fit(text, room);
    }
    let before = text[..first.start].char_indices().rev();
    // Whole words are kept, and what is there says that something is left out.
    let from = before
        .take(room / 3)
        .filter(|(_, char)| char.is_whitespace())
        .last()
        .map_or(first.start, |(at, char)| at + char.len_utf8());
    list::fit(&format!("…{}", &text[from..]), room)
}

/// The lines of the whole list: the groups that have a session, each under its name.
fn listed(screen: &Screen, airy: bool) -> Vec<Drawn> {
    let mut lines = Vec::with_capacity(screen.rows.len() + 8);
    let mut group = None;
    for (at, row) in screen.rows.iter().enumerate() {
        if group != Some(row.group) {
            if airy && group.is_some() {
                lines.push(Drawn::Blank);
            }
            group = Some(row.group);
            lines.push(Drawn::Heading(match row.group {
                Group::NeedsYou => "Needs you".to_owned(),
                Group::Running => "Running".to_owned(),
                Group::Finished => "Finished".to_owned(),
                Group::Saved if screen.everywhere => "Saved in all projects".to_owned(),
                Group::Saved => format!("Saved in {}", screen.shorten(screen.project())),
                Group::Titles => "Titles".to_owned(),
                Group::Said => "In conversations".to_owned(),
            }));
        }
        lines.push(Drawn::Session(at));
        if row.said.is_some() {
            lines.push(Drawn::Said(at));
        }
    }
    lines
}

/// Which line of the list is the first on screen: as it was, unless the cursor is out of
/// sight then. The name of a group comes along with its first session.
fn first_line(screen: &Screen, lines: &[Drawn], room: usize) -> usize {
    let picked = |line: &Drawn| matches!(line, Drawn::Session(at) if *at == screen.picked);
    let at = lines.iter().position(picked).unwrap_or(0);
    let top = match at.checked_sub(1).map(|above| &lines[above]) {
        Some(Drawn::Heading(_)) if room > 1 => at - 1,
        _ => at,
    };
    // What was found in it is seen with it.
    let last = match lines.get(at + 1) {
        Some(Drawn::Said(_)) if room > 1 => at + 1,
        _ => at,
    };
    let first = screen.first.get();
    let first = first
        .min(top)
        .max((last + 1).saturating_sub(room))
        .min(lines.len().saturating_sub(room));
    screen.first.set(first);
    first
}

/// What an empty list says, once it is known to be empty.
fn nothing(screen: &Screen, keymap: &Keymap) -> Option<String> {
    if screen.running.is_none() || screen.stored.is_none() {
        return None;
    }
    let said = match () {
        () if screen.words().is_empty() => "No sessions yet",
        () if !screen.found.ended => "Searching",
        () if screen.only => {
            let none = "Nothing matches in this project";
            return Some(match keymap.first(KeyAction::SessionsScope) {
                Some(key) => format!("{none}. {} searches every project", key.spelled()),
                None => none.to_owned(),
            });
        }
        () => "Nothing matches",
    };
    Some(said.to_owned())
}

/// What the bottom edge says: which sessions are on screen, and how many are missing.
fn edge(screen: &Screen, shown: &[usize]) -> Option<String> {
    let seen = match (shown.first(), shown.last()) {
        (Some(first), Some(last)) => range(*first, *last, screen.rows.len()),
        _ => None,
    };
    let unread = match screen.words().is_empty() {
        true => screen.stored.as_ref().map_or(0, |stored| stored.unread),
        false => screen.found.unread,
    };
    let unread = (unread > 0).then(|| format!("{unread} could not be read"));
    let said: Vec<String> = unread.into_iter().chain(seen).collect();
    (!said.is_empty()).then(|| said.join(" \u{b7} "))
}

/// The lines under the list: a question about a session, or what was just done.
fn notice(screen: &Screen, width: usize, palette: &Palette) -> Vec<Line<'static>> {
    let (text, role) = match (&screen.over, &screen.notice) {
        (Some(Over::Reading { title, .. }), _) => {
            (format!("Reading what goes with {title}"), Role::Dim)
        }
        (Some(Over::Delete(question)), notice) if question.is_short() => {
            // What came of the one before can arrive while this one is asked about.
            let said = notice.iter().map(|notice| format!("{}. ", notice.text));
            let said: String = said.collect();
            (said + &question.line(screen.now_ms), Role::Prose)
        }
        (Some(Over::Confirm { title, .. }), _) => (format!("Stop {title}?"), Role::Prose),
        (Some(Over::Opening(title)), _) => (format!("Opening {title}"), Role::Dim),
        (_, Some(notice)) if notice.refused => (notice.text.clone(), Role::Warn),
        (_, Some(notice)) => (notice.text.clone(), Role::Dim),
        _ => return Vec::new(),
    };
    wrap_guarded(&text, width.saturating_sub(4).max(1), 0)
        .into_iter()
        .take(NOTICE)
        .map(|line| plain_row(width, &line, role, palette))
        .collect()
}

/// How wide each part of a row is.
struct Columns {
    title: usize,
    line: usize,
    time: usize,
    /// Whether there is room for what a row says ahead of its time.
    tail: bool,
    /// What is searched for, to mark in them.
    words: Words,
}

impl Columns {
    /// The columns of the rows of `screen` in `room` cells.
    fn of(screen: &Screen, room: usize) -> Self {
        let tail = room >= WITH_TAIL;
        let widest = |cells: &dyn Fn(&Row) -> usize| screen.rows.iter().map(cells).max();
        let time = widest(&|row| {
            let tail = match row.tail() {
                "" => 0,
                _ if !tail => 0,
                said => said.len() + TAIL,
            };
            tail + list::cells(&row.time(screen.now_ms))
        });
        let time = time.filter(|_| room >= WITH_TIME).unwrap_or(0);
        // The mark and the space after it.
        let room = room.saturating_sub(2);
        let rest = room.saturating_sub(time + usize::from(time > 0) * BETWEEN);
        if room < WITH_LINE {
            return Self {
                title: rest,
                line: 0,
                time,
                tail,
                words: screen.words(),
            };
        }
        // Two fifths of the room, but never less than 16 cells, which a long time
        // column can leave two fifths under.
        let title = widest(&|row| list::cells(&row.title))
            .unwrap_or(0)
            .min(rest * 2 / 5)
            .max(16);
        Self {
            title,
            line: rest.saturating_sub(title + BETWEEN),
            time,
            tail,
            words: screen.words(),
        }
    }

    fn row(
        &self,
        row: &Row,
        screen: &Screen,
        width: usize,
        picked: bool,
        palette: &Palette,
    ) -> Line<'static> {
        let (mark, role) = match row.mark {
            Mark::Asks => ('?', Role::Warn),
            Mark::Works => (spinner(screen.ticks / 4), Role::Accent),
            Mark::Done => ('✓', Role::Accent),
            Mark::Failed => ('✗', Role::Alert),
            Mark::None => (' ', Role::Dim),
        };
        let mut left = vec![Span::styled(format!("{mark} "), palette.style(role))];
        // A title with nothing beside it has the room of both.
        let alone = self.line == 0 || row.line.is_empty();
        let title = match alone && self.line > 0 {
            true => self.title + BETWEEN + self.line,
            false => self.title,
        };
        let title = list::fit(&row.title, title);
        let gap = (self.title + BETWEEN).saturating_sub(list::cells(&title));
        let title = vec![Span::styled(title, palette.style(Role::Prose))];
        left.extend(self.words.marked(title, palette.match_style()));
        if !alone {
            left.push(Span::raw(" ".repeat(gap)));
            let line = list::fit(&row.line, self.line);
            left.push(Span::styled(line, palette.style(Role::Dim)));
        }
        let mut right = Vec::new();
        if self.tail && !row.tail().is_empty() {
            let said = format!("{}{}", row.tail(), " ".repeat(TAIL));
            right.push(Span::styled(said, palette.style(Role::Faint)));
        }
        if self.time > 0 {
            let time = row.time(screen.now_ms);
            right.push(Span::styled(time, palette.style(Role::Dim)));
        }
        list::row(width, left, right, picked, palette)
    }
}

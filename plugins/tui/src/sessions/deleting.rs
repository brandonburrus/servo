//! The question whether to delete a session for good, which says what goes with it and what
//! stays.

use crossterm::event::{KeyEvent, KeyEventKind};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_sdk::palette::{Palette, Role};
use servo_agent_sdk::{Deletion, PickItem, readable_size};

use super::draw::plain_row;
use crate::app::plain;
use crate::clicks::{Clicks, Zone};
use crate::keymap::{Context, KeyAction, Keymap};
use crate::palette_style::PaletteStyle as _;
use crate::picker::{self, Picker};
use crate::view::wrap_guarded;
use crate::{commands, list};

/// The widest the box is, which keeps its lines short enough to read.
const WIDEST: u16 = 68;

/// The question, and which answer the cursor is on.
pub(super) struct Question {
    title: String,
    deletion: Deletion,
    answers: Picker,
}

/// What a key did to the question.
pub(super) enum Answer {
    None,
    No,
    Yes(Box<Deletion>),
}

impl Question {
    pub(super) fn new(title: String, deletion: Deletion) -> Self {
        let answers = ["No", "Yes, delete it for good"].map(PickItem::new);
        Self {
            title,
            deletion,
            answers: Picker::new("", answers.into(), 2),
        }
    }

    pub(super) fn title(&self) -> &str {
        &self.title
    }

    pub(super) fn key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Answer {
        if let Some(scroll) = keymap.scroll(key, Context::Picker) {
            self.answers.scroll(scroll);
            return Answer::None;
        }
        match keymap.picker(key) {
            Some(KeyAction::PickerPrevious) => self.answers.step(false),
            Some(KeyAction::PickerNext) => self.answers.step(true),
            Some(KeyAction::PickerCancel) => return Answer::No,
            // A held key repeats, and a repeat is no answer to a question that came after it
            // was pressed.
            Some(KeyAction::PickerChoose) if key.kind == KeyEventKind::Press => {
                return match self.answers.picked() {
                    Some(1) => Answer::Yes(Box::new(self.deletion.clone())),
                    _ => Answer::No,
                };
            }
            _ => {}
        }
        Answer::None
    }

    /// Take a click on an answer. It marks the answer and gives none: what is deleted is gone.
    pub(super) fn marks(&mut self, answer: usize) {
        self.answers.marks(answer);
    }

    /// Draw the question, and say where its answers are.
    pub(super) fn draw(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        now_ms: u64,
        palette: &Palette,
        keymap: &Keymap,
    ) -> Clicks<Zone> {
        let width = area.width.min(WIDEST);
        let cells = width as usize;
        // The edges, and the answers with the blank row above them.
        let room = (area.height as usize).saturating_sub(5);
        let mut lines = vec![list::top(
            cells,
            &format!("Delete \"{}\"?", self.title),
            &picker::keys_line(keymap, false),
            palette,
        )];
        let said = self.said(cells.saturating_sub(4).max(1), room, now_ms);
        lines.extend(
            said.iter()
                .map(|(text, role)| plain_row(cells, text, *role, palette)),
        );
        lines.push(plain_row(cells, "", Role::Dim, palette));
        let first = lines.len();
        for (at, answer) in self.answers.rows.iter().enumerate() {
            let picked = self.answers.picked() == Some(at);
            lines.push(picker::line(cells, answer, picked, palette));
        }
        lines.push(list::bottom(cells, None, palette));
        let height = (lines.len() as u16).min(area.height);
        let area = Rect {
            x: area.x + (area.width - width) / 2,
            y: area.y + (area.height - height) / 2,
            width,
            height,
        };
        let clicks = Clicks::default();
        for answer in 0..self.answers.rows.len() {
            clicks.add_row(area, first + answer, Zone::Row(answer));
        }
        frame.render_widget(Clear, area);
        frame.buffer_mut().set_style(area, palette.page_style());
        frame.render_widget(Paragraph::<'_>::new(lines), area);
        clicks
    }

    /// What is said above the answers, in at most `room` rows of `width` cells.
    fn said(&self, width: usize, room: usize, now_ms: u64) -> Vec<(String, Role)> {
        let deletion = &self.deletion;
        let wrapped = |text: &str, role: Role| {
            let rows = wrap_guarded(text, width, 0).into_iter();
            // A row that goes on begins with the space it was broken at.
            rows.map(move |row| (row.trim_start().to_owned(), role))
        };
        let mut said = vec![(String::new(), Role::Dim)];
        if deletion.kept {
            said.extend(wrapped("You are keeping this one.", Role::Warn));
        }
        if deletion.only_copy {
            let lost = "The only copy of some uncommitted work may go with it.";
            said.extend(wrapped(lost, Role::Warn));
        }
        let agents = match deletion.agents {
            0 => String::new(),
            agents => format!("{}, ", counted(agents, "agent")),
        };
        let goes = format!(
            "{}, {agents}{}, last used {}. Its cost stays in servo usage.",
            counted(deletion.messages, "message"),
            readable_size(deletion.bytes),
            ago(&deletion.last_used, now_ms)
        );
        said.extend(wrapped(&goes, Role::Prose));
        let stays: Vec<Vec<(String, Role)>> = deletion
            .stays
            .iter()
            .map(|stays| {
                let what = wrap_guarded(&plain(&stays.what), width.saturating_sub(2).max(1), 0);
                let what = what
                    .into_iter()
                    .map(|row| (format!("  {}", row.trim_start()), Role::Prose));
                let place = stays.place.as_deref();
                let place = place.map(|place| (format!("  {}", plain(place)), Role::Dim));
                what.chain(place).collect()
            })
            .collect();
        if !stays.is_empty() {
            said.push((String::new(), Role::Dim));
            said.push(("These stay:".to_owned(), Role::Dim));
            let mut left = room.saturating_sub(said.len());
            for (at, rows) in stays.iter().enumerate() {
                // The rest take a row to be counted in, unless this is the last of them.
                let spare = usize::from(at + 1 < stays.len());
                if rows.len() + spare > left {
                    said.push((format!("  and {} more", stays.len() - at), Role::Dim));
                    break;
                }
                left -= rows.len();
                said.extend(rows.iter().cloned());
            }
        }
        said.truncate(room);
        said
    }
}

fn counted(count: usize, what: &str) -> String {
    match count {
        1 => format!("1 {what}"),
        many => format!("{many} {what}s"),
    }
}

/// How long before `now_ms` it was `at`, in the largest unit that fits.
fn ago(at: &str, now_ms: u64) -> String {
    let Some(then) = commands::millis_of(at) else {
        return "at an unknown time".to_owned();
    };
    let minutes = (now_ms as i64).saturating_sub(then).max(0) / 60_000;
    let (count, unit) = match minutes {
        0 => return "just now".to_owned(),
        1..60 => (minutes, "minute"),
        60..1_440 => (minutes / 60, "hour"),
        _ => (minutes / 1_440, "day"),
    };
    format!("{} ago", counted(count as usize, unit))
}

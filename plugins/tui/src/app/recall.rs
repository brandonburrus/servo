//! Finding a prompt that was typed before, in any session, to use it again.
//!
//! The list stands over the prompt field and its search takes the field's place. The draft
//! is not touched until a prompt is picked, and nothing here ever sends one.

use std::cell::Cell;

use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::text::Span;
use ratatui::widgets::Paragraph;
use servo_agent_plugin_sdk::palette::Role;

use super::*;
use crate::list;
use crate::palette_style::PaletteStyle;
use crate::words::Words;

/// The most lines that the prompts take.
const LINES: usize = 10;

/// What stands in front of the search.
const LABEL: &str = "Search";

pub(crate) struct Recall {
    /// Every prompt, newest first, as they were when the list came up.
    prompts: Vec<String>,
    search: Input,
    /// Which of the prompts have what is searched for.
    found: Vec<usize>,
    /// Which of the found ones has the cursor.
    picked: usize,
    /// The first one on screen, as the last draw had it.
    first: Cell<usize>,
}

impl Recall {
    fn over(mut prompts: Vec<String>) -> Self {
        prompts.reverse();
        Self {
            found: (0..prompts.len()).collect(),
            prompts,
            search: Input::default(),
            picked: 0,
            first: Cell::default(),
        }
    }

    pub(crate) fn any(&self) -> bool {
        !self.found.is_empty()
    }

    /// What the status row says of it.
    pub(crate) fn count(&self) -> String {
        format!("{} found", self.found.len())
    }

    fn picked(&self) -> Option<&str> {
        let at = *self.found.get(self.picked)?;
        self.prompts.get(at).map(String::as_str)
    }

    fn moves(&mut self, to: usize) {
        self.picked = to.min(self.found.len().saturating_sub(1));
    }

    fn searched(&mut self) {
        let words = Words::parse(self.search.text());
        let has = |at: &usize| words.are_in(&self.prompts[*at]);
        self.found = (0..self.prompts.len()).filter(has).collect();
        self.picked = 0;
        self.first.set(0);
    }

    fn paste(&mut self, text: &str) {
        // A field of one line.
        self.search
            .insert(&text.split_whitespace().collect::<Vec<_>>().join(" "));
        self.searched();
    }

    /// The lines that a prompt takes: all of them for the one with the cursor, as far as they
    /// fit in `most`, and the first one of any other.
    fn lines(&self, at: usize, room: usize, most: usize) -> Vec<String> {
        let prompt = &self.prompts[self.found[at]];
        let mut lines = prompt.lines().map(plain).filter(|line| !line.is_empty());
        if at != self.picked {
            return vec![lines.next().unwrap_or_default()];
        }
        let mut rows: Vec<String> = lines
            .flat_map(|line| crate::view::wrap_guarded(&line, room, 0))
            .take(most + 1)
            .collect();
        if rows.len() > most {
            rows.truncate(most);
            if let Some(last) = rows.last_mut() {
                *last = format!("{}…", list::fit(last, room.saturating_sub(1)));
            }
        }
        rows
    }

    /// The prompts that fit in `most` lines around the one with the cursor, each with the
    /// lines it takes.
    fn window(&self, room: usize, most: usize) -> Vec<(usize, Vec<String>)> {
        if !self.any() {
            return Vec::new();
        }
        let picked = self.lines(self.picked, room, most);
        let left = most.saturating_sub(picked.len());
        // The others take a line each.
        let last = self.found.len() - 1;
        let below = last - self.picked;
        let first = self
            .first
            .get()
            .min(self.picked)
            .max(self.picked.saturating_sub(left))
            .min(self.picked.saturating_sub(left.saturating_sub(below)));
        self.first.set(first);
        let until = (self.picked + left - (self.picked - first)).min(last);
        (first..=until)
            .map(|at| match at == self.picked {
                true => (at, picked.clone()),
                false => (at, self.lines(at, room, 1)),
            })
            .collect()
    }

    /// How many rows the list takes when it may have `most`, its top edge not counted.
    pub(crate) fn height(&self, width: usize, most: usize) -> usize {
        let shown = self.window(width.saturating_sub(4), most.clamp(1, LINES));
        shown
            .iter()
            .map(|(_, lines)| lines.len())
            .sum::<usize>()
            .max(1)
    }

    /// Go to the prompt at `at` in the list. Says whether the cursor was on it already.
    pub(super) fn marks(&mut self, at: usize) -> bool {
        let before = self.picked == at;
        self.moves(at);
        before
    }

    /// Draw the list in `area`. Returns the prompt that each of its rows is of.
    pub(crate) fn draw(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        palette: &Palette,
    ) -> Vec<(usize, usize)> {
        let width = area.width as usize;
        let room = width.saturating_sub(4);
        let words = Words::parse(self.search.text());
        let title = "Your earlier prompts";
        let mut rows = vec![list::titled_edge(
            '╭',
            '╮',
            width,
            title,
            palette.style(Role::Dim),
        )];
        let mut shown = Vec::new();
        for (at, lines) in self.window(room, (area.height as usize).saturating_sub(1)) {
            let more = self.prompts[self.found[at]].lines().count() - 1;
            let more = match at != self.picked && more > 0 {
                true if more == 1 => "+1 line".to_owned(),
                true => format!("+{more} lines"),
                false => String::new(),
            };
            let taken = list::cells(&more) + list::GAP * usize::from(!more.is_empty());
            for line in lines {
                shown.push((rows.len(), at));
                let line = list::fit(&line, room.saturating_sub(taken));
                let left = vec![Span::styled(line, palette.style(Role::Prose))];
                let left = words.marked(left, palette.match_style());
                let right = vec![Span::styled(more.clone(), palette.style(Role::Faint))];
                rows.push(list::row(width, left, right, at == self.picked, palette));
            }
        }
        if !self.any() {
            let said = match self.prompts.is_empty() {
                true => "You have not sent a prompt yet",
                false => "Nothing matches",
            };
            let left = vec![Span::styled(
                list::fit(said, room),
                palette.style(Role::Dim),
            )];
            rows.push(list::row(width, left, Vec::new(), false, palette));
        }
        frame.render_widget(Paragraph::new(rows), area);
        shown
    }

    /// Draw the search in the place of the prompt field, and say where its caret is.
    pub(crate) fn draw_search(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        palette: &Palette,
    ) -> Position {
        let width = area.width as usize;
        let ahead = LABEL.len() + 1;
        let room = width.saturating_sub(5 + ahead).max(1);
        let (text, at) = (self.search.text(), self.search.cursor());
        let mut from = 0;
        while list::cells(&text[from..at]) > room {
            from += text[from..].chars().next().map_or(1, char::len_utf8);
        }
        let left = vec![
            Span::styled(format!("{LABEL} "), palette.style(Role::Steer)),
            Span::styled(list::fit(&text[from..], room), palette.style(Role::Prose)),
        ];
        let rows = vec![
            crate::menu::seam(width, palette),
            list::row(width, left, Vec::new(), false, palette),
            list::edge('╰', '╯', width, palette.style(Role::Dim)),
        ];
        frame.render_widget(Paragraph::new(rows), area);
        let x = area.x + 2 + (ahead + list::cells(&text[from..at])) as u16;
        Position::new(x.min(area.right().saturating_sub(2)), area.y + 1)
    }
}

impl App {
    /// The list of earlier prompts, while it has the prompt field.
    pub(crate) fn recalling(&self) -> Option<&Recall> {
        self.recall.as_ref().filter(|_| self.modal.is_none())
    }

    /// Show the prompts that were typed before, those of other sessions included.
    pub(super) fn recall_prompts(&mut self) {
        // The field of an ask is not the prompt.
        if self.modal.is_some() {
            return;
        }
        self.stop_dictation();
        self.input.accept_dictation();
        self.history.reload();
        self.recall = Some(Recall::over(self.history.entries().to_vec()));
    }

    /// Say whether the list is up, and paste into its search then.
    pub(super) fn recall_paste(&mut self, text: &str) -> bool {
        let up = self.recalling().is_some();
        if let Some(recall) = self.recall.as_mut().filter(|_| up) {
            recall.paste(text);
        }
        up
    }

    /// A key while the list is up. All of them are for the list.
    pub(super) fn recall_prompts_key(&mut self, keymap: &Keymap, key: &KeyEvent) {
        let Some(recall) = &mut self.recall else {
            return;
        };
        let focus = keymap.focus(key);
        let list = keymap.completion(key);
        if focus == Some(KeyAction::SearchPrompts) {
            return recall.moves(recall.picked + 1);
        }
        if let Some(scroll) = keymap.scroll(key, Context::Completion) {
            let rows = scroll.rows(LINES);
            return recall.moves(match scroll.up {
                true => recall.picked.saturating_sub(rows),
                false => recall.picked.saturating_add(rows),
            });
        }
        match (list, focus) {
            (Some(KeyAction::CompletionClose), _)
            | (_, Some(KeyAction::Interrupt | KeyAction::Cancel)) => self.recall = None,
            (Some(KeyAction::CompletionPrevious), _) | (_, Some(KeyAction::CursorUp)) => {
                recall.moves(recall.picked.saturating_sub(1));
            }
            (Some(KeyAction::CompletionNext), _) | (_, Some(KeyAction::CursorDown)) => {
                recall.moves(recall.picked + 1);
            }
            (Some(KeyAction::Complete), _)
            | (_, Some(KeyAction::Submit | KeyAction::SubmitAlternate)) => self.recalls_picked(),
            _ => {
                let before = recall.search.edits();
                recall.search.edit_line(keymap, key);
                if recall.search.edits() != before {
                    recall.searched();
                }
            }
        }
    }

    /// Put the prompt with the cursor in the field, to be edited or sent from there.
    fn recalls_picked(&mut self) {
        let Some(prompt) = self.recall.as_ref().and_then(Recall::picked) else {
            return;
        };
        let prompt = prompt.to_owned();
        self.recall = None;
        // A line that Up recalled, and nobody changed, is no draft: the one behind it is.
        if self.history.recalled() != Some(self.input.text()) {
            let draft = self.input.draft();
            self.history.reset();
            self.history.keep_draft(&draft.text);
            self.unsent = Some(draft);
        }
        self.history.jump_to(&prompt);
        self.input.replace(prompt);
        self.input.start_over();
    }

    /// The key that brings back what was typed before a prompt was picked, when there is
    /// something to bring back.
    pub(crate) fn way_back(&self) -> Option<String> {
        let waits = self.history.jumped() && self.history.recalled() == Some(self.input.text());
        let draft = self.unsent.as_ref().filter(|_| waits)?;
        let key = self.keymap.first(KeyAction::CursorDown)?;
        (!draft.text.trim().is_empty())
            .then(|| format!("{} brings back what you were typing", key.caps().join("+")))
    }
}

#[cfg(test)]
mod tests;

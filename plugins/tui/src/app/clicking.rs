//! Clicks. One selects what is under it, or is the key that takes it when it is selected
//! already. Nothing that lets a command through is answered with one.

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use servo_agent_plugin_sdk::Rgb;

use super::hovering::Under;
use super::modal::Shown;
use super::{Action, App, Block, Copying, Front};
use crate::cells;
use crate::clicks::{Clicked, Press};
use crate::flash::Lit;
use crate::keymap::KeyAction;
use crate::view::Hit;

impl App {
    /// Take what the mouse did: a click, or a turn of the wheel. `None` when it changed
    /// nothing.
    pub(crate) fn mouse(&mut self, event: &MouseEvent) -> Option<Action> {
        self.points(event);
        self.click(event)
            .or_else(|| self.wheel(event).then_some(Action::None))
    }

    /// Take a click on the question a session asks before it is open. Says whether that
    /// answered it, which only a click on the key that declines does.
    pub(super) fn startup_mouse(&mut self, event: &MouseEvent) -> Option<bool> {
        match self.clicked(event) {
            Clicked::Key(key) => self.startup_key(&key),
            Clicked::Missed => {
                self.wheel(event);
                None
            }
            Clicked::Moved => None,
        }
    }

    /// Take a click. `None` when there was nothing under it that takes one.
    pub(crate) fn click(&mut self, event: &MouseEvent) -> Option<Action> {
        // A click anywhere puts the list of the keys away, and does nothing behind it.
        if is_click(event) && std::mem::take(&mut self.keys_shown) && self.on_a_page() {
            return Some(Action::None);
        }
        // The rows of the agents say themselves what is to be asked for.
        if is_click(event)
            && self.front() == Front::Agents
            && !matches!(self.pressed(event), Some(Press::Key(_)))
            && let Some(screen) = self.agents.as_mut().filter(|it| it.open_app().is_none())
        {
            let outcome = screen.click(event);
            return Some(self.agents_said(outcome));
        }
        if is_click(event)
            && self.modal_seen().is_none()
            && self.front() == Front::Prompt
            && let Some(Press::Widget(widget, does)) = self.pressed(event)
        {
            return Some(self.presses_widget(widget, does));
        }
        if is_click(event)
            && let Some(Hit::Code { block, tag }) = self.hit_clicked(event)
            && let Some(path) = self.picture_at(block, tag)
        {
            return Some(Action::OpenPicture(path.to_owned()));
        }
        if is_click(event)
            && let Some(Hit::Code { block, tag }) = self.hit_clicked(event)
            && let Some(Block::Reply { text, .. }) = self.blocks.get(block)
            && let Some(text) = crate::markdown::code_tagged(text, tag)
        {
            self.flashes(Lit::Code { block, tag });
            return Some(Action::Copy(Copying {
                text,
                what: "the code",
            }));
        }
        match self.clicked(event) {
            Clicked::Missed => None,
            Clicked::Moved => Some(Action::None),
            Clicked::Key(key) => Some(self.key(key)),
        }
    }

    /// The file of the shown picture that `tag` names in `block`.
    pub(super) fn picture_at(&self, block: usize, tag: Rgb) -> Option<&std::path::Path> {
        let Some(Block::Pictures(shown)) = self.blocks.get(block) else {
            return None;
        };
        shown.get(usize::from(tag.2))?.kept.as_deref()
    }

    /// What of the conversation is under a click, when nothing lies over it.
    fn hit_clicked(&self, event: &MouseEvent) -> Option<Hit> {
        let (x, y) = (event.column, event.row);
        let hover = self.hover_at(x, y)?;
        match hover.under {
            Under::Hit(hit) => Some(hit),
            Under::Place(_) => None,
        }
    }

    fn pressed(&self, event: &MouseEvent) -> Option<Press> {
        let (press, _) = self.clicks.at(event.column, event.row)?;
        Some(press)
    }

    /// Do what a click only moves, and say which key it is otherwise.
    pub(crate) fn clicked(&mut self, event: &MouseEvent) -> Clicked {
        // What has not been drawn yet is not what was clicked.
        if !is_click(event) || self.modal_seen() == Some(false) {
            return Clicked::Missed;
        }
        let (x, y) = (event.column, event.row);
        let under = self.clicks.at(x, y);
        if let Some((Press::Key(key), _)) = under {
            return Clicked::Key(key);
        }
        let front = self.front();
        let keymap = &self.keymap;
        let screen = match front {
            Front::Diff => self.diff.as_mut().map(|screen| screen.click(x, y, keymap)),
            Front::Cost => self.cost.as_mut().map(|screen| screen.click(x, y, keymap)),
            Front::Usage => self.used.as_mut().map(|screen| screen.click(x, y, keymap)),
            Front::Sessions => self
                .sessions
                .as_mut()
                .map(|screen| screen.click(event, keymap)),
            Front::Agents => self
                .agents
                .as_mut()
                .and_then(|screen| screen.click_open(event)),
            // A list and an ask leave the conversation in view.
            Front::Modal => match self.shown() {
                Some(Shown::Handoff { screen, .. }) if !screen.lists() => None,
                Some(Shown::List { .. } | Shown::Ask { .. }) => None,
                _ => Some(self.click_modal(event)),
            },
            Front::Question if !self.browses() => self.question.as_mut().and_then(|question| {
                if let Some(review) = &mut question.review {
                    if question.standing.seen() {
                        review.click(x, y);
                    }
                    return Some(Clicked::Moved);
                }
                let reading = question.reading.as_ref()?;
                if question.standing.seen() {
                    // It is selected. Enter has to say so.
                    let _ = reading.click(x, y);
                }
                Some(Clicked::Moved)
            }),
            _ => None,
        };
        if let Some(clicked) = screen {
            return clicked;
        }
        match under {
            Some((press, along)) => self.click_press(front, press, along),
            None => match self.hits.at(x, y) {
                Some(hit) if self.click_transcript(hit) => Clicked::Moved,
                _ => Clicked::Missed,
            },
        }
    }

    /// Take a click on what stands under the conversation, `along` columns into it.
    fn click_press(&mut self, front: Front, press: Press, along: u16) -> Clicked {
        match press {
            Press::Key(key) => Clicked::Key(key),
            // The question waits while the conversation is read, and a click goes back to it.
            Press::Choice(_) | Press::Step(_) | Press::Beside if self.browses() => {
                self.ends_browsing();
                Clicked::Moved
            }
            Press::Choice(choice) => self.click_choice(front, choice),
            Press::Step(step) => {
                let is_read = self.question.as_ref().is_some_and(|it| it.standing.seen());
                if front != Front::Question || !is_read {
                    return Clicked::Missed;
                }
                self.go_to_step(step);
                Clicked::Moved
            }
            Press::Beside => {
                if let Some(question) = &mut self.question {
                    question.context_focused = true;
                }
                Clicked::Moved
            }
            Press::Row(row) if front == Front::Modal => self.click_list(row),
            Press::Row(row) if front == Front::Prompt => self.click_row(row),
            Press::Text(from, len) => {
                let asks = self.shown().is_some_and(Shown::has_the_field);
                if front != Front::Prompt && !asks {
                    return Clicked::Missed;
                }
                self.ends_browsing();
                let text = self.input.text();
                let row = text.get(from..from + len).unwrap_or_default();
                let at = from + byte_at(row, usize::from(along));
                self.input.goes_to(at);
                self.spells_at(at);
                Clicked::Moved
            }
            Press::Waiting(action) if front == Front::Prompt => {
                Clicked::key(self.keymap.first(action))
            }
            Press::Row(_) | Press::Waiting(_) | Press::Widget(..) | Press::Over => Clicked::Missed,
        }
    }

    /// Mark a choice of the question in the place of the prompt.
    ///
    /// Only what the model asks the person is answered by a click on the choice that is
    /// marked. Everything else there lets something through or ends it, which takes a key.
    fn click_choice(&mut self, front: Front, choice: usize) -> Clicked {
        match front {
            Front::Startup if self.startup_standing.settled() => self.startup_pick = Some(choice),
            Front::Approval => {
                let approval = self.approval.as_mut();
                if let Some(approval) = approval.filter(|open| open.standing.seen())
                    && choice < approval.decisions.len().min(approval.shown.get())
                {
                    approval.pick = choice;
                }
            }
            Front::Leaving => {
                if let Some(leaving) = &mut self.leaving {
                    leaving.marks(choice);
                }
            }
            Front::Grant => {
                if let Some(grant) = self.grants.front_mut() {
                    grant.marks(choice);
                }
            }
            Front::Permission => {
                if let Some(ask) = self.permissions.front_mut() {
                    ask.marks(choice);
                }
            }
            Front::Question => {
                let Some(question) = self.question.as_mut().filter(|it| it.standing.seen()) else {
                    return Clicked::Missed;
                };
                question.context_focused = false;
                let marked = std::mem::replace(&mut question.pick, choice) == choice;
                if question.multiple {
                    self.toggle_question_choice();
                } else if marked && !question.consents() {
                    return Clicked::key(self.keymap.first(KeyAction::QuestionSubmit));
                }
            }
            _ => return Clicked::Missed,
        }
        Clicked::Moved
    }

    /// Take a click on a row of the earlier prompts, or of the list that completes a name,
    /// which writes the name and sends nothing.
    fn click_row(&mut self, row: usize) -> Clicked {
        if self.recalling().is_some() {
            let marked = self.recall.as_mut().is_some_and(|recall| recall.marks(row));
            return match marked {
                true => Clicked::key(self.keymap.first(KeyAction::Submit)),
                false => Clicked::Moved,
            };
        }
        let Some(menu) = self.list().filter(|menu| row < menu.rows.len()) else {
            return Clicked::Missed;
        };
        self.ends_browsing();
        self.walk = Some((self.input.edits(), menu.range.start, row, menu.first));
        self.complete();
        Clicked::Moved
    }
}

/// Whether `event` is a click with nothing held, which is all that is taken as one.
fn is_click(event: &MouseEvent) -> bool {
    event.kind == MouseEventKind::Down(MouseButton::Left) && event.modifiers.is_empty()
}

/// The byte of `row` that is drawn `along` columns into it, or its end.
fn byte_at(row: &str, along: usize) -> usize {
    let mut drawn = 0;
    for ((at, _), (_, wide)) in row.char_indices().zip(cells::steps(row)) {
        drawn += wide;
        if drawn > along {
            return at;
        }
    }
    row.len()
}

#[cfg(test)]
pub(crate) mod tests;

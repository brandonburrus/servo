//! A message that waits, open in the prompt.
//!
//! One that is queued leaves the session for as long as it is open, or the turn that ends
//! meanwhile would send it as it was. It is then nowhere but here, so whatever ends the edit
//! hands it back to be sent or keeps its words to be recalled. One that was never sent stays
//! in the session until the person sends or drops it: the session has no way to take one back
//! without sending it.

use servo_agent_plugin_sdk::{Attachment, Input, QueueId};

use super::modal::{Aside, Shown};
use super::{Action, App, Place, skill_names, unsent_notice, whereabouts};
use crate::held::Line;
use crate::input::Draft;
use crate::keymap::KeyAction;
use crate::mention::{self, Mention};
use crate::queue::{End, Found, Ticket};

/// The message that is open, and what the prompt held before.
pub(crate) struct Editing {
    message: Message,
    /// What the prompt was given for it.
    opened: String,
    /// Whether the prompt was given nothing, for the person to say whether to drop it.
    offered: bool,
    pub(super) aside: Aside,
}

enum Message {
    /// It is nowhere but here, and goes back to this end of the queue.
    Queued {
        input: Box<Input>,
        typed: Draft,
        /// Those of its files that have no place in the prompt, and stay on it.
        bare: Vec<Attachment>,
        end: End,
    },
    /// It is still in the session.
    Unsent(Found),
}

/// What a person decided about messages that wait, for the loop to do.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Ask {
    /// Open the one at this end.
    Edit(End),
    /// Drop every one of them.
    Clear,
    /// Send this one again, which `line` is shown for.
    PutBack {
        input: Box<Input>,
        line: Line,
        /// The files that were named in it since, to be read first.
        mentions: Vec<Mention>,
    },
    /// Send this one, which was never sent, as it is.
    Send(Found),
    /// Take this one, which was never sent, to send it as it was changed to.
    Take(Found),
    /// Drop this one, which was never sent.
    Drop(Found),
}

/// What the view shows of a message that is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Open {
    pub(crate) unsent: bool,
    pub(crate) files: usize,
    /// Whether nothing is left of it, so that `Enter` drops it.
    pub(crate) emptied: bool,
}

impl Editing {
    fn emptied(&self, draft: &Draft) -> bool {
        draft.text.trim().is_empty() && (self.offered || !self.opened.trim().is_empty())
    }
}

impl Found {
    /// What was typed for it, though not for this line. Of the words of a message only the
    /// names are known to have been typed, and pasted text runs nothing and names nothing.
    pub(crate) fn typed(&self) -> Draft {
        if let Some(line) = &self.line {
            return Draft::recalled(line.clone());
        }
        let mut draft = Draft {
            text: self.text.clone(),
            recalled: self.expand.clone(),
            ..Draft::default()
        };
        let mut at = 0;
        for name in &self.expand {
            draft.pasted.push(at..name.start);
            at = name.end;
        }
        draft.pasted.push(at..self.text.len());
        draft.pasted.retain(|range| !range.is_empty());
        draft
    }

    fn shown(&self) -> &str {
        self.line.as_deref().unwrap_or(&self.text)
    }
}

impl App {
    /// The message that is open in the prompt, while the prompt is the person's.
    pub(crate) fn open_message(&self) -> Option<Open> {
        let lent = self.shown().is_some_and(Shown::has_the_field);
        let editing = self.editing.as_ref().filter(|_| !lent)?;
        let (unsent, files) = match &editing.message {
            Message::Queued { bare, .. } => (false, bare.len()),
            Message::Unsent(found) => (true, found.files),
        };
        Some(Open {
            unsent,
            files,
            emptied: editing.emptied(&self.input.draft()),
        })
    }

    /// The unsent message that is open, which the session still lists.
    pub(crate) fn open_unsent(&self) -> Option<&QueueId> {
        match &self.editing.as_ref()?.message {
            Message::Unsent(found) => Some(&found.id),
            Message::Queued { .. } => None,
        }
    }

    /// A key that opens a message or drops them all. A command can put another session up,
    /// which a message that was taken from this one has no place in.
    pub(super) fn ask_queue(&mut self, ask: Ask) -> Action {
        if self.modal.is_some() {
            return Action::None;
        }
        if self.is_at_work() && ask != Ask::Clear {
            self.warning(
                "A command is running",
                "wait for the command to end, then edit the message",
            );
            return Action::None;
        }
        Action::Queue(ask)
    }

    fn is_at_work(&self) -> bool {
        self.running || self.placing.is_some()
    }

    /// The message that the key for `end` opens, or none when that is the one that is open.
    pub(crate) fn next_to_open(&self, end: End) -> Option<Found> {
        let mut waiting = self.queue.decidable(None);
        let next = match end {
            End::First => (!waiting.is_empty()).then(|| waiting.remove(0)),
            End::Last => waiting.pop(),
        };
        let next = next.filter(|next| self.open_unsent() != Some(&next.id));
        match self.editing.as_ref().map(|editing| &editing.message) {
            // It goes back to this end, where only what was never sent is before it.
            Some(Message::Queued { end: from, .. }) if *from == end => {
                next.filter(|next| end == End::First && next.unsent)
            }
            _ => next,
        }
    }

    /// Open the queued message `found`, which was taken from this `end` as `input`.
    pub(crate) fn open_queued(&mut self, found: &Found, input: Input, end: End) {
        // The list says what a reader may see, and the message what was typed.
        let typed = Found {
            text: input.text.clone(),
            expand: input.expand.clone(),
            ..found.clone()
        };
        let typed = typed.typed().led_by(input.attachments.clone());
        let message = Message::Queued {
            input: Box::new(input),
            typed: typed.clone(),
            bare: Vec::new(),
            end,
        };
        self.open(message, typed);
    }

    /// Open `found`, which was never sent and stays in the session.
    pub(crate) fn open_left(&mut self, found: Found) {
        let typed = found.typed();
        self.open(Message::Unsent(found), typed);
    }

    /// Open `found`, which cannot be sent for `problem`, so that one key drops it and one
    /// keeps it.
    pub(crate) fn offer_to_drop(&mut self, found: Found, problem: String) {
        let key = |action| self.keymap.first(action).map(|key| key.caps().join("+"));
        let hint = match (key(KeyAction::Submit), key(KeyAction::Cancel)) {
            (Some(drop), Some(keep)) => format!("{drop} drops the message, {keep} keeps it"),
            _ => "send the prompt empty to drop the message".to_owned(),
        };
        self.report(problem, hint);
        self.recall(found.shown());
        self.open(Message::Unsent(found), Draft::default());
        if let Some(editing) = &mut self.editing {
            editing.offered = true;
        }
    }

    fn open(&mut self, message: Message, draft: Draft) {
        self.beneath_modal(|app| {
            let mut aside = Aside::default();
            // A recording ends with the field it wrote in, and what it wrote stays there.
            app.input.accept_dictation();
            app.trade_field(&mut aside);
            app.edit_with(app.hands.clone());
            app.editing = Some(Editing {
                message,
                opened: draft.text.clone(),
                offered: false,
                aside,
            });
            app.input.restore(draft);
            // The name it ends on was finished when it was typed, so no list opens over it.
            if let Some(menu) = app.list() {
                app.closed = Some((app.input.edits(), menu.range.start));
            }
        });
    }

    /// End the edit, with the draft back in the prompt. A message that had left the queue is
    /// to go back to its place: with what was `changed` in it, or else as it was and the
    /// change kept to be recalled.
    pub(crate) fn put_back(&mut self, changed: bool) -> Option<Ask> {
        self.beneath_modal(|app| {
            let mut editing = app.editing.take()?;
            app.trade_field(&mut editing.aside);
            app.input.start_over();
            let draft = editing.aside.draft();
            let kept = draft.text == editing.opened;
            if !kept {
                app.recall(&draft.words());
            }
            let Message::Queued {
                input,
                typed,
                bare,
                end,
            } = editing.message
            else {
                return None;
            };
            let edited = Line {
                draft,
                alternate: false,
            };
            let is_message = !edited.draft.text.trim().is_empty() && !edited.is_command();
            let (input, line, mentions) = match changed && !kept && is_message {
                true => {
                    let mut input = *input;
                    input.expand = app.names(&edited.draft);
                    input.text = edited.draft.words();
                    input.keyed = edited.draft.keyed_words();
                    input.attachments = bare;
                    for file in edited.draft.attachments() {
                        let mut sent = input.attachments.iter();
                        if !sent.any(|sent| sent.bytes() == file.bytes()) {
                            input.attachments.push(file);
                        }
                    }
                    let mentions = mention::mentions(&edited.draft, &input.expand);
                    (input, edited, mentions)
                }
                false => {
                    let line = Line {
                        draft: typed,
                        alternate: false,
                    };
                    (*input, line, Vec::new())
                }
            };
            Some(Ask::PutBack {
                input: Box::new(input.with_front(end == End::First)),
                line,
                mentions,
            })
        })
    }

    /// `Esc` or `Ctrl+C` over a message that is open.
    pub(super) fn leave_edit(&mut self) -> Action {
        self.put_back(false).map_or(Action::None, Action::Queue)
    }

    /// `Enter` over a message that is open: put it back, or drop it once it is empty.
    pub(crate) fn submit_edit(&mut self, alternate: bool) -> Action {
        let Some(editing) = &self.editing else {
            return Action::None;
        };
        let draft = self.input.draft();
        let (kept, emptied) = (draft.text == editing.opened, editing.emptied(&draft));
        let line = Line { draft, alternate };
        if self.is_at_work() {
            self.warning(
                "A command is running",
                "wait for the command to end, then send the message",
            );
            return Action::None;
        }
        self.seen = true;
        match &editing.message {
            Message::Unsent(found) => {
                let found = found.clone();
                // Nobody else can have it before the change is sent.
                if !kept && !emptied {
                    return Action::Queue(Ask::Take(found));
                }
                self.put_back(false);
                Action::Queue(match emptied {
                    true => Ask::Drop(found),
                    false => Ask::Send(found),
                })
            }
            Message::Queued { typed, .. } if emptied => {
                let dropped = typed.words();
                self.put_back(false);
                self.dropped(&[dropped]);
                Action::None
            }
            // Its files are nowhere but here, and a command would leave them behind.
            Message::Queued { bare, .. }
                if !kept && !bare.is_empty() && self.takes_no_files(&line) =>
            {
                self.warning(
                    super::NO_FILE,
                    "put a word in front to send the line as a message, or cancel the edit",
                );
                Action::None
            }
            Message::Queued { typed, end, .. } if !kept && line.is_command() => {
                let (instead_of, front) = (typed.words(), *end == End::First);
                self.run_instead(line, &instead_of, front)
            }
            Message::Queued { .. }
                if !kept && !line.draft.placed.is_empty() && self.takes_no_files(&line) =>
            {
                self.keeps_its_files(&line);
                Action::None
            }
            Message::Queued { .. } => self.put_back(true).map_or(Action::None, Action::Queue),
        }
    }

    /// Run `line`, which a message was changed to. What it sends goes where that was.
    fn run_instead(&mut self, line: Line, message: &str, front: bool) -> Action {
        if self.keeps_its_files(&line) || self.shows_in_full(&line) {
            return Action::None;
        }
        self.released = false;
        let action = self.read_line(line);
        // It was refused, and is still open.
        if action != Action::None {
            self.recall(message);
            self.input.clear();
            self.put_back(false);
            self.front = front;
        }
        action
    }

    /// The message that was open is taken, so what was changed in it can be sent. One that
    /// nobody has open any more has no place to go back to.
    pub(crate) fn taken_to_send(&mut self, input: Input) -> bool {
        match &mut self.editing {
            Some(editing) => {
                let typed = match &editing.message {
                    Message::Queued { typed, .. } => typed.clone(),
                    Message::Unsent(found) => found.typed(),
                };
                // Behind the rest, as one goes that is sent unchanged: sent one after the
                // other, they are read in the order they were typed.
                editing.message = Message::Queued {
                    bare: input.attachments.clone(),
                    input: Box::new(input),
                    typed,
                    end: End::Last,
                };
                true
            }
            None => {
                self.has_no_place(&input.text, None);
                false
            }
        }
    }

    /// End the edit where there is no session to send the message back to, and keep its
    /// words. Says whether there was one that is now nowhere else.
    pub(crate) fn keep_edit(&mut self) -> bool {
        match self.put_back(true) {
            Some(Ask::PutBack { line, .. }) => {
                self.recall(&line.draft.words());
                true
            }
            _ => false,
        }
    }

    /// The message that says `text` was taken and cannot be put back, for the reason `why`.
    pub(crate) fn has_no_place(&mut self, text: &str, why: Option<&str>) {
        self.recall(text);
        self.feedback(unsent_notice(1, false, why, Place::History(None)));
    }

    /// Do `act` on the draft that a message which is open stands over: for what comes back to
    /// the prompt, which is no part of that message.
    pub(super) fn at_the_draft<T>(&mut self, act: impl FnOnce(&mut Self) -> T) -> T {
        self.beneath_modal(|app| {
            let mut editing = app.editing.take();
            if let Some(editing) = &mut editing {
                app.trade_field(&mut editing.aside);
            }
            let out = act(app);
            if let Some(editing) = &mut editing {
                app.trade_field(&mut editing.aside);
            }
            app.editing = editing;
            out
        })
    }

    /// `line` is on its way to the session again, which reads `input` for it.
    pub(crate) fn sent_again(&mut self, mut line: Line, input: &Input) -> Ticket {
        self.echo_skills(input);
        // The ones with a label are on the line already.
        let labelled = line.draft.attached();
        let is_labelled =
            |file: &&Attachment| labelled.iter().any(|label| label.bytes() == file.bytes());
        let bare = input.attachments.iter().filter(|file| !is_labelled(file));
        line.draft.files = bare.cloned().collect();
        self.enqueue(line, input)
    }

    /// `found`, which was never sent, is on its way to the session.
    pub(crate) fn sent_after_all(&mut self, found: &Found) -> Ticket {
        self.echo_skills(&Input::new(found.text.clone()).with_expand(found.expand.clone()));
        let line = Line {
            draft: found.typed(),
            alternate: false,
        };
        self.awaits_a_turn();
        self.queue.sent_after_all(found, line)
    }

    /// Show a line that names skills as it is sent, as [`App::echoed`] does.
    fn echo_skills(&mut self, input: &Input) {
        if !skill_names(&input.text, &input.expand).is_empty() {
            self.echoed(input);
        }
    }

    /// What `Ctrl+X` drops.
    pub(crate) fn droppable(&self) -> Vec<Found> {
        self.queue.decidable(self.open_unsent())
    }

    /// Say that the messages which say `texts` were dropped, and keep them to be recalled.
    pub(crate) fn dropped(&mut self, texts: &[String]) {
        for text in texts {
            self.recall(text);
        }
        let count = texts.len();
        let what = match count {
            1 => "message was dropped",
            _ => "messages were dropped",
        };
        let place = Place::History(self.recall_key());
        // One that was only files leaves no words.
        let place = match texts.iter().any(|text| !text.trim().is_empty()) {
            true => format!("; {}", whereabouts(count, place)),
            false => String::new(),
        };
        self.feedback(format!("{count} {what}{place}"));
    }

    /// Say that a message was not there any more when the person decided about it.
    pub(crate) fn gone(&mut self) {
        self.feedback("That message is not waiting any more: it was sent or dropped");
    }
}

#[cfg(test)]
mod tests;

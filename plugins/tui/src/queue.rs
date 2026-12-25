//! The messages that wait for the session to read them, as this terminal shows them.
//!
//! The list is the session's: another terminal adds to it and takes from it as this one does,
//! and it is replaced whole each time the session says that it changed. What is kept beside it
//! is only what was sent from here and has not come back in it yet, so that a line shows in
//! the frame of the `Enter` that sent it.
//!
//! A line is shown once however the session's words arrive. What it lists, the turn it begins,
//! and the answer to the send come on two ways, in any order, and only the answer says which
//! message was the one from here. Until then the first message that says the same is taken for
//! it, and the line is hidden and not forgotten: an answer that names another turn brings it
//! back.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use servo_agent_sdk::{Delivery, QueueId, QueuedInput, TurnId, UnsentInput, display_safe};

use crate::app::{accepted, skill_turns};
use crate::held::Line;

/// Names a line that was sent from here, for the answer to it. The one that was sent first is
/// the least of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Ticket(u64);

/// A line that the session did not take.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Returned {
    pub(crate) ticket: Ticket,
    /// As it was typed.
    pub(crate) line: Line,
    /// What the session was sent for it.
    pub(crate) says: String,
    /// How many files went with it, which are nowhere any more.
    pub(crate) files: usize,
}

/// An end of what waits, as the keys go through it: what was never sent is before what is
/// queued, and what steers a turn is not in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum End {
    First,
    Last,
}

/// A message that a key found, by which a person can decide about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) id: QueueId,
    /// What it says.
    pub(crate) text: String,
    pub(crate) expand: Vec<Range<usize>>,
    /// The line that was typed for it, when a command made the message of that.
    pub(crate) line: Option<String>,
    /// How many files it has.
    pub(crate) files: usize,
    /// Whether it was never sent.
    pub(crate) unsent: bool,
}

/// A message that the session lists.
#[derive(Debug)]
struct Waiting {
    input: QueuedInput,
    /// The line that a command made it of.
    line: Option<String>,
    /// What is shown for it.
    shown: String,
}

impl Waiting {
    fn of(input: QueuedInput, line: Option<&String>) -> Self {
        let line = line.cloned().or_else(|| ran(&input.text));
        Self {
            shown: shown(line.as_deref(), &input.text, &input.attachments),
            line,
            input,
        }
    }

    fn found(&self) -> Found {
        Found {
            id: self.input.id.clone(),
            text: self.input.text.clone(),
            expand: self.input.expand.clone(),
            line: self.line.clone(),
            files: self.input.attachments.len(),
            unsent: false,
        }
    }
}

/// A message that waited when the session was last open, and that nobody has sent since.
#[derive(Debug)]
struct Unsent {
    input: UnsentInput,
    /// The line that a command made it of.
    line: Option<String>,
    /// What is shown for it.
    shown: String,
}

impl Unsent {
    fn of(input: UnsentInput) -> Self {
        let line = ran(&input.text);
        Self {
            shown: shown(line.as_deref(), &input.text, &input.attachments),
            line,
            input,
        }
    }

    fn found(&self) -> Found {
        Found {
            id: self.input.id.clone(),
            text: self.input.text.clone(),
            expand: self.input.expand.clone(),
            line: self.line.clone(),
            files: self.input.attachments.len(),
            unsent: true,
        }
    }
}

/// A line that was sent from here, until the session's own word has taken its place.
#[derive(Debug)]
struct Sent {
    ticket: Ticket,
    /// As it was typed, to be shown and to be given back.
    line: Line,
    /// What the session was sent for it, which for a command is not what was typed.
    says: String,
    files: usize,
    steering: bool,
    front: bool,
    /// The message it is, when that was never sent until now.
    unsent: Option<QueueId>,
    /// The turn that the session answered will read it.
    turn: Option<TurnId>,
    hidden: Option<Hidden>,
}

/// Why a line that was sent is not shown, though the session has not answered for it.
#[derive(Debug, PartialEq, Eq)]
enum Hidden {
    /// The message of this turn is taken for it.
    As(TurnId),
    /// The session is at rest, so nothing is owed for it.
    GivenUp,
}

impl Sent {
    fn is(&self, waits: &QueuedInput) -> bool {
        let same = || accepted(&self.says, &waits.text);
        match &self.turn {
            // A turn reads any number of steered lines, and one that has a turn to itself.
            Some(turn) => *turn == waits.turn_id && (!self.steering || same()),
            None => self.hidden.is_none() && same(),
        }
    }
}

/// What waits for the session, and what was sent to it from here.
#[derive(Debug, Default)]
pub(crate) struct Queue {
    waiting: Vec<Waiting>,
    unsent: Vec<Unsent>,
    sent: Vec<Sent>,
    tickets: u64,
    /// The messages in the list that were sent from here.
    mine: HashSet<QueueId>,
    /// The typed lines that stand for messages a command sent, by message.
    lines: HashMap<QueueId, String>,
    /// What left the list since a turn last began, whose turns are not those of a line
    /// from here.
    left: Vec<Waiting>,
    /// What a message said that will not be sent, until the reason is told.
    withdrawn: Option<String>,
    /// The turn that ended last. What it did not read runs next, and the session lists it
    /// as steered until the last hooks of that turn have run.
    over: Option<TurnId>,
}

impl Queue {
    /// Take over what the session lists.
    pub(crate) fn listed(&mut self, queue: Vec<QueuedInput>) {
        let before = std::mem::take(&mut self.waiting);
        for waits in &queue {
            if !before.iter().any(|known| known.input.id == waits.id) {
                self.meet(waits);
            }
        }
        let is_listed = |id: &QueueId| queue.iter().any(|waits| waits.id == *id);
        self.lines.retain(|id, _| is_listed(id));
        self.mine.retain(is_listed);
        let gone = before
            .into_iter()
            .filter(|known| !is_listed(&known.input.id));
        self.left.extend(gone);
        let waits = |input: QueuedInput| {
            let line = self.lines.get(&input.id);
            Waiting::of(input, line)
        };
        self.waiting = queue.into_iter().map(waits).collect();
    }

    /// Take over what was not sent when the session was last open.
    pub(crate) fn left_unsent(&mut self, unsent: Vec<UnsentInput>) {
        self.unsent = unsent.into_iter().map(Unsent::of).collect();
    }

    /// Have `waits`, which is new in the list, take the place of the line it is made of.
    fn meet(&mut self, waits: &QueuedInput) {
        let Some(at) = self.sent.iter().position(|sent| sent.is(waits)) else {
            return;
        };
        self.mine.insert(waits.id.clone());
        let sent = &mut self.sent[at];
        if sent.says != sent.line.draft.text {
            let line = sent.line.draft.text.clone();
            self.lines.insert(waits.id.clone(), line);
        }
        match sent.turn {
            Some(_) => drop(self.sent.remove(at)),
            None => sent.hidden = Some(Hidden::As(waits.turn_id.clone())),
        }
    }

    /// `line` is on its way to the session, which reads `says` for it as a turn of its own:
    /// ahead of the others when it goes to the `front`.
    pub(crate) fn sent(&mut self, line: Line, says: &str, front: bool) -> Ticket {
        self.sends(line, says.to_owned(), false, front)
    }

    /// `files` of them go with the line of `ticket`.
    pub(crate) fn carries(&mut self, ticket: Ticket, files: usize) {
        if let Some(sent) = self.sent.iter_mut().find(|sent| sent.ticket == ticket) {
            sent.files = files;
        }
    }

    /// The unsent message `id`, which is shown as `line`, is on its way to the session.
    pub(crate) fn sent_after_all(&mut self, id: QueueId, line: Line, says: &str) -> Ticket {
        let ticket = self.sends(line, says.to_owned(), false, false);
        if let Some(sent) = self.sent.last_mut() {
            sent.unsent = Some(id);
        }
        ticket
    }

    /// `line` is on its way to the turn that runs.
    pub(crate) fn steered(&mut self, line: Line) -> Ticket {
        let says = line.draft.text.clone();
        self.sends(line, says, true, false)
    }

    fn sends(&mut self, line: Line, says: String, steering: bool, front: bool) -> Ticket {
        let ticket = Ticket(self.tickets);
        self.tickets += 1;
        self.sent.push(Sent {
            ticket,
            line,
            says,
            files: 0,
            steering,
            front,
            unsent: None,
            turn: None,
            hidden: None,
        });
        ticket
    }

    /// The session took the line of `ticket` for the turn that `delivery` names, which has
    /// `begun` or not. Answers what was typed.
    pub(crate) fn answered(
        &mut self,
        ticket: Ticket,
        delivery: &Delivery,
        begun: bool,
    ) -> Option<String> {
        let at = self.sent.iter().position(|sent| sent.ticket == ticket)?;
        let sent = &mut self.sent[at];
        let typed = sent.line.draft.text.clone();
        if let Some(id) = sent.unsent.take() {
            self.unsent.retain(|left| left.input.id != id);
        }
        let (turn, steering) = match delivery {
            Delivery::Steered(turn) => (turn, true),
            Delivery::Queued(turn) => (turn, false),
            _ => {
                self.sent.remove(at);
                return Some(typed);
            }
        };
        let taken_for_it = sent.hidden == Some(Hidden::As(turn.clone()));
        sent.steering = steering;
        sent.turn = Some(turn.clone());
        sent.hidden = None;
        let listed = self.waiting.iter().any(|known| sent.is(&known.input));
        if taken_for_it || listed || (begun && !steering) {
            self.sent.remove(at);
        }
        Some(typed)
    }

    /// Take back the line of `ticket`, which the session did not take.
    pub(crate) fn taken_back(&mut self, ticket: Ticket) -> Option<Returned> {
        let at = self.sent.iter().position(|sent| sent.ticket == ticket)?;
        let sent = self.sent.remove(at);
        Some(Returned {
            ticket,
            line: sent.line,
            says: sent.says,
            files: sent.files,
        })
    }

    /// Whether the session has not said yet what becomes of a line from here.
    pub(crate) fn is_owed_an_answer(&self) -> bool {
        self.sent.iter().any(|sent| sent.turn.is_none())
    }

    /// `turn` began, so the message that opened it does not wait any more. It is the oldest
    /// line from here when it is no message that was listed, until the session answers for
    /// that line.
    pub(crate) fn begun(&mut self, turn: &TurnId) {
        let left = std::mem::take(&mut self.left);
        let opens = |waits: &Waiting| !waits.input.steering && waits.input.turn_id == *turn;
        let known = left.iter().chain(&self.waiting).any(opens);
        self.waiting.retain(|waits| !opens(waits));
        let sent = self.sent.len();
        self.sent
            .retain(|sent| sent.steering || sent.turn.as_ref() != Some(turn));
        if known || self.sent.len() != sent {
            return;
        }
        let mut unanswered = self.sent.iter_mut();
        let oldest =
            unanswered.find(|sent| !sent.steering && sent.turn.is_none() && sent.hidden.is_none());
        if let Some(oldest) = oldest {
            oldest.hidden = Some(Hidden::As(turn.clone()));
        }
    }

    /// `turn` ended, so what it did not read runs next, in the order it was typed.
    pub(crate) fn over(&mut self, turn: &TurnId) {
        for sent in &mut self.sent {
            if sent.steering && sent.turn.as_ref() == Some(turn) {
                (sent.steering, sent.front, sent.turn) = (false, true, None);
            }
        }
        self.over = Some(turn.clone());
    }

    /// `turn` read a steered message that says `text` and that the session never listed. It
    /// is the line with those words, or else the oldest, since hooks can have changed them.
    pub(crate) fn read(&mut self, turn: &TurnId, text: &str) {
        let same = |sent: &Sent| sent.steers(turn) && sent.says == text;
        let at = self.sent.iter().position(same);
        let at = at.or_else(|| self.sent.iter().position(|sent| sent.steers(turn)));
        if let Some(at) = at {
            self.sent.remove(at);
        }
    }

    /// A hook refused what `turn` was to read next.
    pub(crate) fn refused(&mut self, turn: &TurnId) {
        if let Some(at) = self.sent.iter().position(|sent| sent.steers(turn)) {
            self.sent.remove(at);
        }
    }

    /// The message `id` will not be sent. The session says so before it lists the others.
    /// Answers what it said when it was sent from here.
    pub(crate) fn withdrawn(&mut self, id: &QueueId) -> Option<String> {
        self.unsent.retain(|left| left.input.id != *id);
        let is = |waits: &Waiting| waits.input.id == *id;
        if let Some(at) = self.waiting.iter().position(is) {
            self.left.push(self.waiting.remove(at));
        }
        let left = self.left.iter().rfind(|waits| is(waits));
        self.withdrawn = left.map(|waits| waits.input.text.clone());
        self.withdrawn.clone().filter(|_| self.mine.remove(id))
    }

    /// What the message said that will not be sent, of which the reason is being told: the one
    /// that was withdrawn, or else the oldest that waits for `turn`, or for one to begin.
    pub(crate) fn taken_off(&mut self, turn: Option<&TurnId>) -> Option<String> {
        self.withdrawn.take().or_else(|| {
            let oldest = match turn {
                Some(turn) => self.sent.iter().find(|sent| sent.steers(turn)),
                None => self.sent.iter().find(|sent| !sent.steering),
            };
            oldest.map(|sent| sent.says.clone())
        })
    }

    /// The session is at rest. What it lists is its own to give up.
    pub(crate) fn give_up(&mut self) {
        self.sent.retain(|sent| sent.turn.is_none());
        for sent in &mut self.sent {
            sent.hidden = Some(Hidden::GivenUp);
        }
    }

    /// Whether the session owes a turn for what waits.
    pub(crate) fn owes(&self) -> bool {
        !self.queued().is_empty()
    }

    /// What waits for a turn of its own, the next to run first.
    pub(crate) fn queued(&self) -> Vec<&str> {
        let listed = self.waiting.iter().filter(|waits| !self.steers(waits));
        let listed = listed.map(|waits| waits.shown.as_str());
        let on_the_way = |front: bool| {
            self.on_the_way(false)
                .filter(move |sent| sent.front == front)
        };
        on_the_way(true)
            .map(Sent::shown)
            .chain(listed)
            .chain(on_the_way(false).map(Sent::shown))
            .collect()
    }

    /// What waits for a person to send it, the oldest first, but for the message that is
    /// `open`. No turn is owed for it.
    pub(crate) fn unsent(&self, open: Option<&QueueId>) -> Vec<&str> {
        let left = self.undecided(open);
        left.map(|left| left.shown.as_str()).collect()
    }

    fn undecided(&self, open: Option<&QueueId>) -> impl Iterator<Item = &Unsent> {
        let sent = |id: &QueueId| {
            self.sent
                .iter()
                .any(|sent| sent.unsent.as_ref() == Some(id))
        };
        let left = self.unsent.iter();
        left.filter(move |left| open != Some(&left.input.id) && !sent(&left.input.id))
    }

    /// What a person can still decide about, the first of it first: what was never sent but
    /// for the one that is `open`, and then what is queued.
    pub(crate) fn decidable(&self, open: Option<&QueueId>) -> Vec<Found> {
        let queued = self.waiting.iter().filter(|waits| !self.steers(waits));
        let unsent = self.undecided(open).map(Unsent::found);
        unsent.chain(queued.map(Waiting::found)).collect()
    }

    /// The end that a person would open a message at: what was never sent is the first of
    /// them, and of what is queued they mean the one they sent last.
    pub(crate) fn opens(&self) -> Option<End> {
        if !self.unsent.is_empty() {
            return Some(End::First);
        }
        let queued = self.waiting.iter().any(|waits| !self.steers(waits));
        queued.then_some(End::Last)
    }

    /// Whether a line is shown as queued that the session has not listed yet.
    pub(crate) fn expects(&self) -> bool {
        self.on_the_way(false).next().is_some()
    }

    /// What the running turn reads at its next round, the oldest first.
    pub(crate) fn steering(&self) -> Vec<&str> {
        let listed = self.waiting.iter().filter(|waits| self.steers(waits));
        listed
            .map(|waits| waits.shown.as_str())
            .chain(self.on_the_way(true).map(Sent::shown))
            .collect()
    }

    fn on_the_way(&self, steering: bool) -> impl Iterator<Item = &Sent> {
        let shown = self.sent.iter().filter(|sent| sent.hidden.is_none());
        shown.filter(move |sent| sent.steering == steering)
    }

    fn steers(&self, waits: &Waiting) -> bool {
        waits.input.steering && self.over.as_ref() != Some(&waits.input.turn_id)
    }
}

impl Sent {
    fn shown(&self) -> &str {
        &self.line.draft.text
    }

    /// Whether it is shown as one that `turn` is to read.
    fn steers(&self, turn: &TurnId) -> bool {
        self.steering && self.hidden.is_none() && self.turn.as_ref() == Some(turn)
    }
}

/// The line that ran the skills whose words `text` is, if it is.
fn ran(text: &str) -> Option<String> {
    let skills = skill_turns(text);
    if skills.is_empty() {
        return None;
    }
    let names = skills.iter().map(|name| format!("/{name}"));
    let arguments = text.rsplit_once("\n\nARGUMENTS: ");
    let words = names.chain(arguments.map(|(_, arguments)| arguments.to_owned()));
    Some(words.collect::<Vec<_>>().join(" "))
}

/// What is shown for a message that says `text` and carries `files`, or that a command made
/// of `line`: what it said is not what anybody typed.
fn shown(line: Option<&str>, text: &str, files: &[String]) -> String {
    let shown = line.unwrap_or(text);
    let shown = match shown.trim().is_empty() {
        true => files.join(", "),
        false => shown.to_owned(),
    };
    display_safe(&shown).into_owned()
}

#[cfg(test)]
pub(crate) mod fake;
#[cfg(test)]
mod tests;

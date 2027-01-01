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
//!
//! A line that the session took is kept until a turn reads it ([`taken`]).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use servo_agent_plugin_sdk::{
    Delivery, QueueId, QueuedFile, QueuedInput, TurnId, TurnReason, UnsentInput, Withdrawal,
    display_safe,
};

use servo_agent_plugin_sdk::skill_turns;

use crate::app::accepted;
use crate::held::Line;
use crate::input::{Draft, label};
use taken::{Taken, TakenLine};

mod taken;

/// Names a line that was sent from here, for the answer to it. The one that was sent first is
/// the least of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Ticket(u64);

/// A line that the session did not take, or that no turn read.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Returned {
    pub(crate) ticket: Ticket,
    /// As it was typed.
    pub(crate) line: Line,
    /// What the session was sent for it.
    pub(crate) says: String,
    /// Whether files went with it that only the session had.
    pub(crate) had_files: bool,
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

/// What the dock shows for a message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Labelled {
    text: String,
    /// Where the labels of its files are in `text`, in order.
    labels: Vec<Range<usize>>,
}

impl Labelled {
    fn push(&mut self, text: &str) {
        self.text.push_str(&display_safe(text));
    }

    fn push_label(&mut self, label: &str) {
        let from = self.text.len();
        self.push(label);
        self.labels.push(from..self.text.len());
    }

    /// A line as it was typed, with its labels where they were.
    fn typed(draft: &Draft) -> Self {
        let mut shown = Self::default();
        let mut at = 0;
        for placed in &draft.placed {
            shown.push(&draft.text[at..placed.range.start]);
            shown.push_label(&draft.text[placed.range.clone()]);
            at = placed.range.end;
        }
        shown.push(&draft.text[at..]);
        shown
    }

    /// A message that says `text`, whose files have no place in it: they go first, as they do
    /// to the model. A command made it of `line`, when there is one: what it said is not what
    /// anybody typed.
    fn sent(line: Option<&str>, text: &str, files: &[QueuedFile]) -> Self {
        let mut shown = Self::default();
        let mut labels: Vec<String> = Vec::with_capacity(files.len());
        for file in files {
            let kind = (!file.kind.is_empty()).then_some(&*file.kind);
            let label = label(kind, &file.name, |it| {
                labels.iter().any(|known| known == it)
            });
            if !shown.labels.is_empty() {
                shown.push(" ");
            }
            shown.push_label(&label);
            labels.push(label);
        }
        let words = line.unwrap_or(text);
        if shown.labels.is_empty() {
            shown.push(words);
        } else if !words.trim().is_empty() {
            shown.push(" ");
            shown.push(words);
        }
        shown
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn labels(&self) -> &[Range<usize>] {
        &self.labels
    }
}

#[cfg(test)]
impl PartialEq<str> for Labelled {
    fn eq(&self, text: &str) -> bool {
        self.text == text
    }
}

/// A message that the session lists.
#[derive(Debug)]
struct Waiting {
    input: QueuedInput,
    /// The line that a command made it of.
    line: Option<String>,
    /// What is shown for it.
    shown: Labelled,
}

impl Waiting {
    /// `typed` is what is shown for the line that was typed here for it.
    fn of(input: QueuedInput, line: Option<&String>, typed: Option<&Labelled>) -> Self {
        let line = line.cloned().or_else(|| ran(&input.text));
        Self {
            shown: match typed {
                Some(typed) => typed.clone(),
                None => Labelled::sent(
                    line.as_deref(),
                    &input.text,
                    &listed(&input.files, &input.attachments),
                ),
            },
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
    shown: Labelled,
}

impl Unsent {
    fn of(input: UnsentInput) -> Self {
        let line = ran(&input.text);
        Self {
            shown: Labelled::sent(
                line.as_deref(),
                &input.text,
                &listed(&input.files, &input.attachments),
            ),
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
    /// As it was typed, to be given back.
    line: Line,
    /// What is shown for it, also once the session lists it.
    shown: Labelled,
    /// What the session was sent for it, which for a command is not what was typed.
    says: String,
    /// Whether files go with it that only the session has.
    has_files: bool,
    steering: bool,
    front: bool,
    /// The message it is, when that was never sent until now.
    unsent: Option<QueueId>,
    stands: Stands,
    hidden: Option<Hidden>,
    /// The message in the list that is taken for it.
    met: Option<QueueId>,
}

/// What the session has said becomes of a line.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Stands {
    /// Nothing: the answer to it is still out.
    Asked,
    /// This turn is to read it.
    Reads(TurnId),
    /// The turn that was to read it is over, so one that begins next does. No answer is out
    /// for it any more, and nobody has said which turn that is.
    PutBack,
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
        match &self.stands {
            // A turn reads any number of steered lines, and one that has a turn to itself.
            Stands::Reads(turn) => *turn == waits.turn_id && (!self.steering || same()),
            Stands::Asked | Stands::PutBack => self.hidden.is_none() && same(),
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
    /// What is shown for the messages that were typed here with files on them, which the
    /// session lists without saying where in the line they were.
    placed: HashMap<QueueId, Labelled>,
    /// What left the list since a turn last began, whose turns are not those of a line
    /// from here.
    left: Vec<Waiting>,
    taken: Taken,
    /// Whether the session named the message of which it says next that it was refused.
    named: bool,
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
        self.placed.retain(|id, _| is_listed(id));
        self.mine.retain(is_listed);
        self.taken.listed(&queue);
        let gone = before
            .into_iter()
            .filter(|known| !is_listed(&known.input.id));
        self.left.extend(gone);
        let waits = |input: QueuedInput| {
            let line = self.lines.get(&input.id);
            let typed = self.placed.get(&input.id);
            Waiting::of(input, line, typed)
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
        let line = sent.line.draft.words();
        if sent.says != line {
            self.lines.insert(waits.id.clone(), line);
        } else if !sent.shown.labels.is_empty() && sent.says == waits.text {
            self.placed.insert(waits.id.clone(), sent.shown.clone());
        }
        sent.met = Some(waits.id.clone());
        match sent.stands.clone() {
            Stands::Reads(turn) => self.takes(at, turn),
            Stands::PutBack => self.takes(at, waits.turn_id.clone()),
            Stands::Asked => sent.hidden = Some(Hidden::As(waits.turn_id.clone())),
        }
    }

    /// The session's own word is there for the line at `at`, which `turn` is to read.
    fn takes(&mut self, at: usize, turn: TurnId) {
        let sent = self.sent.remove(at);
        self.taken.keep(TakenLine {
            turn,
            steering: sent.steering,
            id: sent.met.clone(),
            line: sent.returned(),
        });
    }

    /// A turn read the message `id`, which is the one it begins with unless it was `steered`.
    pub(crate) fn heard(&mut self, id: Option<QueueId>, steered: bool) {
        self.taken.read(id, steered);
    }

    /// The lines from here that no turn read, and how the one that was to read each ended.
    pub(crate) fn unread(&mut self) -> Vec<(Returned, TurnReason)> {
        self.taken.unread()
    }

    /// Some of what the session said was not heard, so what became of the lines from here is
    /// not known.
    pub(crate) fn missed_some(&mut self) {
        self.taken.missed_some();
    }

    /// `line` is on its way to the session, which reads `says` for it as a turn of its own:
    /// ahead of the others when it goes to the `front`.
    pub(crate) fn sent(&mut self, line: Line, says: &str, front: bool) -> Ticket {
        self.sends(line, says.to_owned(), false, front)
    }

    /// The unsent message `found`, which is shown as `line`, is on its way to the session.
    pub(crate) fn sent_after_all(&mut self, found: &Found, line: Line) -> Ticket {
        let ticket = self.sends(line, found.text.clone(), false, false);
        if let Some(sent) = self.sent.last_mut() {
            sent.unsent = Some(found.id.clone());
            sent.has_files = found.files > 0;
            if let Some(left) = self.unsent.iter().find(|left| left.input.id == found.id) {
                sent.shown = left.shown.clone();
            }
        }
        ticket
    }

    /// `line` is on its way to the turn that runs.
    pub(crate) fn steered(&mut self, line: Line) -> Ticket {
        let says = line.draft.words();
        self.sends(line, says, true, false)
    }

    fn sends(&mut self, line: Line, says: String, steering: bool, front: bool) -> Ticket {
        if !self.is_owed_an_answer() {
            self.taken.forget();
        }
        let ticket = Ticket(self.tickets);
        self.tickets += 1;
        self.sent.push(Sent {
            ticket,
            shown: Labelled::typed(&line.draft),
            line,
            says,
            has_files: false,
            steering,
            front,
            unsent: None,
            stands: Stands::Asked,
            hidden: None,
            met: None,
        });
        ticket
    }

    /// The session took the line of `ticket` for the turn that `delivery` names, which has
    /// `begun` or not.
    pub(crate) fn answered(&mut self, ticket: Ticket, delivery: &Delivery, begun: bool) {
        let Some(at) = self.sent.iter().position(|sent| sent.ticket == ticket) else {
            return;
        };
        let sent = &mut self.sent[at];
        if let Some(id) = sent.unsent.take() {
            self.unsent.retain(|left| left.input.id != id);
        }
        let (turn, steering) = match delivery {
            Delivery::Steered(turn) => (turn, true),
            Delivery::Queued(turn) => (turn, false),
            _ => {
                self.sent.remove(at);
                return;
            }
        };
        let taken_for_it = sent.hidden == Some(Hidden::As(turn.clone()));
        sent.steering = steering;
        sent.stands = Stands::Reads(turn.clone());
        sent.hidden = None;
        let listed = self.waiting.iter().find(|known| sent.is(&known.input));
        if let Some(listed) = listed {
            sent.met = Some(listed.input.id.clone());
        } else if !taken_for_it {
            sent.met = None;
        }
        if taken_for_it || listed.is_some() || (begun && !steering) {
            self.takes(at, turn.clone());
        } else if steering && self.over.as_ref() == Some(turn) {
            // That one ended before the answer was heard.
            self.sent[at].put_back();
        }
    }

    /// Take back the line of `ticket`, which the session did not take.
    pub(crate) fn taken_back(&mut self, ticket: Ticket) -> Option<Returned> {
        let at = self.sent.iter().position(|sent| sent.ticket == ticket)?;
        Some(self.sent.remove(at).returned())
    }

    /// Whether the session has not said yet what becomes of a line from here: it has not
    /// answered for it, or `turn`, the one that runs, has not read it. With none running it
    /// is that of the one that begins next.
    pub(crate) fn is_undecided(&self, turn: Option<&TurnId>) -> bool {
        let is_next = |reads: &TurnId| turn.is_none_or(|turn| turn == reads);
        let answered = self.sent.iter().filter(|sent| !sent.steering);
        let answered = answered.filter_map(Sent::turn);
        let mut turns = answered.chain(self.taken.opens());
        let put_back = |sent: &Sent| sent.stands == Stands::PutBack;
        self.is_owed_an_answer()
            || turns.any(is_next)
            || (turn.is_none() && self.sent.iter().any(put_back))
    }

    fn is_owed_an_answer(&self) -> bool {
        self.sent.iter().any(|sent| sent.stands == Stands::Asked)
    }

    /// `turn` began, so the message that opened it does not wait any more. It is the oldest
    /// line from here when it is no message that was listed, until the session answers for
    /// that line.
    pub(crate) fn begun(&mut self, turn: &TurnId) {
        let left = std::mem::take(&mut self.left);
        let opens = |waits: &Waiting| !waits.input.steering && waits.input.turn_id == *turn;
        let known = left.iter().chain(&self.waiting).any(opens);
        self.waiting.retain(|waits| !opens(waits));
        let opens = |sent: &Sent| !sent.steering && sent.turn() == Some(turn);
        let sent = self.sent.iter().position(opens);
        if let Some(at) = sent {
            self.takes(at, turn.clone());
        }
        self.taken.begun(turn);
        self.named = false;
        if known || sent.is_some() {
            return;
        }
        // What the turn before it did not read goes ahead of the rest.
        let put_back = |sent: &Sent| sent.stands == Stands::PutBack;
        if let Some(at) = self.sent.iter().position(put_back) {
            return self.takes(at, turn.clone());
        }
        let mut unanswered = self.sent.iter_mut();
        let oldest = unanswered
            .find(|sent| !sent.steering && sent.stands == Stands::Asked && sent.hidden.is_none());
        if let Some(oldest) = oldest {
            oldest.hidden = Some(Hidden::As(turn.clone()));
        }
    }

    /// `turn` ended for `reason`, so what it did not read runs next, in the order it was
    /// typed. Only the message that it was to begin with does not.
    pub(crate) fn over(&mut self, turn: &TurnId, reason: TurnReason) {
        self.taken.over(turn, reason);
        for sent in &mut self.sent {
            if sent.steering && sent.turn() == Some(turn) {
                sent.put_back();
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

    /// What `turn` was to read next was refused.
    pub(crate) fn refused(&mut self, turn: &TurnId) {
        if std::mem::take(&mut self.named) {
            return;
        }
        if let Some(at) = self.sent.iter().position(|sent| sent.steers(turn)) {
            self.sent.remove(at);
        }
    }

    /// The message `id` will not be sent. The session says so before it lists the others.
    /// Answers what it said when it was sent from here.
    pub(crate) fn withdrawn(&mut self, id: &QueueId, why: Withdrawal) -> Option<String> {
        self.named = why == Withdrawal::Refused;
        self.taken.withdrawn(id, why);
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
    /// that was withdrawn, or else the oldest that waits for `turn`, or for one to begin. Its
    /// line stays where it is, so it is not given back.
    pub(crate) fn taken_off(&mut self, turn: Option<&TurnId>) -> Option<String> {
        self.taken.stays(turn.is_none());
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
        let waiting = &self.waiting;
        self.taken
            .give_up(|id| waiting.iter().any(|waits| waits.input.id == *id));
        self.sent.retain(|sent| sent.stands == Stands::Asked);
        for sent in &mut self.sent {
            sent.hidden = Some(Hidden::GivenUp);
        }
    }

    /// The line that the next turn begins with, if it is one from here.
    pub(crate) fn next_line(&self) -> Option<&Line> {
        let mut listed = self.waiting.iter().filter(|waits| !self.steers(waits));
        if listed
            .next()
            .is_some_and(|waits| !self.mine.contains(&waits.input.id))
        {
            return None;
        }
        let sent = self.on_the_way(false);
        let sent = sent.map(|sent| (!sent.front, sent.ticket, &sent.line));
        let taken = self
            .taken
            .opening()
            .map(|line| (true, line.ticket, &line.line));
        let next = sent
            .chain(taken)
            .min_by_key(|(behind, ticket, _)| (*behind, *ticket));
        next.map(|(.., line)| line)
    }

    /// Whether the session owes a turn for what waits.
    pub(crate) fn owes(&self) -> bool {
        !self.queued().is_empty()
    }

    /// What waits for a turn of its own, the next to run first.
    pub(crate) fn queued(&self) -> Vec<&Labelled> {
        let listed = self.waiting.iter().filter(|waits| !self.steers(waits));
        let listed = listed.map(|waits| &waits.shown);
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
    pub(crate) fn unsent(&self, open: Option<&QueueId>) -> Vec<&Labelled> {
        let left = self.undecided(open);
        left.map(|left| &left.shown).collect()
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
    pub(crate) fn steering(&self) -> Vec<&Labelled> {
        let listed = self.waiting.iter().filter(|waits| self.steers(waits));
        listed
            .map(|waits| &waits.shown)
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
    fn returned(self) -> Returned {
        Returned {
            ticket: self.ticket,
            line: self.line,
            says: self.says,
            had_files: self.has_files,
        }
    }

    fn shown(&self) -> &Labelled {
        &self.shown
    }

    /// The turn that the session said will read it.
    fn turn(&self) -> Option<&TurnId> {
        match &self.stands {
            Stands::Reads(turn) => Some(turn),
            Stands::Asked | Stands::PutBack => None,
        }
    }

    /// Its turn is over without it, so it goes ahead of what waits for the next.
    fn put_back(&mut self) {
        (self.steering, self.front, self.stands) = (false, true, Stands::PutBack);
    }

    /// Whether it is shown as one that `turn` is to read.
    fn steers(&self, turn: &TurnId) -> bool {
        self.steering && self.hidden.is_none() && self.turn() == Some(turn)
    }
}

/// The files of a message in the list. A host that is older than this terminal says only what
/// they are called.
fn listed<'a>(files: &'a [QueuedFile], names: &[String]) -> Cow<'a, [QueuedFile]> {
    match files.is_empty() {
        true => names.iter().map(QueuedFile::new).collect(),
        false => files.into(),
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

#[cfg(test)]
pub(crate) mod fake;
#[cfg(test)]
mod tests;

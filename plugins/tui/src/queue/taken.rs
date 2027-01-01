//! The lines from here that the session took, until it is known what became of each.
//!
//! A turn can be over with its message in no log: when it is stopped while it waits for the
//! provider's key, or when a hook refuses the message. The words are then the person's again.
//!
//! The session says what became of a message by the turn that it opens or by its name in the
//! list, and can say so before it answers for the line that the message was made of. What it
//! says meanwhile is kept for that answer.

use servo_agent_plugin_sdk::{QueueId, QueuedInput, TurnId, TurnReason, Withdrawal};

use super::Returned;

#[derive(Debug)]
pub(super) struct TakenLine {
    pub(super) line: Returned,
    /// The turn that is to read it.
    pub(super) turn: TurnId,
    /// Whether that turn has another message to begin with.
    pub(super) steering: bool,
    /// Its name in the list, if it was ever there.
    pub(super) id: Option<QueueId>,
}

#[derive(Debug)]
enum Name {
    Turn(TurnId),
    Message(QueueId),
}

#[derive(Clone, Copy, Debug)]
enum Fate {
    /// A turn read it, or a person decided about it.
    Settled,
    /// The turn that was to read it ended like this without it.
    Unread(TurnReason),
}

impl TakenLine {
    fn is(&self, name: &Name) -> bool {
        match name {
            Name::Turn(turn) => !self.steering && self.turn == *turn,
            Name::Message(id) => self.id.as_ref() == Some(id),
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Taken {
    lines: Vec<TakenLine>,
    /// What was said of messages that no line is known to be yet, the first word on each
    /// being the one that holds.
    said: Vec<(Name, Fate)>,
    /// The messages that no turn will read, until the one that was to is over.
    refused: Vec<QueueId>,
    /// Whether it is known what became of the message of the turn that begins next. The
    /// session tells that first.
    told: bool,
    /// The turn that began last.
    began: Option<TurnId>,
    /// The lines that no turn read, and how the one that was to read each ended.
    unread: Vec<(Returned, TurnReason)>,
}

impl Taken {
    /// The lines that a turn has still to begin with.
    pub(super) fn opening(&self) -> impl Iterator<Item = &Returned> {
        let lines = self.lines.iter().filter(|taken| !taken.steering);
        lines.map(|taken| &taken.line)
    }

    /// Nothing that was said until now is about the line that is sent next.
    pub(super) fn forget(&mut self) {
        self.said.clear();
    }

    pub(super) fn keep(&mut self, taken: TakenLine) {
        let said = self.said.iter().find(|(name, _)| taken.is(name));
        match said.map(|(_, fate)| *fate) {
            Some(fate) => self.settle(taken, fate),
            None => self.lines.push(taken),
        }
    }

    fn settle(&mut self, taken: TakenLine, fate: Fate) {
        if let Fate::Unread(ended) = fate {
            self.unread.push((taken.line, ended));
        }
    }

    fn say(&mut self, name: Name, fate: Fate) {
        match self.lines.iter().position(|taken| taken.is(&name)) {
            Some(at) => {
                let taken = self.lines.remove(at);
                self.settle(taken, fate);
            }
            None => self.said.push((name, fate)),
        }
    }

    /// What a turn did not read is listed again, for one of its own.
    pub(super) fn listed(&mut self, queue: &[QueuedInput]) {
        for taken in &mut self.lines {
            let mut queue = queue.iter();
            if let Some(waits) = queue.find(|waits| taken.id.as_ref() == Some(&waits.id)) {
                (taken.turn, taken.steering) = (waits.turn_id.clone(), waits.steering);
            }
        }
    }

    /// A turn read the message `id`, which is the one it begins with unless it was `steered`.
    pub(super) fn read(&mut self, id: Option<QueueId>, steered: bool) {
        self.told |= !steered;
        if let Some(id) = id {
            self.say(Name::Message(id), Fate::Settled);
        }
    }

    pub(super) fn begun(&mut self, turn: &TurnId) {
        if std::mem::take(&mut self.told) {
            self.say(Name::Turn(turn.clone()), Fate::Settled);
        }
        self.began = Some(turn.clone());
    }

    pub(super) fn over(&mut self, turn: &TurnId, reason: TurnReason) {
        for id in std::mem::take(&mut self.refused) {
            self.say(Name::Message(id), Fate::Unread(reason));
        }
        // Of one whose beginning was not heard, neither was what it read.
        let fate = match self.began.as_ref() == Some(turn) {
            true => Fate::Unread(reason),
            false => Fate::Settled,
        };
        self.say(Name::Turn(turn.clone()), fate);
    }

    pub(super) fn withdrawn(&mut self, id: &QueueId, why: Withdrawal) {
        match why {
            // The reason is on the screen once the turn is over, and the words go under it.
            Withdrawal::Interrupted | Withdrawal::Refused => self.refused.push(id.clone()),
            _ => self.say(Name::Message(id.clone()), Fate::Settled),
        }
    }

    /// The line of the message that is refused now stays on the screen, with the reason. It
    /// is the one that `opens` a turn, or one that was to be read by the turn that runs.
    pub(super) fn stays(&mut self, opens: bool) {
        self.told |= opens;
        self.refused.clear();
    }

    /// Some of what the session said was not heard. A line that may have been read is not
    /// given back, or it would be sent twice.
    pub(super) fn missed_some(&mut self) {
        self.lines.clear();
        self.told = true;
    }

    /// The session is at rest, and says no more of a line that is not `listed`: only the end
    /// of the turn that did not read a message can still be on its way.
    pub(super) fn give_up(&mut self, listed: impl Fn(&QueueId) -> bool) {
        let named = |id: &QueueId| listed(id) || self.refused.contains(id);
        self.lines
            .retain(|taken| taken.id.as_ref().is_some_and(named));
    }

    /// The turns that have still to read the message they begin with, if it is from here.
    pub(super) fn opens(&self) -> impl Iterator<Item = &TurnId> {
        let lines = self.lines.iter().filter(|taken| !taken.steering);
        lines.map(|taken| &taken.turn)
    }

    /// The lines that no turn read, and how the one that was to read each ended.
    pub(super) fn unread(&mut self) -> Vec<(Returned, TurnReason)> {
        std::mem::take(&mut self.unread)
    }
}

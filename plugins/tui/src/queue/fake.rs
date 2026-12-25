//! What waits in a fake session, kept as a real one keeps it.

use servo_agent_sdk::{Input, Moment, QueueId, QueuedInput, TurnId, UnsentInput};

#[derive(Debug, Default)]
pub(crate) struct FakeQueue {
    named: usize,
    queue: Vec<(QueuedInput, Input)>,
    unsent: Vec<(UnsentInput, Input)>,
}

impl FakeQueue {
    fn name(&mut self) -> QueueId {
        self.named += 1;
        QueueId::new(format!("queue_{}", self.named))
    }

    /// `input` waits for `turn`, whoever sent it.
    pub(crate) fn waits(&mut self, input: Input, turn: TurnId) -> QueueId {
        let id = self.name();
        let waits = QueuedInput::new(id.clone(), turn, input.text.clone())
            .with_attachments(names(&input))
            .with_expand(input.expand.clone());
        let at = if input.front { 0 } else { self.queue.len() };
        self.queue.insert(at, (waits, input));
        id
    }

    /// `input` still waited when the session was last open.
    pub(crate) fn left(&mut self, input: Input) -> QueueId {
        let id = self.name();
        let left = UnsentInput::new(id.clone(), input.text.clone())
            .with_attachments(names(&input))
            .with_expand(input.expand.clone());
        self.unsent.push((left, input));
        id
    }

    pub(crate) fn listed(&self) -> (Vec<QueuedInput>, Vec<UnsentInput>) {
        let queue = self.queue.iter().map(|(waits, _)| waits.clone());
        let unsent = self.unsent.iter().map(|(left, _)| left.clone());
        (queue.collect(), unsent.collect())
    }

    pub(crate) fn moment(&self) -> Moment {
        let (queue, unsent) = self.listed();
        Moment::default().with_queue(queue).with_unsent(unsent)
    }
}

fn names(input: &Input) -> Vec<String> {
    let files = input.attachments.iter();
    files.map(|file| file.name().to_owned()).collect()
}

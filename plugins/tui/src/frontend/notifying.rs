//! Telling the person what the session on screen wants of them while they are elsewhere.

use std::time::Instant;

use servo_agent_sdk::{EventPayload, NotifyMethod, OwnerNotice, OwnerNotices, StreamItem};

use super::Attended;

/// What there is to tell, and how much of it was.
#[derive(Default)]
pub(super) struct Telling {
    notices: OwnerNotices,
    sent: usize,
    /// Whether the session was told that nobody looks at it here.
    away: bool,
}

impl Attended<'_> {
    /// Take in what the session wants the person to know, if `item` says so.
    pub(super) fn notify_of(&mut self, item: &StreamItem) {
        let StreamItem::Event { event, .. } = item else {
            return;
        };
        let EventPayload::Transient(what) = &event.payload else {
            return;
        };
        let Some(notice) = self.shared.app().notifications.notice(what) else {
            return;
        };
        let now = Instant::now();
        // Whoever has the terminal in front of them sees it there.
        if self.shared.away(now) {
            let due = self.telling.notices.take_in(notice, now);
            self.tell(due);
        }
    }

    /// Say what has waited long enough, unless the person has come back, and have the session
    /// know whether they are here.
    pub(super) fn follow_notices(&mut self) {
        let now = Instant::now();
        let away = self.shared.away(now);
        if std::mem::replace(&mut self.telling.away, away) != away {
            self.session.set_in_view(!away);
        }
        if away {
            let due = self.telling.notices.due(now);
            self.tell(due);
        } else {
            self.telling.notices.seen();
        }
    }

    fn tell(&mut self, due: Option<OwnerNotice>) {
        let Some(notice) = due else {
            return;
        };
        let method: NotifyMethod = self.shared.app().notifications.method;
        let title = self.session.title();
        let title = title.map(|title| self.session.redact_text(&title));
        self.telling.sent += 1;
        // Two tabs of one terminal must not replace each other's.
        let id = format!("servo-{}-{}", std::process::id(), self.telling.sent);
        self.shared.tell(method, title.as_deref(), &notice, &id);
    }
}

#[cfg(test)]
mod tests;

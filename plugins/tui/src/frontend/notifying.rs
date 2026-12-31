//! Telling the person what the session on screen wants of them while they are elsewhere.

use std::time::Instant;

use servo_agent_sdk::{EventPayload, NotifyMethod, OwnerNotice, OwnerNotices, StreamItem};

use super::Attended;
use crate::tab::{Stands, Takes};

/// What there is to tell, and how much of it was.
#[derive(Default)]
pub(super) struct Telling {
    notices: OwnerNotices,
    sent: usize,
    /// Whether the session was told that nobody looks at it here.
    away: bool,
    tab: Named,
}

/// What the terminal's tab says.
#[derive(Default)]
struct Named {
    takes: Option<Takes>,
    stands: Stands,
    /// The title of the session, and as it can be shown.
    title: Option<(String, String)>,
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

    /// Have the terminal's tab say what the session is called and how it stands.
    pub(super) fn follow_tab(&mut self) {
        let away = self.telling.away;
        let tab = &mut self.telling.tab;
        {
            let app = self.shared.app();
            if !app.look.tab_status {
                return;
            }
            tab.stands = tab.stands.next(&app, away);
        }
        let title = self.session.title();
        if tab.title.as_ref().map(|(title, _)| title) != title.as_ref() {
            tab.title = title.map(|title| {
                let shown = self.session.redact_text(&title);
                (title, shown)
            });
        }
        let takes = *tab.takes.get_or_insert_with(Takes::here);
        let title = tab.title.as_ref().map(|(_, shown)| shown.as_str());
        self.shared.name_tab(takes, title, tab.stands);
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

//! What plugins give a conversation to begin with.

use std::sync::Arc;

use servo_agent_sdk::{HookPoint, Message, OpeningText, TranscriptEntry, hook_words, removed_ids};
use tokio_util::sync::CancellationToken;

use super::Session;
use crate::hooks::HookText;

/// The texts of the plugins, and whether they were asked for.
#[derive(Default)]
pub(super) struct Openings {
    pub(super) texts: Vec<Arc<dyn OpeningText>>,
    /// A conversation that began without a text is not given one later.
    asked: bool,
}

/// Where a text is in the conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Standing {
    Never,
    Lost,
    There,
}

impl Session {
    /// Record the texts that a conversation starts with, or that it had and lost. A turn that
    /// is cancelled meanwhile gets none, and the next one asks again.
    pub(super) async fn open_with_texts(&mut self, cancel: &CancellationToken) {
        if self.openings.texts.is_empty() || cancel.is_cancelled() {
            return;
        }
        let Some(session) = self.hooks.session_handle() else {
            return;
        };
        let replied =
            |entry: &Arc<TranscriptEntry>| matches!(entry.message, Message::Assistant { .. });
        let begins = !self.openings.asked && !self.transcript.entries().iter().any(replied);
        for text in self.openings.texts.clone() {
            let wanted = match self.standing(text.name()) {
                Standing::Never => begins,
                Standing::Lost => true,
                Standing::There => false,
            };
            if !wanted {
                continue;
            }
            let words = tokio::select! {
                biased;
                () = cancel.cancelled() => return,
                words = text.text(Arc::clone(&session)) => words,
            };
            let words = words.map(|words| self.redaction.redact_text(&words));
            let said = words.and_then(|words| {
                HookText::of_plugin(HookPoint::SessionStart, text.name(), &words, false)
            });
            if let Some(said) = said {
                self.record_hook_text(&said);
            }
        }
        self.openings.asked = true;
    }

    fn standing(&self, name: &str) -> Standing {
        let held = |entry: &&Arc<TranscriptEntry>| match &entry.message {
            Message::Report { content } => hook_words(content).is_some_and(|(of, _)| of == name),
            _ => false,
        };
        let mut held = self.transcript.entries().iter().filter(held).peekable();
        if held.peek().is_none() {
            return Standing::Never;
        }
        let removed = removed_ids(self.transcript.edits());
        match held.any(|entry| entry.id.as_ref().is_some_and(|id| !removed.contains(id))) {
            true => Standing::There,
            false => Standing::Lost,
        }
    }
}

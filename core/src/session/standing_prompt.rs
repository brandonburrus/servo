//! The system prompt a session goes on with while what it says changes.
//!
//! A session keeps the prompt its provider has cached. What a reload or a resume finds
//! different is put into one message at the end of the conversation, before the next
//! request. The prompt is written anew only when there is nothing left to keep.

use std::collections::BTreeSet;

use servo_agent_plugin_sdk::{
    CommittedPayload, ContextEdit, Event, EventPayload, Message, MsgId, PromptLayout, PromptPart,
    SessionInfo, Sha256Hex, removed_ids,
};

use super::{JOB_COMMAND, Session, SessionSettings, blob_ref};
use crate::config::CacheMode;
use crate::hash::sha256_hex;
use crate::prompt::changes::{Piece, difference};
use crate::prompt::{CORE_INDEX, IndexEntry, Prompt};

/// Why the provider's prompt cache cannot be used, so that the next request pays for all of it.
pub(super) const PROMPT_CHANGED: &str = "the system prompt changed";
pub(super) const ENCODER_CHANGED: &str = "this version of Servo writes requests in another way";
pub(super) const MARKERS_CHANGED: &str = "the cache markers were turned on or off";

/// What the model was told of the prompt, and what it would be told by a new one.
pub(super) struct StandingPrompt {
    /// The prompt as it would be written now.
    pub(super) fresh: Prompt,
    /// What the prompt in force says.
    base: Vec<PromptPart>,
    /// What each message after it said was different.
    told: Vec<(MsgId, Vec<PromptPart>)>,
    /// The context edits the last request carried, or `None` before the first.
    sent_edits: Option<usize>,
    /// Something else already changed what comes before the conversation.
    due: bool,
}

/// How a session that is opened again goes on.
pub(super) struct Reopened {
    /// The prompt in force.
    pub(super) prompt: Prompt,
    /// What the record of the resume has to keep of it, where no earlier record does.
    pub(super) layout: Option<PromptLayout>,
    /// Why the first request cannot use what the provider has cached, if it cannot.
    pub(super) cold: Vec<&'static str>,
    pub(super) standing: StandingPrompt,
}

impl StandingPrompt {
    /// A session that begins with `prompt`.
    pub(super) fn of(prompt: &Prompt) -> Self {
        Self {
            fresh: prompt.clone(),
            base: prompt.layout().as_ref().map(says).unwrap_or_default(),
            told: Vec::new(),
            sent_edits: None,
            due: false,
        }
    }

    /// What `events` say the model knows, with `fresh` as the prompt written now.
    pub(super) fn reopen(
        fresh: Prompt,
        events: &[Event],
        recorded: Option<&SessionInfo>,
        settings: &SessionSettings,
        encoder_version: Option<u32>,
    ) -> Reopened {
        let mut layout: Option<(&Sha256Hex, &PromptLayout)> = None;
        let mut told = Vec::new();
        let mut sent = None;
        for event in events {
            match &event.payload {
                EventPayload::SessionCreated {
                    system_prompt_sha256,
                    system_prompt_layout: Some(new),
                    ..
                }
                | EventPayload::SessionResumed {
                    system_prompt_sha256,
                    system_prompt_layout: Some(new),
                    ..
                }
                | EventPayload::SessionReloaded {
                    system_prompt_sha256,
                    system_prompt_layout: Some(new),
                    ..
                }
                | EventPayload::PromptRenewed {
                    system_prompt_sha256,
                    system_prompt_layout: new,
                    ..
                } => {
                    layout = Some((system_prompt_sha256, new));
                    told.clear();
                }
                EventPayload::DeveloperMessage {
                    msg_id,
                    prompt_changes,
                    ..
                } if !prompt_changes.is_empty() => {
                    told.push((msg_id.clone(), prompt_changes.clone()));
                }
                EventPayload::ModelRequest {
                    api,
                    encoder_version,
                    cache_markers,
                    context_edits,
                    ..
                } => sent = Some((api, *encoder_version, *cache_markers, *context_edits)),
                _ => {}
            }
        }
        let held = recorded.map(|info| &info.system_prompt_sha256);
        let layout = layout
            .filter(|(sha256, _)| Some(*sha256) == held)
            .map(|(_, layout)| layout);
        let mut standing = Self {
            told,
            sent_edits: sent.map(|(.., edits)| usize::try_from(edits).unwrap_or(usize::MAX)),
            ..Self::of(&fresh)
        };
        let markers = settings.reasoning.caching == CacheMode::Markers;
        let mut cold = Vec::new();
        if let Some((api, version, marked, _)) = sent
            && *api == settings.api
        {
            if marked != markers {
                cold.push(MARKERS_CHANGED);
            }
            if encoder_version.is_some_and(|encoder| encoder != version) {
                cold.push(ENCODER_CHANGED);
            }
        }
        if Some(&sha256_hex(fresh.text().as_bytes())) == held {
            if let Some(layout) = layout {
                standing.base = says(layout);
            }
            return Reopened {
                layout: fresh.layout().filter(|_| layout.is_none()),
                prompt: fresh,
                cold,
                standing,
            };
        }
        // Without a request there is nothing to keep, and nothing before the
        // conversation still counts for one that is encoded otherwise.
        let kept = if sent.is_none() || !cold.is_empty() {
            None
        } else {
            let found = standing.kept(&fresh, layout, held, settings);
            found.map_err(|why| cold.push(why)).ok()
        };
        match kept {
            Some((prompt, layout)) => {
                standing.base = says(layout);
                Reopened {
                    prompt,
                    layout: None,
                    cold,
                    standing,
                }
            }
            None => {
                // What they said is in the new prompt, so they are taken out.
                standing.due = true;
                Reopened {
                    layout: fresh.layout(),
                    prompt: fresh,
                    cold,
                    standing,
                }
            }
        }
    }

    /// The prompt the session has and its parts, or why it cannot go on with it.
    fn kept<'a>(
        &self,
        fresh: &Prompt,
        layout: Option<&'a PromptLayout>,
        held: Option<&Sha256Hex>,
        settings: &SessionSettings,
    ) -> Result<(Prompt, &'a PromptLayout), &'static str> {
        if fresh.pieces().is_none() {
            return Err(PROMPT_CHANGED);
        }
        let layout = layout.ok_or(
            "the system prompt changed, and the session is from a version of Servo that did not \
             keep what it was made of",
        )?;
        // `bash` is defined otherwise with `job` than without it, and comes first.
        let told = self.told.iter().flat_map(|(_, parts)| parts);
        if offers_jobs(layout.parts.iter().chain(told)) != offers_jobs(&self.base) {
            return Err("the `job` command was turned on or off, which changes the bash tool");
        }
        let store = settings.blobs.as_ref();
        let text = store
            .zip(held)
            .and_then(|(store, held)| store.read(&blob_ref(held)).ok())
            .filter(|bytes| Some(&sha256_hex(bytes)) == held)
            .and_then(|bytes| String::from_utf8(bytes).ok());
        let prompt = text
            .and_then(|text| fresh.recorded(text, layout))
            .ok_or("the stored system prompt of the session is missing or damaged")?;
        Ok((prompt, layout))
    }

    /// Whether a new prompt can take the place of the one in force without a word to the
    /// model, because no request carried that one yet, or cannot be compared with it.
    pub(super) fn replaceable(&self, fresh: &Prompt) -> bool {
        self.sent_edits.is_none() || fresh.pieces().is_none()
    }

    /// Go on with `fresh`, which is now the prompt in force.
    pub(super) fn replace(&mut self, fresh: &Prompt) {
        *self = Self {
            told: std::mem::take(&mut self.told),
            sent_edits: self.sent_edits,
            due: !self.told.is_empty(),
            ..Self::of(fresh)
        };
    }

    /// Write the prompt anew before the next request.
    pub(super) fn renew_next(&mut self) {
        self.due = true;
    }

    /// Note that a request goes out that carries `edits` context edits.
    pub(super) fn sent(&mut self, edits: usize) {
        self.sent_edits = Some(edits);
        self.due = false;
    }

    /// The messages about changes that the model still reads.
    fn in_view(&self, removed: &BTreeSet<MsgId>) -> Vec<MsgId> {
        let ids = self.told.iter().map(|(id, _)| id);
        ids.filter(|id| !removed.contains(id)).cloned().collect()
    }
}

/// What a prompt of `layout` says, the folder it names included.
fn says(layout: &PromptLayout) -> Vec<PromptPart> {
    let folder = Piece::folder(&layout.cwd).part();
    std::iter::once(folder)
        .chain(layout.parts.iter().cloned())
        .collect()
}

/// Whether the command that looks after jobs is there, by the last of `parts` on it.
fn offers_jobs<'a>(parts: impl IntoIterator<Item = &'a PromptPart>) -> bool {
    let of = |part: &&PromptPart| part.block == CORE_INDEX && part.name == JOB_COMMAND;
    let last = parts.into_iter().filter(of).last();
    last.is_some_and(|part| part.hash.is_some())
}

impl Session {
    /// Have the commands that came to be there since the last request, and have the prompt
    /// say so when it is written anew.
    pub(super) fn take_in_commands(&mut self) {
        // A copy asks with what the session it was cut from knows.
        if self.beside.is_some() {
            return;
        }
        let Some(dispatcher) = &self.settings.dispatcher else {
            return;
        };
        for (spec, is_there) in dispatcher.take_in() {
            if !spec.unlisted {
                let entry = IndexEntry::new(spec.name.clone(), spec.one_line_summary());
                self.standing.fresh.lists(&entry, is_there);
            }
        }
    }

    /// Have the model know what the prompt would say if it was written now. `steered`
    /// says that a turn is running.
    pub(super) fn settle_prompt(&mut self, steered: bool) {
        // A copy asks with what the session it was cut from knows.
        if self.beside.is_some() {
            return;
        }
        let same = self.prompt.text() == self.standing.fresh.text();
        if (same && self.standing.told.is_empty()) || self.standing.fresh.pieces().is_none() {
            return;
        }
        let edits = self.emitter.edits();
        let removed = removed_ids(&edits);
        if (self.standing.due || self.nothing_to_keep(&edits, &removed))
            && self.renew_prompt(same, &removed)
        {
            return;
        }
        let standing = &self.standing;
        let told = standing.told.iter();
        let told = told.filter(|(id, _)| !removed.contains(id));
        let known = standing
            .base
            .iter()
            .chain(told.flat_map(|(_, parts)| parts));
        let mut now = vec![Piece::folder(standing.fresh.cwd())];
        now.extend_from_slice(standing.fresh.pieces().unwrap_or_default());
        if let Some(difference) = difference(known, &now) {
            let parts = difference.parts.clone();
            let id = self.record_prompt_changes(difference.text, difference.parts, steered);
            self.standing.told.push((id, parts));
        }
    }

    /// Note that what the model is sent next has these edits.
    pub(super) fn prompt_sent(&mut self) {
        let edits = self.emitter.edit_count();
        self.standing.sent(edits);
    }

    /// Whether the conversation the provider has cached is gone from its first reply on,
    /// as a compaction leaves it.
    fn nothing_to_keep(&self, edits: &[ContextEdit], removed: &BTreeSet<MsgId>) -> bool {
        let Some(sent) = self.standing.sent_edits else {
            return true;
        };
        let before = removed_ids(&edits[..sent.min(edits.len())]);
        let first = self.transcript.entries().iter().find_map(|entry| {
            let reply = matches!(entry.message, Message::Assistant { .. });
            entry.id.as_ref().filter(|id| reply && !before.contains(id))
        });
        first.is_none_or(|first| removed.contains(first))
    }

    /// Write the prompt anew and take the messages out that said what had changed.
    /// Answers false, with nothing done, when the new one could not be stored.
    fn renew_prompt(&mut self, same: bool, removed: &BTreeSet<MsgId>) -> bool {
        let fresh = self.standing.fresh.clone();
        if !same {
            let Some(layout) = fresh.layout() else {
                return false;
            };
            if let Some(store) = &self.settings.blobs
                && store.write(fresh.text().as_bytes()).is_err()
            {
                return false;
            }
            let sha256 = sha256_hex(fresh.text().as_bytes());
            let renewed = CommittedPayload::PromptRenewed {
                system_prompt_blob: blob_ref(&sha256),
                system_prompt_sha256: sha256.clone(),
                system_prompt_layout: layout,
            };
            self.emitter.commit(renewed.clone());
            self.transcript.apply(&EventPayload::from(renewed));
            self.prompt = fresh.clone();
            self.prompt_sha256 = sha256;
        }
        let stale = self.standing.in_view(removed);
        if !stale.is_empty() {
            self.emitter.commit(CommittedPayload::ContextEdit {
                edit: ContextEdit::drop_messages(stale),
            });
        }
        let sent_edits = self.standing.sent_edits;
        self.standing = StandingPrompt {
            sent_edits,
            ..StandingPrompt::of(&fresh)
        };
        self.publish_aside();
        self.publish_prompt();
        true
    }
}

//! Where a fork is cut: the turn a person names, and every record of the source's
//! log the fork keeps.
//!
//! A fork is a copy of its source's log up to a finished turn, so the question
//! here is purely about the log: which records belong to "the session as it stood
//! after turn N". The store does the copying (`SessionStore::fork`).

use std::collections::BTreeSet;
use std::fmt;
use std::path::PathBuf;

use servo_agent_sdk::{BlobRef, CallId, ContentPart, Event, EventPayload, Sha256Hex, TurnReason};

/// Why a session cannot be forked where it was asked to be.
#[derive(Debug)]
pub enum ForkRefusal {
    /// The log has no turn that finished, so there is nothing to branch from.
    NoFinishedTurn,
    /// The turn asked for is not in the log.
    NoSuchTurn {
        /// The turn that was asked for, counted from 1.
        asked: u32,
        /// How many turns the log holds.
        turns: u32,
    },
    /// The turn is in the log but has no `turn.finished`: it is running, or the
    /// process that ran it died and no resume has repaired it yet.
    Unfinished {
        /// The turn, counted from 1.
        turn: u32,
    },
    /// The session was started by another session. A child runs with the
    /// commands its spawn granted, which a fork, being a session of its own,
    /// would not inherit.
    Child,
    /// A file a kept record cites is not in the source's directory, so the fork
    /// could not hold everything its log points at.
    Missing {
        /// The file that should be there.
        path: PathBuf,
    },
    /// A kept result tells the model where its saved output is by the whole path
    /// into the source's directory, as a log written before results named it
    /// through `$SESSION` does. The fork holds its own copy, but the model would
    /// still be sent to the source's, and the words cannot be changed without
    /// changing the request they were sent in, whose recorded hash covers them.
    AbsoluteSpill {
        /// The path the result names.
        path: PathBuf,
    },
}

impl fmt::Display for ForkRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoFinishedTurn => write!(f, "it has no finished turn to fork"),
            Self::NoSuchTurn { asked, turns } => {
                let plural = if *turns == 1 { "" } else { "s" };
                write!(
                    f,
                    "it has no turn {asked}: its log holds {turns} turn{plural}"
                )
            }
            Self::Unfinished { turn } => write!(f, "turn {turn} has not finished"),
            Self::Child => write!(
                f,
                "it was started by another session, and only a session a person started can be forked"
            ),
            Self::Missing { path } => write!(f, "{} is missing", path.display()),
            Self::AbsoluteSpill { path } => write!(
                f,
                "a result it kept names its saved output by the full path {}, which a fork would still read from this session",
                path.display()
            ),
        }
    }
}

/// The records a fork keeps, and the turn they end on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Cut {
    /// How many of the log's records the fork keeps, from the start.
    pub end: usize,
    /// The turn the fork ends on, counted from 1.
    pub turn: u32,
    /// How that turn finished.
    pub reason: TurnReason,
}

/// Where to cut `events` for a fork at `asked`, or at the latest finished turn.
///
/// Turns are counted by `turn.started`, from 1, because a turn id is minted from
/// the counter message and request ids share and so is not a turn number. The cut
/// keeps the turn's `turn.finished` and everything committed after it until the
/// next turn is asked for (a `user.message`, a `developer.message`, a
/// `turn.started`, or the record of a message that waited and was read later): a
/// `/model`, an
/// `/effort`, or a compaction between turns is part of how the session stood
/// before the next question, and it is the next question the fork replaces.
///
/// Any finished turn is a branch point, whatever its reason: a resume treats an
/// interrupted or failed turn as settled, so its transcript is as consistent as a
/// completed one's.
pub(crate) fn cut(events: &[Event], asked: Option<u32>) -> Result<Cut, ForkRefusal> {
    // Each turn in log order, with where and how it finished.
    let mut turns: Vec<(&str, Option<(usize, TurnReason)>)> = Vec::new();
    for (index, event) in events.iter().enumerate() {
        match &event.payload {
            EventPayload::TurnStarted { turn_id } => turns.push((turn_id.as_str(), None)),
            EventPayload::TurnFinished {
                turn_id, reason, ..
            } => {
                if let Some(turn) = turns
                    .iter_mut()
                    .rev()
                    .find(|(id, finished)| *id == turn_id.as_str() && finished.is_none())
                {
                    turn.1 = Some((index, *reason));
                }
            }
            _ => {}
        }
    }

    let count = u32::try_from(turns.len()).unwrap_or(u32::MAX);
    let number = match asked {
        Some(asked) if asked == 0 || asked > count => {
            if turns.is_empty() {
                return Err(ForkRefusal::NoFinishedTurn);
            }
            return Err(ForkRefusal::NoSuchTurn {
                asked,
                turns: count,
            });
        }
        Some(asked) => asked,
        None => turns
            .iter()
            .rposition(|(_, finished)| finished.is_some())
            .map(|index| u32::try_from(index + 1).unwrap_or(u32::MAX))
            .ok_or(ForkRefusal::NoFinishedTurn)?,
    };
    let (finished, reason) = turns[(number - 1) as usize]
        .1
        .ok_or(ForkRefusal::Unfinished { turn: number })?;
    let read: BTreeSet<_> = events[finished + 1..]
        .iter()
        .filter_map(|event| match &event.payload {
            EventPayload::UserMessage { queue_id, .. }
            | EventPayload::OutsideMessage { queue_id, .. } => queue_id.as_ref(),
            _ => None,
        })
        .collect();
    let end = events[finished + 1..]
        .iter()
        .position(|event| match &event.payload {
            EventPayload::UserMessage { .. }
            | EventPayload::OutsideMessage { .. }
            | EventPayload::DeveloperMessage { .. }
            | EventPayload::HookContext { .. }
            | EventPayload::TurnStarted { .. } => true,
            EventPayload::MessageQueued { queue_id, .. } => read.contains(queue_id),
            _ => false,
        })
        .map_or(events.len(), |offset| finished + 1 + offset);
    Ok(Cut {
        end,
        turn: number,
        reason,
    })
}

/// How many of `events` a copy of the session can be made from right now: the
/// longest prefix in which every call a reply announced has its result.
///
/// A transcript that ends in a reply whose calls have no results is not a valid
/// request on the wire, so a call still running takes the reply that announced it
/// out of the copy with it. A turn that has not finished does not matter: the copy
/// is a session of its own, and its resume closes the turn in memory. A result
/// answers one occurrence of its call id, because a provider may reuse an id from
/// one reply to the next.
pub(crate) fn settled(events: &[Event]) -> usize {
    let mut unanswered: Vec<&CallId> = Vec::new();
    let mut settled = 0;
    for (index, event) in events.iter().enumerate() {
        match &event.payload {
            EventPayload::ModelResponse { blocks, .. } => {
                unanswered.extend(blocks.iter().filter_map(|block| match block {
                    servo_agent_sdk::AssistantBlock::ToolCall(call) => Some(&call.call_id),
                    _ => None,
                }));
            }
            // A command a person ran is the model's to read once it has finished, so
            // one still running is a result the next request does not carry yet.
            EventPayload::ShellStarted { shell_id, .. } => unanswered.push(shell_id),
            EventPayload::ToolFinished { call_id, .. }
            | EventPayload::ToolVetoed { call_id, .. }
            | EventPayload::ShellFinished {
                shell_id: call_id, ..
            } => {
                if let Some(at) = unanswered.iter().position(|open| *open == call_id) {
                    unanswered.remove(at);
                }
            }
            _ => {}
        }
        if unanswered.is_empty() {
            settled = index + 1;
        }
    }
    settled
}

/// The system prompt a request was sent with, by the hash that names its blob.
///
/// A request does not cite it by [`BlobRef`], so [`cited_blobs`] does not find it;
/// a hook that replaces the prompt makes it a blob the session record does not
/// name.
pub(crate) fn cited_prompt(payload: &EventPayload) -> Option<&Sha256Hex> {
    match payload {
        EventPayload::ModelRequest {
            system_prompt_sha256,
            ..
        } => Some(system_prompt_sha256),
        _ => None,
    }
}

/// Every blob a record cites, so a fork can hold each one it keeps.
///
/// The match is exhaustive on purpose: a new event that cites a blob has to be
/// added here, or a fork would copy a record whose blob it does not hold.
pub(crate) fn cited_blobs(payload: &EventPayload) -> Vec<&BlobRef> {
    match payload {
        EventPayload::SessionCreated {
            system_prompt_blob, ..
        }
        | EventPayload::SessionResumed {
            system_prompt_blob, ..
        }
        | EventPayload::SessionReloaded {
            system_prompt_blob, ..
        }
        | EventPayload::PromptRenewed {
            system_prompt_blob, ..
        } => vec![system_prompt_blob],
        EventPayload::ModelRequest {
            messages_blob,
            tools_blob,
            ..
        } => messages_blob.iter().chain(tools_blob).collect(),
        EventPayload::ModelResponse { reply_blob, .. } => reply_blob.iter().collect(),
        // The files that came with a message or a command's result, which it cites and nothing else
        // holds. Only these: a file a hook adds to a request lives in that
        // request's `messages_blob`, which is copied but not opened.
        EventPayload::UserMessage { content, .. }
        | EventPayload::OutsideMessage { content, .. }
        | EventPayload::MessageQueued {
            attachments: content,
            ..
        }
        | EventPayload::ToolFinished { parts: content, .. } => content
            .iter()
            .filter_map(|part| match part {
                ContentPart::Image { blob, .. }
                | ContentPart::Document { blob, .. }
                | ContentPart::Audio { blob, .. } => Some(blob),
                _ => None,
            })
            .collect(),
        EventPayload::DeveloperMessage { .. }
        | EventPayload::AgentReport { .. }
        | EventPayload::HookContext { .. }
        | EventPayload::AgentDirected { .. }
        | EventPayload::AgentDirections { .. }
        | EventPayload::AgentQueued { .. }
        | EventPayload::AgentEnded { .. }
        | EventPayload::ModelChanged { .. }
        | EventPayload::ModelBackupSkipped { .. }
        | EventPayload::ReasoningChanged { .. }
        | EventPayload::SessionRenamed { .. }
        | EventPayload::ForkTaken { .. }
        | EventPayload::ForkUntaken { .. }
        | EventPayload::SessionReadOnly {}
        | EventPayload::SessionOnlyCommand { .. }
        | EventPayload::TurnStarted { .. }
        | EventPayload::ThinkingDropped { .. }
        | EventPayload::ModelRetry { .. }
        | EventPayload::ModelError { .. }
        | EventPayload::ModelSideRequest { .. }
        | EventPayload::ModelUnfinished { .. }
        | EventPayload::ToolStarted { .. }
        | EventPayload::ToolVetoed { .. }
        | EventPayload::ShellStarted { .. }
        | EventPayload::ShellFinished { .. }
        | EventPayload::PluginError { .. }
        | EventPayload::HookCompleted { .. }
        | EventPayload::SteerRefused { .. }
        | EventPayload::MessageWithdrawn { .. }
        | EventPayload::McpElicitationRequested { .. }
        | EventPayload::McpElicitationResolved { .. }
        | EventPayload::ChildSpawned { .. }
        | EventPayload::ContextEdit { .. }
        | EventPayload::TurnFinished { .. }
        | EventPayload::CommandReaped { .. }
        | EventPayload::CommandInvoked { .. }
        | EventPayload::CommandFinished { .. }
        | EventPayload::ApprovalRequested { .. }
        | EventPayload::ApprovalResolved { .. }
        | EventPayload::PermissionRequested { .. }
        | EventPayload::PermissionResolved { .. }
        | EventPayload::PermissionRemembered { .. }
        | EventPayload::PermissionForgotten { .. }
        | EventPayload::PermissionModeChanged { .. }
        | EventPayload::BudgetChanged { .. }
        | EventPayload::GrantRequested { .. }
        | EventPayload::GrantResolved { .. }
        | EventPayload::GrantForgotten { .. }
        | EventPayload::QuestionRequested { .. }
        | EventPayload::QuestionResolved { .. }
        | EventPayload::Warning { .. }
        | EventPayload::RunResult { .. }
        | EventPayload::RunStarted { .. }
        | EventPayload::RunEnded { .. }
        | EventPayload::PluginEvent { .. }
        | EventPayload::Unknown { .. } => Vec::new(),
        EventPayload::Transient(_) => Vec::new(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests;

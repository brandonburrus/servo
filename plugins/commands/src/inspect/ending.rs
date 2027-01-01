//! A turn that ended early, and why.

use servo_agent_plugin_sdk::{
    BrowserCell, EventPayload, InspectedStep, PagePart, Role, StepKind, TurnReason,
    protocol::{StopKind, StoppedBy},
};

use super::beside::is_handler;
use super::book::{Book, Log};
use super::figures::time;
use super::sheets::{cut_off, link, toned};
use super::words::{Outcome, failed};

/// How soon after the end of a turn a session is resumed when resuming it is what wrote that
/// end down, because the program was gone before it could.
const AT_ONCE_MS: u64 = 1_000;

/// Who or what ended a turn.
enum Why<'a> {
    /// The person interrupted it.
    Person,
    /// Whoever started the agent stopped it.
    Starter,
    /// The program ended while it went on.
    Closed,
    Stopped(&'a StoppedBy),
    /// A request that failed for good.
    Request,
    /// Something else, which the log does not name.
    Unsaid,
}

impl<'a> Why<'a> {
    fn of(log: &'a Log, at: usize) -> Self {
        let step = &log.steps[at];
        let has =
            |is: fn(&EventPayload) -> bool| step.events.iter().any(|event| is(&event.payload));
        let ended = step.events.iter().find_map(|event| match &event.payload {
            EventPayload::TurnFinished {
                reason, stopped_by, ..
            } => Some((*reason, stopped_by.as_ref())),
            _ => None,
        });
        match ended {
            Some((_, Some(by))) => Self::Stopped(by),
            Some((TurnReason::Interrupted, None)) if closed(log, at) => Self::Closed,
            Some((TurnReason::Interrupted, None)) if log.is_agent => Self::Starter,
            Some((TurnReason::Interrupted, None)) => Self::Person,
            _ if has(|payload| matches!(payload, EventPayload::ModelError { .. })) => Self::Request,
            _ => Self::Unsaid,
        }
    }

    /// What the list says, and how it is marked.
    fn said(&self) -> (String, BrowserCell) {
        let stopped = |tone| BrowserCell::new("■", tone);
        let failed = || BrowserCell::new("✗", Role::Alert);
        let (said, mark) = match self {
            Self::Person => ("You stopped it here", stopped(Role::Warn)),
            Self::Starter => ("It was stopped here", stopped(Role::Warn)),
            Self::Closed => ("Servo was closed here", stopped(Role::Warn)),
            Self::Stopped(by) => match by.kind.as_ref().map(StopKind::as_str) {
                Some(StopKind::LIMIT) => ("A limit stopped it here", stopped(Role::Alert)),
                Some(StopKind::HOOK_FAULT) => {
                    ("A hook that failed stopped it here", stopped(Role::Alert))
                }
                Some(StopKind::PERMISSION) => (
                    "It needed a permission and stopped here",
                    stopped(Role::Warn),
                ),
                _ if is_handler(&by.plugin) => ("A hook stopped it here", stopped(Role::Warn)),
                _ => {
                    let said = format!("Plugin {} stopped it here", by.plugin);
                    return (said, stopped(Role::Warn));
                }
            },
            Self::Request => ("A failed request ended it here", failed()),
            Self::Unsaid => ("An error ended it here", failed()),
        };
        (said.to_owned(), mark)
    }
}

/// Whether the end of the turn was only written down when the session was opened again.
fn closed(log: &Log, at: usize) -> bool {
    let mut after = log.steps[at + 1..].iter();
    let next = after.find(|step| !matches!(step.kind, StepKind::SystemPrompt | StepKind::Tools));
    let ended = log.steps[at].records.last().and_then(|end| end.at_ms);
    next.is_some_and(|next| {
        let resumed = next
            .events
            .iter()
            .any(|event| matches!(event.payload, EventPayload::SessionResumed { .. }));
        let gap = next.at_ms.zip(ended);
        resumed && gap.is_some_and(|(to, from)| to.saturating_sub(from) < AT_ONCE_MS)
    })
}

/// `Budget reached`, of a reason that a plugin gave.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().map(|first| first.to_uppercase().to_string());
    first.unwrap_or_default() + chars.as_str()
}

impl Book {
    /// What the list says of the end of a turn at `row`, and its mark.
    pub(super) fn ending(&self, row: usize) -> (String, BrowserCell) {
        let (log, at) = self.places[row];
        Why::of(&self.logs[log], at).said()
    }

    /// The way to how the turn of the message at `row` ended, when it ended early.
    pub(super) fn ended_early(&self, row: usize) -> Vec<PagePart> {
        let ends = self.turn(row).into_iter().filter(|row| {
            self.step(*row)
                .is_some_and(|(_, step)| step.kind == StepKind::End)
        });
        ends.flat_map(|end| {
            let (said, mark) = self.ending(end);
            [
                toned("Ended early", mark.tone),
                link(format!("{} {said}", mark.text), end),
            ]
        })
        .collect()
    }

    pub(super) fn ending_details(
        &self,
        row: usize,
        log: &Log,
        step: &InspectedStep,
    ) -> Vec<PagePart> {
        let at = row - log.from;
        let mut parts = Vec::new();
        let why = Why::of(log, at);
        match &why {
            Why::Person | Why::Starter | Why::Closed => {
                let began = step.under.and_then(|head| {
                    let head = &log.steps[head];
                    let pairs = head.events.iter().zip(&head.records);
                    pairs
                        .filter(|(event, _)| {
                            matches!(event.payload, EventPayload::TurnStarted { .. })
                        })
                        .find_map(|(_, record)| record.at_ms)
                });
                let took = step.at_ms.zip(began);
                let after = took.map(|(to, from)| time(to.saturating_sub(from)));
                parts.push(PagePart::text(match (&why, after) {
                    (Why::Closed, _) => {
                        "Servo ended while it was working, so nothing came after this.".to_owned()
                    }
                    (Why::Person, Some(after)) => format!("You interrupted it after {after}."),
                    (Why::Person, None) => "You interrupted it.".to_owned(),
                    (_, Some(after)) => format!("It was interrupted after {after}."),
                    (_, None) => "It was interrupted.".to_owned(),
                }));
            }
            Why::Stopped(by) => {
                parts.push(PagePart::text(sentence(&by.reason)));
                parts.extend(by.hint.as_deref().into_iter().flat_map(how));
                parts.push(PagePart::heading("What stopped it"));
                let name = match is_handler(&by.plugin) {
                    true => "Hook",
                    false => "Plugin",
                };
                parts.push(PagePart::field(name, by.plugin.as_str()));
            }
            Why::Request => failure(&mut parts, step),
            Why::Unsaid => {
                let known = parts.len();
                parts.extend(warned(step).map(|(message, _)| PagePart::text(sentence(message))));
                if parts.len() == known {
                    parts.push(PagePart::text("It ended with an error."));
                    parts.push(PagePart::note("The log does not say which"));
                }
                parts.extend(go_on(step));
            }
        }
        let cut = (0..at).rev().find(|other| {
            let other = &log.steps[*other];
            other.under == step.under
                && match other.kind {
                    StepKind::Command => matches!(Outcome::of(other), Outcome::Interrupted(_)),
                    StepKind::Reply | StepKind::Thinking => cut_off(other),
                    _ => false,
                }
        });
        if let Some(cut) = cut {
            let cut = log.from + cut;
            parts.push(PagePart::heading("What was cut off"));
            parts.push(link(format!("{} {}", self.mark(cut), self.label(cut)), cut));
        }
        parts
    }
}

/// What to do about a turn that ended early.
fn how(hint: &str) -> [PagePart; 2] {
    [
        PagePart::heading("How to go on"),
        PagePart::text(sentence(hint)),
    ]
}

/// What the host warned of when the turn failed.
fn warned(step: &InspectedStep) -> Option<(&str, Option<&str>)> {
    step.events.iter().find_map(|event| match &event.payload {
        EventPayload::Warning { message, hint, .. } => Some((message.as_str(), hint.as_deref())),
        _ => None,
    })
}

fn go_on(step: &InspectedStep) -> Vec<PagePart> {
    let hint = warned(step).and_then(|(_, hint)| hint);
    hint.into_iter().flat_map(how).collect()
}

/// What the provider said about the request that failed, and the tries at it.
fn failure(parts: &mut Vec<PagePart>, step: &InspectedStep) {
    let mut tries = Vec::new();
    for event in &step.events {
        match &event.payload {
            EventPayload::ModelRetry {
                attempt,
                error_kind,
                status,
                retry_in_ms,
                ..
            } => tries.push((
                *attempt,
                format!(
                    "{}, tried again after {}",
                    failed(error_kind.as_str(), *status),
                    time(*retry_in_ms)
                ),
            )),
            EventPayload::ModelError {
                error_kind,
                status,
                message,
                ..
            } => {
                parts.push(PagePart::text(sentence(message)));
                let last = tries.last().map_or(1, |(attempt, _)| attempt + 1);
                tries.push((
                    last,
                    format!("{}, and gave up", failed(error_kind.as_str(), *status)),
                ));
            }
            _ => {}
        }
    }
    parts.extend(go_on(step));
    parts.push(PagePart::heading("Tries"));
    for (attempt, came) in tries {
        parts.push(PagePart::field(format!("Try {attempt}"), came));
    }
}

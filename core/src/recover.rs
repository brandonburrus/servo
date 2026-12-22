//! Closing a turn the process died in the middle of.
//!
//! A session that was killed, or lost its terminal, leaves the log with an
//! unfinished turn: a model reply whose calls have no results, or a command
//! whose `tool.started` never got a `tool.finished`. Providers reject a
//! conversation like that, so before the next request the log is repaired with
//! the events the dead process would have written.
//!
//! The repair is a pure function of the log, which is what makes it testable and
//! what keeps it in agreement with [`crate::fold`]: the same events are appended
//! that a live interrupt would have committed. A plugin command the dead process
//! was hosting is closed the same way, before the call that hosted it.

use std::borrow::Cow;

use servo_agent_sdk::{
    ApprovalBy, ApprovalDecision, ApprovalId, CallId, Event, EventPayload, InvocationId, MsgId,
    QuestionId, QuestionOutcome, Reaped, SessionId, TurnId, TurnReason,
};

/// The log as a store found it on disk, which is what a resume is built from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StoredLog {
    pub events: Vec<Event>,
    /// Bytes dropped from a torn tail, so a reader can say a line was lost.
    pub dropped_bytes: u64,
}

impl StoredLog {
    #[must_use]
    pub fn new(events: Vec<Event>) -> Self {
        Self {
            events,
            dropped_bytes: 0,
        }
    }

    #[must_use]
    pub fn from_slice(events: &[Event]) -> Self {
        Self::new(events.to_vec())
    }
}

/// What opening the session found of the command the dead process was running.
///
/// This is the one thing about that turn the log cannot answer, and the one thing
/// a resumed model needs before it decides to run the command again: the result
/// it reads says only that the turn was interrupted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leftover {
    /// It was still running, and was stopped at the resume.
    Stopped,
    /// It could not be confirmed stopped, so it may still be running: the process
    /// table could not be read, the recorded leader was gone, or a signalled group
    /// did not visibly exit. A record read this way was not signalled, and is kept
    /// for the next resume.
    LeftAlone,
    /// Its group was already gone: it ended while nothing was watching.
    Ended,
}

impl Leftover {
    fn note(self) -> &'static str {
        match self {
            Self::Stopped => {
                "servo was killed while this command ran. It was still running at the \
                 resume and was stopped, so whatever it did up to that point happened."
            }
            Self::LeftAlone => {
                "servo was killed while this command ran. It could not be confirmed \
                 stopped at the resume and may still be running, so what it did is unknown."
            }
            Self::Ended => {
                "servo was killed while this command ran. Its process was gone at the \
                 resume, so it may have finished."
            }
        }
    }
}

/// What a resume found of one session below the one it resumes.
///
/// A servo killed inside a command that started a child leaves that child's own
/// commands running and its turn open, and the log of the session that resumes
/// says only that the command "may have finished". The resume stops what the
/// descendants left, and this is what it learned, so that the one call that could
/// have been waiting on them can say so.
///
/// Every field is about this session alone. What is below it is in `children`, and
/// a reader that wants the account of a subtree reads it through them: a
/// grandchild's outcome reaches the session that started it only that way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Descendant {
    /// The session.
    pub id: SessionId,
    /// Its last turn never finished: it was running when the servo died.
    pub interrupted: bool,
    /// What became of the process groups this session itself left running.
    pub reaped: Vec<Reaped>,
    /// This session could not be settled, so work it left running may still be: a
    /// record in its `run/` could not be settled, another process holds it or it
    /// could not be opened, its log could not be read, or the sessions it started
    /// could not be listed.
    pub unsettled: bool,
    /// The sessions it started, each with the same account.
    pub children: Vec<Descendant>,
}

/// Whether the log's last turn was started and never finished.
///
/// That is the turn the process died in, which a resume closes. A log with no turn
/// at all, or whose last turn finished, was not interrupted.
#[must_use]
pub fn turn_left_open(events: &[Event]) -> bool {
    last_turn(events).is_some_and(|(turn_id, at)| !finished_in(&events[at..], &turn_id))
}

/// How little a session below the resumed one promises about its own work, weakest
/// first so that the weakest of several is their minimum.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Outcome {
    /// What it was doing could not be confirmed stopped, or the session could not
    /// be reached: it may still be running.
    Unknown,
    /// A command it left running was found and stopped.
    Stopped,
    /// Nothing of it was running; only its turn was open, and was closed.
    Closed,
}

impl Descendant {
    /// What the resume has to say about this session and everything below it, or
    /// nothing when it left nothing worth saying.
    fn outcome(&self) -> Option<Outcome> {
        let own = if self.unsettled
            || self
                .reaped
                .iter()
                .any(|reaped| matches!(reaped, Reaped::Unverified { .. }))
        {
            Some(Outcome::Unknown)
        } else if self
            .reaped
            .iter()
            .any(|reaped| matches!(reaped, Reaped::Stopped { .. }))
        {
            Some(Outcome::Stopped)
        } else {
            self.interrupted.then_some(Outcome::Closed)
        };
        own.into_iter()
            .chain(self.children.iter().filter_map(Self::outcome))
            .min()
    }
}

/// What a call reads when servo ended while asking whether to rerun it.
const UNANSWERED_APPROVAL_NOTE: &str = "The sandbox refused part of this command. servo ended \
    before the request to rerun it was answered, so it was not rerun. What it did \
    before the refusal happened.";

/// What a call reads when servo ended while its question was still pending.
const UNANSWERED_QUESTION_NOTE: &str = "servo ended before the question was answered, so no \
    answer was given. What it did before asking happened.";

/// The note for a command the log says started, when opening the session found no
/// verdict about it at all: no record survived, or the record could not be
/// reconciled. Silence would read as "nothing happened" and invite a second run.
const NO_VERDICT_NOTE: &str = "servo was killed while this command ran. Its outcome is \
     unknown: it may have finished and it may still be running, so check before running \
     it again.";

/// What the log needs appended to be resumable.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recovery {
    /// The turn that never finished, if there was one.
    pub turn_id: Option<TurnId>,
    /// Payloads to commit, in order, to close it.
    pub repair: Vec<EventPayload>,
    /// The highest `seq` the log already used.
    pub last_seq: u64,
    /// The number the next minted id must be above.
    pub last_counter: u64,
}

impl Recovery {
    /// Whether the log needed anything appended.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.repair.is_empty()
    }
}

/// Read the events and say what closes the last turn.
///
/// Only the last turn is considered. An earlier turn without a `turn.finished`
/// is not recoverable — its calls ran or did not, and nothing in the log can say
/// which — but it also cannot be repaired by inventing results now, because the
/// conversation has moved past it.
#[must_use]
pub fn recovery(events: &[Event]) -> Recovery {
    recovery_with(events, None, &[])
}

/// The same repair, with what opening the session found of the command the dead
/// process was running. The log alone cannot say, so a caller that has asked the
/// executor passes the answer in, and the one call it can belong to says so.
///
/// `descendants` is what the resume found below this session. They are blamed on
/// the running call only when that call was hosting a command: nothing else can
/// wait on a child.
///
/// A command a person ran is outside every turn, so it is closed whatever state
/// the last turn was in, after the turn's own repair.
#[must_use]
pub fn recovery_with(
    events: &[Event],
    leftover: Option<Leftover>,
    descendants: &[Descendant],
) -> Recovery {
    let mut recovery = turn_recovery(events, leftover, descendants);
    close_shells(events, leftover, descendants, &mut recovery);
    close_unanswered_questions(events, &mut recovery);
    close_unanswered_elicitations(events, &mut recovery);
    recovery
}

/// Resolve every question the log leaves open as cancelled.
///
/// The last turn's own questions are closed by [`turn_recovery`], and a person's
/// command's by [`close_shells`]; this catches any request an earlier turn left
/// behind, or a log with no turn at all, so a resumed session never resurrects a
/// question nobody can answer.
fn close_unanswered_questions(events: &[Event], recovery: &mut Recovery) {
    let mut pending: Vec<&QuestionId> = Vec::new();
    for event in events {
        match &event.payload {
            EventPayload::QuestionRequested { question_id, .. } => {
                pending.push(question_id);
            }
            EventPayload::QuestionResolved { question_id, .. } => {
                pending.retain(|id| *id != question_id);
            }
            _ => {}
        }
    }
    for question_id in pending {
        let settled = recovery.repair.iter().any(|payload| {
            matches!(
                payload,
                EventPayload::QuestionResolved { question_id: done, .. } if done == question_id
            )
        });
        if !settled {
            recovery.repair.push(EventPayload::QuestionResolved {
                question_id: question_id.clone(),
                outcome: QuestionOutcome::Cancelled,
            });
        }
    }
}

/// Resolve every MCP elicitation the log leaves open as cancelled.
///
/// A request the client never answered, because the process died while the owner
/// was reading the form or a hook was running, has no owner to wake when the
/// session resumes. It closes as cancelled without replaying the hook or asking
/// again.
fn close_unanswered_elicitations(events: &[Event], recovery: &mut Recovery) {
    let mut pending: Vec<(String, String, String)> = Vec::new();
    for event in events {
        match &event.payload {
            EventPayload::McpElicitationRequested {
                server,
                request_id,
                mode,
                ..
            } => pending.push((server.clone(), request_id.clone(), mode.clone())),
            EventPayload::McpElicitationResolved {
                server, request_id, ..
            } => {
                pending.retain(|(open_server, open_id, _)| {
                    open_server != server || open_id != request_id
                });
            }
            _ => {}
        }
    }
    for (server, request_id, mode) in pending {
        let settled = recovery.repair.iter().any(|payload| {
            matches!(
                payload,
                EventPayload::McpElicitationResolved { server: done_server, request_id: done_id, .. }
                if done_server == &server && done_id == &request_id
            )
        });
        if !settled {
            recovery.repair.push(EventPayload::McpElicitationResolved {
                server,
                request_id,
                mode,
                action: "cancel".to_owned(),
                source: "cancel".to_owned(),
                reason: Some("cancelled".to_owned()),
            });
        }
    }
}

fn turn_recovery(
    events: &[Event],
    leftover: Option<Leftover>,
    descendants: &[Descendant],
) -> Recovery {
    let last_seq = events
        .iter()
        .filter_map(|event| event.seq)
        .max()
        .unwrap_or(0);
    let last_counter = events.iter().map(counter_of).max().unwrap_or(0);

    // The turn in flight is the last `turn.started`; if it was finished, there is
    // nothing to repair and the next turn is the whole story.
    let Some((turn_id, at)) = last_turn(events) else {
        return Recovery {
            turn_id: None,
            repair: Vec::new(),
            last_seq,
            last_counter,
        };
    };

    let in_flight: Vec<&Event> = events[at..].iter().collect();
    let finished = finished_in(&events[at..], &turn_id);

    let mut recovery = Recovery {
        turn_id: Some(turn_id.clone()),
        repair: Vec::new(),
        last_seq,
        last_counter,
    };
    // A command the dead process was hosting was written down with no account of
    // how it ended. Those close first: the call that hosted one gets its own
    // result below, and a result must not sit above the command it is about.
    //
    // This runs whether or not the turn was finished. A command the session ran
    // in the background outlives the call that started it, so a turn can be over
    // while the command is not, and a resume has to close it either way.
    let mut open: Vec<(InvocationId, Option<CallId>)> = Vec::new();
    for event in &in_flight {
        match &event.payload {
            EventPayload::CommandInvoked {
                invocation_id,
                call_id,
                ..
            } => open.push((invocation_id.clone(), call_id.clone())),
            EventPayload::CommandFinished { invocation_id, .. } => {
                if let Some(index) = open.iter().position(|(id, _)| id == invocation_id) {
                    open.remove(index);
                }
            }
            _ => {}
        }
    }
    // The calls that were hosting a command when the process died: the only ones
    // that can have been waiting on a session below this one.
    let hosting: Vec<CallId> = open.iter().filter_map(|(_, call)| call.clone()).collect();
    for (invocation_id, _) in open {
        // The same exit code a live stop earns: it did not finish on its own.
        recovery.repair.push(EventPayload::CommandFinished {
            invocation_id,
            exit_code: 1,
            duration_ms: 0,
        });
    }

    // A question the model asked and nobody answered closed as cancelled, never
    // as an answer, before the call it was about is closed. This runs even when
    // the turn finished: a dangling request is never actionable on resume.
    let mut pending_questions: Vec<(&QuestionId, &CallId)> = Vec::new();
    for event in &in_flight {
        match &event.payload {
            EventPayload::QuestionRequested {
                question_id,
                call_id,
                ..
            } => {
                pending_questions.push((question_id, call_id));
            }
            EventPayload::QuestionResolved { question_id, .. } => {
                pending_questions.retain(|(id, _)| *id != question_id);
            }
            _ => {}
        }
    }
    for (question_id, _) in &pending_questions {
        recovery.repair.push(EventPayload::QuestionResolved {
            question_id: (*question_id).clone(),
            outcome: QuestionOutcome::Cancelled,
        });
    }

    if finished {
        return recovery;
    }

    // An approval nobody answered granted nothing, and the log says so before
    // the call it was about is closed.
    let mut pending: Vec<(&ApprovalId, &CallId)> = Vec::new();
    for event in &in_flight {
        match &event.payload {
            EventPayload::ApprovalRequested {
                approval_id,
                call_id,
                ..
            } => pending.push((approval_id, call_id)),
            EventPayload::ApprovalResolved { approval_id, .. } => {
                pending.retain(|(id, _)| *id != approval_id);
            }
            _ => {}
        }
    }
    for (approval_id, _) in &pending {
        recovery.repair.push(EventPayload::ApprovalResolved {
            approval_id: (*approval_id).clone(),
            decision: ApprovalDecision::Deny,
            by: ApprovalBy::Policy,
        });
    }

    // The results the turn already has, in the order they were written. A
    // provider may reuse a call id within one turn, so a result answers one
    // occurrence of that id, not every occurrence: matching it against the
    // whole turn would close the turn with an unmatched call.
    // A refused call counts: a `tool.vetoed` is the answer it got, and the
    // resumed turn must not answer it a second time.
    let mut answered: Vec<&CallId> = in_flight
        .iter()
        .filter_map(|event| match &event.payload {
            EventPayload::ToolFinished { call_id, .. }
            | EventPayload::ToolVetoed { call_id, .. } => Some(call_id),
            _ => None,
        })
        .collect();

    // In the order the model asked for them, which is the order the live loop
    // would have answered them in.
    let mut unanswered: Vec<CallId> = Vec::new();
    for call in calls(&in_flight) {
        if let Some(index) = answered.iter().position(|answered| **answered == call) {
            answered.remove(index);
            continue;
        }
        unanswered.push(call);
    }

    // The call the dead process was running, if it was running one: the last
    // thing the log says about the shell. Only that call can a record belong to,
    // because the loop starts one command at a time.
    let running = in_flight
        .iter()
        .rev()
        .find_map(|event| match &event.payload {
            EventPayload::ToolStarted { call_id, .. } => Some(Some(call_id.clone())),
            // A refused call never started, and a finished one is over: either way
            // the shell is not running anything.
            EventPayload::ToolFinished { .. } | EventPayload::ToolVetoed { .. } => Some(None),
            _ => None,
        })
        .flatten();
    // What became of it. A leftover is a verdict about the group; when there is
    // none, the log still says the command started, and that alone is worth
    // saying: it may have finished, and the resumed model must not assume it did
    // not.
    let note = running.as_ref().map(|running| {
        // Waiting on an answer, the command had already exited.
        if pending.iter().any(|(_, call)| *call == running) {
            Cow::Borrowed(UNANSWERED_APPROVAL_NOTE)
        } else if pending_questions.iter().any(|(_, call)| *call == running) {
            Cow::Borrowed(UNANSWERED_QUESTION_NOTE)
        } else if hosting.contains(running) {
            running_note(leftover, descendants)
        } else {
            Cow::Borrowed(leftover.map_or(NO_VERDICT_NOTE, Leftover::note))
        }
    });
    // The first unanswered occurrence of that id, not the last: the loop starts
    // one command at a time in the order the reply listed them, so a reply that
    // announced the same id twice ran the earlier occurrence first, and a crash
    // during it leaves both unanswered.
    let noted = note
        .as_ref()
        .and(running.as_ref())
        .and_then(|running| unanswered.iter().position(|call| call == running));

    for (index, call) in unanswered.into_iter().enumerate() {
        // A call that never started produced nothing, and a call the log says
        // started but nobody can settle gets the note above instead of an empty
        // result. Everything else is the same synthesized interrupt the live path
        // writes: it may have produced output the dead process was holding.
        let note = if Some(index) == noted {
            note.as_deref()
        } else {
            None
        };
        recovery.repair.push(EventPayload::ToolFinished {
            call_id: call.clone(),
            exit_code: None,
            signal: None,
            timed_out: false,
            interrupted: true,
            shell_reset: false,
            cwd: None,
            duration_ms: 0,
            output_bytes: note.map_or(0, |note| note.len() as u64),
            output_lines: u64::from(note.is_some()),
            output_inline: note.unwrap_or_default().to_owned(),
            output_path: None,
            binary: false,
        });
    }

    recovery.repair.push(EventPayload::TurnFinished {
        turn_id,
        reason: TurnReason::Interrupted,
        stopped_by: None,
    });
    recovery
}

fn payloads(events: &[Event]) -> impl Iterator<Item = &EventPayload> {
    events.iter().map(|event| &event.payload)
}

/// What the log, or the repair so far, already says ended.
struct Settled<'a> {
    payloads: Vec<&'a EventPayload>,
}

impl Settled<'_> {
    fn invocation(&self, id: &InvocationId) -> bool {
        self.payloads.iter().any(|payload| {
            matches!(payload, EventPayload::CommandFinished { invocation_id, .. } if invocation_id == id)
        })
    }

    fn approval(&self, id: &ApprovalId) -> bool {
        self.payloads.iter().any(|payload| {
            matches!(payload, EventPayload::ApprovalResolved { approval_id, .. } if approval_id == id)
        })
    }

    fn question(&self, id: &QuestionId) -> bool {
        self.payloads.iter().any(|payload| {
            matches!(payload, EventPayload::QuestionResolved { question_id, .. } if question_id == id)
        })
    }
}

/// Close every command a person ran that the log started and never finished.
///
/// The result is the one a live interrupt writes, with the note a model's command
/// would get: the executor's verdict on the process group when there is one, which
/// can only belong to the last command the log started. Anything the command had
/// open is closed ahead of it: the plugin commands it was hosting, unless the
/// turn's repair already closed them, and a request to rerun it, which granted
/// nothing. The message a result becomes gets an id above everything the log used.
fn close_shells(
    events: &[Event],
    leftover: Option<Leftover>,
    descendants: &[Descendant],
    recovery: &mut Recovery,
) {
    let open: Vec<(&CallId, &str)> = payloads(events)
        .filter_map(|payload| match payload {
            EventPayload::ShellStarted {
                shell_id, command, ..
            } if !payloads(events).any(|later| {
                matches!(later, EventPayload::ShellFinished { shell_id: done, .. } if done == shell_id)
            }) =>
            {
                Some((shell_id, command.as_str()))
            }
            _ => None,
        })
        .collect();

    for (index, (shell_id, command)) in open.iter().enumerate() {
        let (closing, waiting, asking, hosting) = {
            // What the log itself says is open names who was hosting, and what the
            // turn's repair has closed since only says what is left to close: a
            // command the turn's repair settled was still hosting when the process
            // died, and the sessions below it were still running.
            let logged = Settled {
                payloads: payloads(events).collect(),
            };
            let settled = Settled {
                payloads: payloads(events).chain(&recovery.repair).collect(),
            };
            let mut closing = Vec::new();
            let mut waiting = false;
            let mut asking = false;
            let mut hosting = false;
            for payload in payloads(events) {
                match payload {
                    EventPayload::CommandInvoked {
                        call_id: Some(call_id),
                        invocation_id,
                        ..
                    } if call_id == *shell_id && !logged.invocation(invocation_id) => {
                        hosting = true;
                        if !settled.invocation(invocation_id) {
                            closing.push(EventPayload::CommandFinished {
                                invocation_id: invocation_id.clone(),
                                exit_code: 1,
                                duration_ms: 0,
                            });
                        }
                    }
                    EventPayload::ApprovalRequested {
                        approval_id,
                        call_id,
                        ..
                    } if call_id == *shell_id && !settled.approval(approval_id) => {
                        waiting = true;
                        closing.push(EventPayload::ApprovalResolved {
                            approval_id: approval_id.clone(),
                            decision: ApprovalDecision::Deny,
                            by: ApprovalBy::Policy,
                        });
                    }
                    EventPayload::QuestionRequested {
                        question_id,
                        call_id,
                        ..
                    } if call_id == *shell_id && !settled.question(question_id) => {
                        asking = true;
                        closing.push(EventPayload::QuestionResolved {
                            question_id: question_id.clone(),
                            outcome: QuestionOutcome::Cancelled,
                        });
                    }
                    _ => {}
                }
            }
            (closing, waiting, asking, hosting)
        };
        recovery.repair.extend(closing);

        // A verdict is about one group, and the record it came from names no
        // command: it is the newest command's, since each one is closed or
        // reconciled before the next begins.
        // Sessions below this one can only have been waited on by a command that
        // was hosting a plugin command, the same rule a model's call follows.
        let note: Cow<'static, str> = if waiting {
            Cow::Borrowed(UNANSWERED_APPROVAL_NOTE)
        } else if asking {
            Cow::Borrowed(UNANSWERED_QUESTION_NOTE)
        } else if index + 1 == open.len() && hosting {
            running_note(leftover, descendants)
        } else if index + 1 == open.len() {
            Cow::Borrowed(leftover.map_or(NO_VERDICT_NOTE, Leftover::note))
        } else {
            Cow::Borrowed(NO_VERDICT_NOTE)
        };
        recovery.last_counter += 1;
        recovery.repair.push(EventPayload::ShellFinished {
            shell_id: (*shell_id).clone(),
            msg_id: MsgId::from(format!("msg_{}", recovery.last_counter)),
            command: (*command).to_owned(),
            exit_code: None,
            signal: None,
            timed_out: false,
            interrupted: true,
            duration_ms: 0,
            output_inline: note.to_string(),
            output_path: None,
            output_bytes: note.len() as u64,
            output_lines: 1,
            binary: false,
        });
    }
}

/// The last turn the log started, and where its `turn.started` sits.
fn last_turn(events: &[Event]) -> Option<(TurnId, usize)> {
    events
        .iter()
        .enumerate()
        .rev()
        .find_map(|(index, event)| match &event.payload {
            EventPayload::TurnStarted { turn_id } => Some((turn_id.clone(), index)),
            _ => None,
        })
}

/// Whether the turn that began the events has a `turn.finished` among them.
fn finished_in(events: &[Event], turn_id: &TurnId) -> bool {
    events.iter().any(|event| {
        matches!(
            &event.payload,
            EventPayload::TurnFinished { turn_id: id, .. } if id == turn_id
        )
    })
}

/// What the call the dead process was running says, when it was hosting a command
/// and something was found below it.
///
/// A hosted command is the only thing that can wait on a child, so the call's own
/// verdict is about its shim, and a shim that was gone, or about which nothing was
/// found, says nothing of the work below it: both are set aside once a session
/// below has something to report. What is left is the weakest of what the call's
/// own group and each session below it promise, because a stopped group is not
/// claimed beside one that could not be confirmed.
fn running_note(leftover: Option<Leftover>, descendants: &[Descendant]) -> Cow<'static, str> {
    let named: Vec<(&SessionId, Outcome)> = descendants
        .iter()
        .filter_map(|descendant| Some((&descendant.id, descendant.outcome()?)))
        .collect();
    if named.is_empty() {
        return Cow::Borrowed(leftover.map_or(NO_VERDICT_NOTE, Leftover::note));
    }
    let own = match leftover {
        Some(Leftover::LeftAlone) => Some(Outcome::Unknown),
        Some(Leftover::Stopped) => Some(Outcome::Stopped),
        Some(Leftover::Ended) | None => None,
    };
    let outcome = own
        .into_iter()
        .chain(named.iter().map(|(_, outcome)| *outcome))
        .min()
        .unwrap_or(Outcome::Closed);
    let ids: Vec<&str> = named.iter().map(|(id, _)| id.as_str()).collect();
    Cow::Owned(waiting_on(&ids, outcome))
}

/// The note for a call that was waiting on `ids`, whose outcome was `outcome`.
fn waiting_on(ids: &[&str], outcome: Outcome) -> String {
    let (noun, its, they, turns) = if ids.len() == 1 {
        ("session", "Its", "it", "Its turn was")
    } else {
        ("sessions", "Their", "they", "Their turns were")
    };
    let head = format!(
        "servo was killed while this command ran, which was waiting on {noun} {}",
        ids.join(", ")
    );
    match outcome {
        Outcome::Unknown => format!(
            "{head}. {its} work could not be confirmed stopped at the resume and may still \
             be running, so what {they} did is unknown."
        ),
        Outcome::Stopped => format!(
            "{head}. {its} work was still running at the resume and was stopped, so whatever \
             {they} did up to that point happened."
        ),
        Outcome::Closed => format!(
            "{head} to answer. {turns} closed at the resume, so whatever {they} did up to that \
             point happened."
        ),
    }
}

/// The tool calls the turn's replies announced, in order, with every repeat kept
/// so each occurrence is paired with its own result.
fn calls(events: &[&Event]) -> Vec<CallId> {
    let mut calls = Vec::new();
    for event in events {
        if let EventPayload::ModelResponse { tool_calls, .. } = &event.payload {
            calls.extend(tool_calls.iter().map(|call| call.call_id.clone()));
        }
    }
    calls
}

/// The number in `msg_7`/`req_7`/`turn_7`/`shell_7`, so a resumed session does not reissue
/// an id it already used.
fn counter_of(event: &Event) -> u64 {
    // The one event that carries two ids: the command's own and the message it
    // became.
    if let EventPayload::ShellFinished {
        shell_id, msg_id, ..
    } = &event.payload
    {
        return number_in(shell_id.as_str()).max(number_in(msg_id.as_str()));
    }
    let id = match &event.payload {
        EventPayload::UserMessage { msg_id, .. }
        | EventPayload::DeveloperMessage { msg_id, .. }
        | EventPayload::ModelResponse { msg_id, .. } => msg_id.as_str(),
        EventPayload::TurnStarted { turn_id } | EventPayload::TurnFinished { turn_id, .. } => {
            turn_id.as_str()
        }
        EventPayload::ModelRequest { req_id, .. } => req_id.as_str(),
        EventPayload::ModelError { req_id, .. }
        | EventPayload::ModelRetry { req_id, .. }
        | EventPayload::ModelDelta { req_id, .. } => req_id.as_str(),
        EventPayload::ApprovalRequested { approval_id, .. } => approval_id.as_str(),
        EventPayload::QuestionRequested { question_id, .. } => question_id.as_str(),
        EventPayload::ShellStarted { shell_id, .. } => shell_id.as_str(),
        _ => return 0,
    };
    number_in(id)
}

fn number_in(id: &str) -> u64 {
    id.rsplit('_')
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use servo_agent_sdk::{
        BlobRef, ContentPart, FinishReason, Message, MsgId, ReqId, SessionId, Sha256Hex, ToolCall,
        Usage,
    };

    use super::*;

    fn committed(seq: u64, payload: EventPayload) -> Event {
        Event::committed(seq, "2026-12-09T10:00:00.000Z", payload)
    }

    fn started(turn: &str) -> EventPayload {
        EventPayload::TurnStarted {
            turn_id: TurnId::from(turn),
        }
    }

    fn finished(turn: &str, reason: TurnReason) -> EventPayload {
        EventPayload::TurnFinished {
            turn_id: TurnId::from(turn),
            reason,
            stopped_by: None,
        }
    }

    fn user(msg_id: &str) -> EventPayload {
        EventPayload::UserMessage {
            msg_id: MsgId::from(msg_id),
            content: vec![ContentPart::Text {
                text: "run it".to_owned(),
            }],
            steered: false,
        }
    }

    fn reply(req_id: &str, msg_id: &str, calls: &[&str]) -> EventPayload {
        EventPayload::ModelResponse {
            req_id: ReqId::from(req_id),
            msg_id: MsgId::from(msg_id),
            reasoning: None,
            text: String::new(),
            tool_calls: calls
                .iter()
                .map(|call_id| ToolCall {
                    call_id: CallId::from(*call_id),
                    name: "bash".to_owned(),
                    arguments_raw: r#"{"command":"ls","description":"list"}"#.to_owned(),
                })
                .collect(),
            finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
            usage: Usage::default(),
            latency_ms: 5,
            thought_ms: None,
            raw_blob: BlobRef::new("sha256:raw"),
            interrupted: false,
            reasoning_details: None,
            served: None,
            reasoning_field: None,
        }
    }

    fn tool_started(call_id: &str) -> EventPayload {
        EventPayload::ToolStarted {
            call_id: CallId::from(call_id),
            description: "list".to_owned(),
            command: "ls".to_owned(),
            timeout_s: 30,
            shell: None,
        }
    }

    fn tool_finished(call_id: &str) -> EventPayload {
        EventPayload::ToolFinished {
            call_id: CallId::from(call_id),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            shell_reset: false,
            cwd: None,
            duration_ms: 3,
            output_inline: "a".to_owned(),
            output_path: None,
            output_bytes: 1,
            output_lines: 1,
            binary: false,
        }
    }

    fn created() -> EventPayload {
        EventPayload::SessionCreated {
            schema_version: 1,
            session_id: SessionId::from("sess_1"),
            parent_id: None,
            depth: 0,
            cwd: "/work".to_owned(),
            model: "m".to_owned(),
            provider: "p".to_owned(),
            api: "chat_completions".to_owned(),
            executor: "none".to_owned(),
            servo_version: "0.0.0".to_owned(),
            plugins: Vec::new(),
            system_prompt_sha256: Sha256Hex::new("abc"),
            system_prompt_blob: BlobRef::new("sha256:abc"),
            reasoning_effort: None,
            forked_from: None,
        }
    }

    fn question_requested(question_id: &str, call_id: &str) -> EventPayload {
        EventPayload::QuestionRequested {
            question_id: QuestionId::from(question_id),
            call_id: CallId::from(call_id),
            question: "which environment?".to_owned(),
            title: None,
            choices: Vec::new(),
            multiple: false,
            allow_blank: false,
        }
    }

    #[test]
    fn a_question_left_open_in_a_finished_turn_is_closed_as_cancelled() {
        let events: Vec<Event> = [
            created(),
            started("turn_1"),
            user("msg_2"),
            reply("req_3", "msg_4", &["call_1"]),
            question_requested("q_5", "call_1"),
            finished("turn_1", TurnReason::Completed),
        ]
        .into_iter()
        .enumerate()
        .map(|(seq, payload)| committed(seq as u64 + 1, payload))
        .collect();

        let repair = recovery(&events).repair;

        assert_eq!(
            repair,
            [EventPayload::QuestionResolved {
                question_id: QuestionId::from("q_5"),
                outcome: QuestionOutcome::Cancelled,
            }]
        );
    }

    #[test]
    fn a_pending_question_closes_its_call_with_the_unanswered_note() {
        let events: Vec<Event> = [
            created(),
            started("turn_1"),
            user("msg_2"),
            reply("req_3", "msg_4", &["call_1"]),
            tool_started("call_1"),
            question_requested("q_5", "call_1"),
        ]
        .into_iter()
        .enumerate()
        .map(|(seq, payload)| committed(seq as u64 + 1, payload))
        .collect();

        let repair = recovery(&events).repair;

        assert_eq!(
            repair[0],
            EventPayload::QuestionResolved {
                question_id: QuestionId::from("q_5"),
                outcome: QuestionOutcome::Cancelled,
            }
        );
        let EventPayload::ToolFinished {
            output_inline,
            interrupted,
            ..
        } = &repair[1]
        else {
            panic!("the call is closed after its question: {repair:?}");
        };
        assert_eq!(output_inline, UNANSWERED_QUESTION_NOTE);
        assert!(*interrupted);
    }

    #[test]
    fn an_answered_question_is_not_closed_again_on_recovery() {
        let events: Vec<Event> = [
            created(),
            started("turn_1"),
            user("msg_2"),
            reply("req_3", "msg_4", &["call_1"]),
            tool_started("call_1"),
            question_requested("q_5", "call_1"),
            EventPayload::QuestionResolved {
                question_id: QuestionId::from("q_5"),
                outcome: QuestionOutcome::Answered,
            },
            finished("turn_1", TurnReason::Completed),
        ]
        .into_iter()
        .enumerate()
        .map(|(seq, payload)| committed(seq as u64 + 1, payload))
        .collect();

        let repair = recovery(&events).repair;

        assert!(
            !repair
                .iter()
                .any(|payload| matches!(payload, EventPayload::QuestionResolved { .. })),
            "{repair:?}"
        );
    }

    fn elicitation_requested(server: &str, request_id: &str, mode: &str) -> EventPayload {
        EventPayload::McpElicitationRequested {
            server: server.to_owned(),
            request_id: request_id.to_owned(),
            mode: mode.to_owned(),
            message: "Please answer".to_owned(),
        }
    }

    fn elicitation_resolved(server: &str, request_id: &str, mode: &str) -> EventPayload {
        EventPayload::McpElicitationResolved {
            server: server.to_owned(),
            request_id: request_id.to_owned(),
            mode: mode.to_owned(),
            action: "accept".to_owned(),
            source: "user".to_owned(),
            reason: None,
        }
    }

    #[test]
    fn an_elicitation_left_open_is_closed_as_cancelled() {
        let events = vec![
            committed(1, created()),
            committed(2, elicitation_requested("fixture", "7", "form")),
        ];

        let repair = recovery(&events).repair;

        assert_eq!(
            repair,
            [EventPayload::McpElicitationResolved {
                server: "fixture".to_owned(),
                request_id: "7".to_owned(),
                mode: "form".to_owned(),
                action: "cancel".to_owned(),
                source: "cancel".to_owned(),
                reason: Some("cancelled".to_owned()),
            }]
        );
    }

    #[test]
    fn an_answered_elicitation_is_not_closed_again_on_recovery() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, elicitation_requested("fixture", "7", "form")),
            committed(3, elicitation_resolved("fixture", "7", "form")),
            committed(4, finished("turn_1", TurnReason::Completed)),
        ];

        let repair = recovery(&events).repair;

        assert!(
            !repair
                .iter()
                .any(|payload| matches!(payload, EventPayload::McpElicitationResolved { .. })),
            "{repair:?}"
        );
    }

    #[test]
    fn the_same_request_id_from_another_server_stays_open() {
        let events = vec![
            committed(1, elicitation_requested("alpha", "7", "form")),
            committed(2, elicitation_requested("beta", "7", "url")),
            committed(3, elicitation_resolved("alpha", "7", "form")),
        ];

        let repair = recovery(&events).repair;

        assert_eq!(
            repair,
            [EventPayload::McpElicitationResolved {
                server: "beta".to_owned(),
                request_id: "7".to_owned(),
                mode: "url".to_owned(),
                action: "cancel".to_owned(),
                source: "cancel".to_owned(),
                reason: Some("cancelled".to_owned()),
            }]
        );
    }

    #[test]
    fn a_pending_approval_is_denied_and_its_call_says_what_happened() {
        let requested = EventPayload::ApprovalRequested {
            approval_id: ApprovalId::from("apr_7"),
            call_id: CallId::from("call_1"),
            kind: servo_agent_sdk::ESCALATION_KIND.to_owned(),
            detail: servo_agent_sdk::Escalation {
                exit_code: Some(1),
                denials: Vec::new(),
                grant: None,
            },
        };
        let events: Vec<Event> = [
            created(),
            started("turn_1"),
            user("msg_2"),
            reply("req_3", "msg_4", &["call_1"]),
            tool_started("call_1"),
            requested,
        ]
        .into_iter()
        .enumerate()
        .map(|(seq, payload)| committed(seq as u64 + 1, payload))
        .collect();

        let recovery = recovery(&events);

        assert_eq!(
            recovery.repair[0],
            EventPayload::ApprovalResolved {
                approval_id: ApprovalId::from("apr_7"),
                decision: ApprovalDecision::Deny,
                by: ApprovalBy::Policy,
            }
        );
        let EventPayload::ToolFinished { output_inline, .. } = &recovery.repair[1] else {
            panic!(
                "the call is answered after the approval: {:?}",
                recovery.repair
            );
        };
        assert_eq!(output_inline, UNANSWERED_APPROVAL_NOTE);
        assert_eq!(recovery.last_counter, 7, "the id is not minted again");
    }

    fn call_ids(repair: &[EventPayload]) -> Vec<String> {
        repair
            .iter()
            .filter_map(|payload| match payload {
                EventPayload::ToolFinished { call_id, .. } => Some(call_id.to_string()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_finished_turn_needs_nothing() {
        let events = vec![
            committed(1, created()),
            committed(2, user("msg_1")),
            committed(3, started("turn_2")),
            committed(4, reply("req_3", "msg_4", &[])),
            committed(5, finished("turn_2", TurnReason::Completed)),
        ];
        let recovery = recovery(&events);
        assert!(recovery.is_empty());
        assert_eq!(recovery.last_seq, 5);
    }

    #[test]
    fn a_log_without_a_turn_needs_nothing() {
        let events = vec![committed(1, created()), committed(2, user("msg_1"))];
        assert!(recovery(&events).is_empty());
    }

    #[test]
    fn an_unanswered_call_gets_an_interrupted_result() {
        let events = vec![
            committed(1, created()),
            committed(2, user("msg_1")),
            committed(3, started("turn_2")),
            committed(4, reply("req_3", "msg_4", &["call_a", "call_b"])),
            committed(5, tool_started("call_a")),
            committed(6, tool_finished("call_a")),
        ];
        let recovery = recovery(&events);

        assert!(!recovery.is_empty());
        assert_eq!(call_ids(&recovery.repair), ["call_b"]);
        assert_eq!(
            recovery.repair.last(),
            Some(&finished("turn_2", TurnReason::Interrupted))
        );
        // Every result is an interrupt, whether the command had started or not.
        for payload in &recovery.repair {
            if let EventPayload::ToolFinished { interrupted, .. } = payload {
                assert!(interrupted);
            }
        }
    }

    /// A vetoed call is answered by its veto, so a crash after one leaves the
    /// model's call accounted for and nothing to re-answer.
    #[test]
    fn a_vetoed_call_is_not_answered_a_second_time() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(
                3,
                EventPayload::ToolVetoed {
                    call_id: CallId::from("call_a"),
                    plugin: "guard".to_owned(),
                    reason: "no".to_owned(),
                },
            ),
        ];
        let recovery = recovery(&events);

        // Only the turn is left open; the call itself needs no repair.
        assert_eq!(recovery.repair.len(), 1, "{:?}", recovery.repair);
        assert!(call_ids(&recovery.repair).is_empty());
        assert_eq!(
            recovery.repair.last(),
            Some(&finished("turn_1", TurnReason::Interrupted))
        );
    }

    /// A plugin command the dead process was hosting has a `command.invoked` and
    /// no `command.finished`. Left that way, the resumed log keeps an invocation
    /// open forever, and the result of the call hosting it sits above a command
    /// that never ended.
    #[test]
    fn an_invocation_the_dead_process_was_hosting_is_closed_before_its_call() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, tool_started("call_a")),
            committed(
                4,
                EventPayload::CommandInvoked {
                    call_id: Some(CallId::from("call_a")),
                    invocation_id: InvocationId::from("inv_1"),
                    name: "hello".to_owned(),
                    argv: Vec::new(),
                },
            ),
        ];
        let repair = recovery(&events).repair;

        assert_eq!(
            repair.first(),
            Some(&EventPayload::CommandFinished {
                invocation_id: InvocationId::from("inv_1"),
                exit_code: 1,
                duration_ms: 0,
            })
        );
        assert!(matches!(
            repair.get(1),
            Some(EventPayload::ToolFinished { call_id, .. }) if call_id.as_str() == "call_a"
        ));
        assert_eq!(
            repair.last(),
            Some(&finished("turn_1", TurnReason::Interrupted))
        );
    }

    /// A command the session ran in the background outlives the call that started
    /// it, so a turn can be over while its invocation is not. A resume after that
    /// has to close the invocation even though the turn needs no repair at all.
    #[test]
    fn an_invocation_a_finished_turn_left_open_is_closed() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, tool_started("call_a")),
            committed(4, tool_finished("call_a")),
            committed(
                5,
                EventPayload::CommandInvoked {
                    call_id: None,
                    invocation_id: InvocationId::from("inv_1"),
                    name: "hello".to_owned(),
                    argv: Vec::new(),
                },
            ),
            committed(6, finished("turn_1", TurnReason::Completed)),
        ];
        let repair = recovery(&events).repair;

        // Nothing about the turn: it was finished, and a finished turn is not
        // repaired. Only the command is closed.
        assert_eq!(
            repair,
            vec![EventPayload::CommandFinished {
                invocation_id: InvocationId::from("inv_1"),
                exit_code: 1,
                duration_ms: 0,
            }]
        );
    }

    /// An invocation that did close needs nothing, and closing one twice would
    /// give the log two accounts of the same command.
    #[test]
    fn an_invocation_that_finished_is_not_closed_again() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, tool_started("call_a")),
            committed(
                4,
                EventPayload::CommandInvoked {
                    call_id: Some(CallId::from("call_a")),
                    invocation_id: InvocationId::from("inv_1"),
                    name: "hello".to_owned(),
                    argv: Vec::new(),
                },
            ),
            committed(
                5,
                EventPayload::CommandFinished {
                    invocation_id: InvocationId::from("inv_1"),
                    exit_code: 0,
                    duration_ms: 3,
                },
            ),
        ];
        let repair = recovery(&events).repair;

        assert!(
            !repair
                .iter()
                .any(|payload| matches!(payload, EventPayload::CommandFinished { .. })),
            "{repair:?}"
        );
        assert!(matches!(
            repair.first(),
            Some(EventPayload::ToolFinished { call_id, .. }) if call_id.as_str() == "call_a"
        ));
    }

    fn result_of(repair: &[EventPayload], call_id: &str) -> (String, u64, u64) {
        repair
            .iter()
            .find_map(|payload| match payload {
                EventPayload::ToolFinished {
                    call_id: id,
                    output_inline,
                    output_bytes,
                    output_lines,
                    ..
                } if id.as_str() == call_id => {
                    Some((output_inline.clone(), *output_bytes, *output_lines))
                }
                _ => None,
            })
            .expect("the call has a result")
    }

    /// The log says the command started and never finished, and the executor
    /// says it was still running: the result the resumed model reads has to say
    /// so, or it will run the command a second time.
    #[test]
    fn the_command_that_was_still_running_says_it_was_stopped() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, tool_started("call_a")),
        ];
        let repair = recovery_with(&events, Some(Leftover::Stopped), &[]).repair;

        let (note, bytes, lines) = result_of(&repair, "call_a");
        assert!(note.contains("was stopped"), "{note}");
        assert_eq!(bytes, note.len() as u64);
        assert_eq!(lines, 1);
    }

    /// A verdict that could not be settled covers a failed process-table read and
    /// an exit that was never confirmed, so the note may not claim the command was
    /// running or that it was deliberately left alone. It says only that the stop
    /// could not be confirmed.
    #[test]
    fn a_command_that_could_not_be_confirmed_stopped_claims_no_more_than_that() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, tool_started("call_a")),
        ];
        let repair = recovery_with(&events, Some(Leftover::LeftAlone), &[]).repair;

        let (note, _, _) = result_of(&repair, "call_a");
        assert!(note.contains("could not be confirmed stopped"), "{note}");
        assert!(note.contains("may still be running"), "{note}");
        assert!(!note.contains("A process that may have been"), "{note}");
        assert!(!note.contains("left alone"), "{note}");
    }

    /// A call the turn never started produced nothing, so there is nothing to
    /// report even when a record was found.
    #[test]
    fn a_call_that_never_started_is_not_given_the_note() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
        ];
        let repair = recovery_with(&events, Some(Leftover::Ended), &[]).repair;

        let (note, bytes, lines) = result_of(&repair, "call_a");
        assert_eq!(note, "");
        assert_eq!((bytes, lines), (0, 0));
    }

    /// A record can outlive its own call: the command finished and the process
    /// was killed before the record was deleted. Nothing was running, so the
    /// result claims nothing.
    #[test]
    fn a_result_the_log_already_answered_is_not_given_the_note() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a", "call_b"])),
            committed(3, tool_started("call_a")),
            committed(4, tool_finished("call_a")),
        ];
        let repair = recovery_with(&events, Some(Leftover::Ended), &[]).repair;

        let (note, _, _) = result_of(&repair, "call_b");
        assert_eq!(note, "", "the log does not say call_b started");
    }

    /// One reply can announce the same id twice, and the loop runs them in order,
    /// so a crash during the first leaves both occurrences unanswered. The note
    /// belongs to the first, which is the one that actually started.
    #[test]
    fn the_note_goes_to_the_first_unanswered_occurrence_of_the_running_call() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a", "call_a"])),
            committed(3, tool_started("call_a")),
        ];
        let repair = recovery_with(&events, Some(Leftover::Stopped), &[]).repair;

        let notes: Vec<String> = repair
            .iter()
            .filter_map(|payload| match payload {
                EventPayload::ToolFinished {
                    call_id,
                    output_inline,
                    ..
                } if call_id.as_str() == "call_a" => Some(output_inline.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(notes.len(), 2);
        assert!(notes[0].contains("was stopped"), "{}", notes[0]);
        assert_eq!(notes[1], "", "the second occurrence never started");
    }

    /// The log says the command started, and nothing that outlived the process
    /// says what became of it: no record was written, or the record could not be
    /// reconciled. The result has to admit that rather than read as "nothing ran".
    #[test]
    fn a_started_call_with_no_verdict_says_its_outcome_is_unknown() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a", "call_b"])),
            committed(3, tool_started("call_a")),
        ];
        let repair = recovery(&events).repair;

        let (note, bytes, lines) = result_of(&repair, "call_a");
        assert!(note.contains("outcome is unknown"), "{note}");
        assert!(note.contains("check before running it again"), "{note}");
        assert_eq!(bytes, note.len() as u64);
        assert_eq!(lines, 1);

        let (unstarted, bytes, lines) = result_of(&repair, "call_b");
        assert_eq!(unstarted, "", "a call that never started claims nothing");
        assert_eq!((bytes, lines), (0, 0));
    }

    /// A verdict still wins over the no-verdict note: the note is only for the
    /// case where nobody could settle the call.
    #[test]
    fn a_verdict_is_preferred_to_the_no_verdict_note() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, tool_started("call_a")),
        ];
        let repair = recovery_with(&events, Some(Leftover::Ended), &[]).repair;

        let (note, _, _) = result_of(&repair, "call_a");
        assert!(note.contains("may have finished"), "{note}");
        assert!(!note.contains("outcome is"), "{note}");
    }

    #[test]
    fn a_reused_call_id_gets_one_result_per_unanswered_occurrence() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, tool_finished("call_a")),
            // A second reply in the same turn that reuses the id and asks for
            // one more call before the process died.
            committed(4, reply("req_4", "msg_5", &["call_a", "call_b"])),
        ];
        let recovery = recovery(&events);
        // The earlier result answers only the earlier occurrence of `call_a`.
        assert_eq!(call_ids(&recovery.repair), ["call_a", "call_b"]);
    }

    #[test]
    fn a_reused_call_id_answered_each_time_needs_no_result() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, tool_finished("call_a")),
            committed(4, reply("req_4", "msg_5", &["call_a"])),
            committed(5, tool_finished("call_a")),
        ];
        let repair = recovery(&events).repair;
        assert_eq!(repair, vec![finished("turn_1", TurnReason::Interrupted)]);
    }

    #[test]
    fn a_reused_call_id_is_consumed_one_result_at_a_time() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, tool_finished("call_a")),
            committed(4, reply("req_4", "msg_5", &["call_a"])),
            committed(5, tool_finished("call_a")),
            // A third reuse that never got a result.
            committed(6, reply("req_6", "msg_7", &["call_a"])),
        ];
        let recovery = recovery(&events);
        assert_eq!(call_ids(&recovery.repair), ["call_a"]);
    }

    #[test]
    fn only_the_last_turn_is_repaired() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, started("turn_4")),
            committed(4, reply("req_5", "msg_6", &[])),
        ];
        let repair = recovery(&events).repair;
        assert!(call_ids(&repair).is_empty());
        assert_eq!(
            repair,
            vec![finished("turn_4", TurnReason::Interrupted)],
            "the earlier turn is left as it is"
        );
    }

    #[test]
    fn no_call_the_log_answers_is_answered_again() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a", "call_b"])),
            committed(3, tool_started("call_a")),
            committed(4, tool_finished("call_a")),
            committed(5, tool_started("call_b")),
            committed(6, tool_finished("call_b")),
        ];
        let repair = recovery(&events).repair;
        assert_eq!(repair, vec![finished("turn_1", TurnReason::Interrupted)]);
    }

    #[test]
    fn the_folded_transcript_pairs_every_call_with_one_result() {
        // The invariant the whole repair exists for.
        let mut events = vec![
            committed(1, user("msg_1")),
            committed(2, started("turn_2")),
            committed(3, reply("req_3", "msg_4", &["call_a", "call_b"])),
            committed(4, tool_started("call_a")),
        ];
        let recovery = recovery(&events);
        assert_eq!(recovery.last_counter, 4);
        for payload in recovery.repair {
            let seq = events.len() as u64 + 1;
            events.push(committed(seq, payload));
        }

        let snapshot = crate::fold::fold(events);
        let calls: Vec<CallId> = snapshot
            .messages
            .iter()
            .flat_map(|message| match message {
                Message::Assistant { tool_calls, .. } => tool_calls
                    .iter()
                    .map(|call| call.call_id.clone())
                    .collect::<Vec<_>>(),
                _ => Vec::new(),
            })
            .collect();
        let results: Vec<CallId> = snapshot
            .messages
            .iter()
            .filter_map(|message| match message {
                Message::Tool { tool_call_id, .. } => Some(tool_call_id.clone()),
                _ => None,
            })
            .collect();

        assert_eq!(calls.len(), 2);
        assert_eq!(results.len(), calls.len());
        for call in &calls {
            assert_eq!(results.iter().filter(|result| *result == call).count(), 1);
        }
        assert_eq!(snapshot.turns[0].reason, Some(TurnReason::Interrupted));
    }

    fn invoked(call: Option<&str>, invocation: &str) -> EventPayload {
        EventPayload::CommandInvoked {
            call_id: call.map(CallId::from),
            invocation_id: InvocationId::from(invocation),
            name: "delegate".to_owned(),
            argv: Vec::new(),
        }
    }

    /// A turn the process died in, inside a bash call whose shim had asked the
    /// session to run a command: the one shape in which a call can be waiting on a
    /// child.
    fn inside_a_hosted_command() -> Vec<Event> {
        vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, tool_started("call_a")),
            committed(4, invoked(Some("call_a"), "inv_1")),
        ]
    }

    /// A session below the resumed one whose turn the kill left open and which
    /// left nothing running: all that is known of it is that it had not answered.
    fn child(id: &str) -> Descendant {
        Descendant {
            id: SessionId::from(id),
            interrupted: true,
            reaped: Vec::new(),
            unsettled: false,
            children: Vec::new(),
        }
    }

    fn left_stopped(id: &str) -> Descendant {
        Descendant {
            reaped: vec![Reaped::Stopped { pid: 41 }],
            ..child(id)
        }
    }

    fn left_unverified(id: &str) -> Descendant {
        Descendant {
            reaped: vec![Reaped::Unverified {
                pid: 42,
                reason: "ps could not be read".to_owned(),
            }],
            ..child(id)
        }
    }

    fn note_with(
        events: &[Event],
        leftover: Option<Leftover>,
        descendants: &[Descendant],
    ) -> String {
        result_of(
            &recovery_with(events, leftover, descendants).repair,
            "call_a",
        )
        .0
    }

    const CLOSED: &str = "servo was killed while this command ran, which was waiting on \
        session c1 to answer. Its turn was closed at the resume, so whatever it did up to \
        that point happened.";
    const STOPPED: &str = "servo was killed while this command ran, which was waiting on \
        session c1. Its work was still running at the resume and was stopped, so whatever \
        it did up to that point happened.";
    const UNKNOWN: &str = "servo was killed while this command ran, which was waiting on \
        session c1. Its work could not be confirmed stopped at the resume and may still be \
        running, so what it did is unknown.";

    /// The three things a resume can know about a child the call was waiting on,
    /// each said in the words it earns, and each naming the session so the model
    /// can look it up.
    #[test]
    fn a_call_waiting_on_a_child_says_what_became_of_the_child() {
        let events = inside_a_hosted_command();

        assert_eq!(note_with(&events, None, &[child("c1")]), CLOSED);
        assert_eq!(note_with(&events, None, &[left_stopped("c1")]), STOPPED);
        assert_eq!(note_with(&events, None, &[left_unverified("c1")]), UNKNOWN);
    }

    /// A session the resume could not reach or settle may still be running, so it
    /// reads as the weakest outcome even though no verdict was reached about it.
    #[test]
    fn a_child_that_could_not_be_settled_leaves_the_outcome_unknown() {
        let events = inside_a_hosted_command();
        let held = Descendant {
            interrupted: false,
            unsettled: true,
            ..child("c1")
        };

        assert_eq!(note_with(&events, None, &[held]), UNKNOWN);
    }

    /// Every child that has something to say is named, in the order they were
    /// started, and the sentence agrees with how many there are.
    #[test]
    fn several_children_are_named_and_the_note_agrees_with_their_number() {
        let events = inside_a_hosted_command();

        assert_eq!(
            note_with(&events, None, &[child("c1"), child("c2")]),
            "servo was killed while this command ran, which was waiting on sessions c1, c2 \
             to answer. Their turns were closed at the resume, so whatever they did up to \
             that point happened."
        );
        assert_eq!(
            note_with(&events, None, &[left_stopped("c1"), left_stopped("c2")]),
            "servo was killed while this command ran, which was waiting on sessions c1, c2. \
             Their work was still running at the resume and was stopped, so whatever they \
             did up to that point happened."
        );
        assert_eq!(
            note_with(
                &events,
                None,
                &[left_unverified("c1"), left_unverified("c2")]
            ),
            "servo was killed while this command ran, which was waiting on sessions c1, c2. \
             Their work could not be confirmed stopped at the resume and may still be \
             running, so what they did is unknown."
        );
    }

    /// The note says no more than its weakest member allows: one child that could
    /// not be confirmed stopped keeps the stopped one beside it from being claimed.
    #[test]
    fn several_children_read_as_the_weakest_of_them() {
        let events = inside_a_hosted_command();

        let said = note_with(&events, None, &[left_stopped("c1"), left_unverified("c2")]);
        assert!(said.contains("sessions c1, c2"), "{said}");
        assert!(said.contains("could not be confirmed stopped"), "{said}");
        assert!(!said.contains("was stopped"), "{said}");
    }

    /// Only the children that have something to say are named: one that finished
    /// its work long before the kill, or whose commands were already gone, has
    /// nothing to do with what the call was waiting on.
    #[test]
    fn a_child_with_nothing_to_report_is_not_named() {
        let events = inside_a_hosted_command();
        let finished = Descendant {
            interrupted: false,
            ..child("done")
        };
        let gone = Descendant {
            interrupted: false,
            reaped: vec![Reaped::Gone],
            ..child("gone")
        };

        assert_eq!(
            note_with(
                &events,
                None,
                &[finished.clone(), child("c1"), gone.clone()]
            ),
            CLOSED
        );
        assert_eq!(
            note_with(&events, Some(Leftover::Ended), &[finished, gone]),
            note_with(&events, Some(Leftover::Ended), &[]),
            "nothing below the call said anything, so its note is the one it always had"
        );
    }

    /// A grandchild's outcome reaches the call through the child that started it:
    /// the call waited on the child, so the child is the one it names, and what
    /// the grandchild left is what the note says.
    #[test]
    fn a_grandchilds_outcome_reaches_the_note_through_its_parent() {
        let events = inside_a_hosted_command();
        let grandchild = Descendant {
            interrupted: false,
            ..left_stopped("g1")
        };
        let middle = Descendant {
            interrupted: false,
            children: vec![grandchild],
            ..child("c1")
        };

        assert_eq!(
            note_with(&events, None, std::slice::from_ref(&middle)),
            STOPPED
        );

        let unreachable = Descendant {
            interrupted: false,
            unsettled: true,
            ..child("g1")
        };
        let held_below = Descendant {
            children: vec![unreachable],
            ..middle
        };
        assert_eq!(note_with(&events, None, &[held_below]), UNKNOWN);
    }

    /// The call's own verdict is about the shim that was running it, so it says
    /// nothing about the work below it when it is "gone" or missing; a verdict
    /// that the shim itself could not be confirmed stopped still counts, and so
    /// does a stopped shim beside a child that is only known to have been closed.
    #[test]
    fn the_calls_own_verdict_and_the_childrens_read_as_the_weakest_of_them() {
        let events = inside_a_hosted_command();
        let closed = || vec![child("c1")];
        let stopped = || vec![left_stopped("c1")];
        let unknown = || vec![left_unverified("c1")];

        for (own, below, expected, case) in [
            (
                None,
                closed(),
                CLOSED,
                "no verdict says nothing of the work",
            ),
            (
                Some(Leftover::Ended),
                closed(),
                CLOSED,
                "a shim that was gone says nothing of it",
            ),
            (
                Some(Leftover::Stopped),
                closed(),
                STOPPED,
                "a stopped shim is a stop",
            ),
            (
                Some(Leftover::LeftAlone),
                closed(),
                UNKNOWN,
                "an unconfirmed shim is unknown",
            ),
            (None, stopped(), STOPPED, "no verdict beside a stop"),
            (
                Some(Leftover::Ended),
                stopped(),
                STOPPED,
                "a gone shim beside a stop",
            ),
            (Some(Leftover::Stopped), stopped(), STOPPED, "two stops"),
            (
                Some(Leftover::LeftAlone),
                stopped(),
                UNKNOWN,
                "unknown outranks a stop",
            ),
            (None, unknown(), UNKNOWN, "no verdict beside unknown"),
            (
                Some(Leftover::Ended),
                unknown(),
                UNKNOWN,
                "a gone shim beside unknown",
            ),
            (
                Some(Leftover::Stopped),
                unknown(),
                UNKNOWN,
                "unknown below outranks a stop",
            ),
            (
                Some(Leftover::LeftAlone),
                unknown(),
                UNKNOWN,
                "unknown twice",
            ),
        ] {
            assert_eq!(note_with(&events, own, &below), expected, "{case}");
        }
    }

    /// Only a hosted command can wait on a child. A plain `sleep 5` running beside
    /// an orphaned child has nothing to do with it, and blaming the child on it
    /// would tell the model a different command may have done what it did.
    #[test]
    fn a_call_that_was_not_hosting_a_command_is_not_blamed_on_the_children() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, tool_started("call_a")),
        ];
        let below = [left_stopped("c1")];

        assert_eq!(
            note_with(&events, Some(Leftover::Stopped), &below),
            note_with(&events, Some(Leftover::Stopped), &[])
        );
        assert_eq!(
            note_with(&events, None, &below),
            NO_VERDICT_NOTE,
            "a missing verdict is still a missing verdict"
        );
    }

    /// Pins an approximation, not an ideal (ADR-0027, Consequences). The blame is
    /// by an open `command.invoked` with the call's id, not by what the command
    /// is, so a hosted command that never delegated, here `hello`, is blamed on an
    /// older session below that the kill left interrupted, stopped or unsettled,
    /// and the call's own "may have finished" is dropped. Refining it means
    /// recording the call on `child.spawned`, which is a protocol change: when that
    /// lands, this test is the one to change on purpose.
    #[test]
    fn a_hosted_command_that_did_not_delegate_is_still_blamed_on_older_sessions_below_it() {
        let mut events = inside_a_hosted_command();
        events[3] = committed(
            4,
            EventPayload::CommandInvoked {
                call_id: Some(CallId::from("call_a")),
                invocation_id: InvocationId::from("inv_1"),
                name: "hello".to_owned(),
                argv: Vec::new(),
            },
        );
        let unblamed = note_with(&events, Some(Leftover::Ended), &[]);
        assert!(unblamed.contains("may have finished"), "{unblamed}");

        let older = [left_stopped("c1")];
        let blamed = note_with(&events, Some(Leftover::Ended), &older);

        assert_eq!(blamed, STOPPED);
        assert!(!blamed.contains("may have finished"), "{blamed}");
        let interrupted = note_with(&events, Some(Leftover::Ended), &[child("c1")]);
        assert_eq!(interrupted, CLOSED, "an interrupted session is blamed too");
        let unsettled = Descendant {
            interrupted: false,
            unsettled: true,
            ..child("c1")
        };
        assert_eq!(
            note_with(&events, Some(Leftover::Ended), &[unsettled]),
            UNKNOWN,
            "so is one that could not be settled"
        );
    }

    /// The command has to be the running call's: one another call hosted, or one
    /// that had already ended, is not what the shell was waiting on.
    #[test]
    fn a_command_another_call_hosted_or_one_that_ended_is_not_what_the_call_waited_on() {
        let other = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a", "call_b"])),
            committed(3, tool_started("call_b")),
            committed(4, invoked(Some("call_b"), "inv_1")),
            committed(
                5,
                EventPayload::CommandFinished {
                    invocation_id: InvocationId::from("inv_1"),
                    exit_code: 0,
                    duration_ms: 3,
                },
            ),
            committed(6, tool_finished("call_b")),
            committed(7, tool_started("call_a")),
            committed(8, invoked(Some("call_b"), "inv_2")),
        ];
        let ended = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, tool_started("call_a")),
            committed(4, invoked(Some("call_a"), "inv_1")),
            committed(
                5,
                EventPayload::CommandFinished {
                    invocation_id: InvocationId::from("inv_1"),
                    exit_code: 0,
                    duration_ms: 3,
                },
            ),
        ];
        let below = [left_stopped("c1")];

        for events in [other, ended] {
            assert_eq!(
                note_with(&events, Some(Leftover::Ended), &below),
                note_with(&events, Some(Leftover::Ended), &[])
            );
        }
    }

    /// A hosted command that no call started, such as one a background job
    /// ran, has no call whose result could carry the blame.
    #[test]
    fn a_command_no_call_started_blames_nothing_on_the_running_call() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, tool_started("call_a")),
            committed(4, invoked(None, "inv_1")),
        ];

        assert_eq!(
            note_with(&events, Some(Leftover::Ended), &[left_stopped("c1")]),
            note_with(&events, Some(Leftover::Ended), &[])
        );
    }

    /// The command exited and the call was waiting on an answer, which a child
    /// cannot be part of: the approval note keeps the call.
    #[test]
    fn the_pending_approval_note_outranks_the_children() {
        let mut events = inside_a_hosted_command();
        events.push(committed(
            5,
            EventPayload::ApprovalRequested {
                approval_id: ApprovalId::from("apr_7"),
                call_id: CallId::from("call_a"),
                kind: servo_agent_sdk::ESCALATION_KIND.to_owned(),
                detail: servo_agent_sdk::Escalation {
                    exit_code: Some(1),
                    denials: Vec::new(),
                    grant: None,
                },
            },
        ));

        assert_eq!(
            note_with(&events, Some(Leftover::Stopped), &[left_unverified("c1")]),
            UNANSWERED_APPROVAL_NOTE
        );
    }

    /// With no call running there is nothing to say, whatever was found below.
    #[test]
    fn nothing_is_blamed_when_no_call_was_running() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
        ];

        let repair = recovery_with(&events, None, &[left_unverified("c1")]).repair;
        assert_eq!(result_of(&repair, "call_a").0, "");
        assert_eq!(repair, recovery(&events).repair);
    }

    /// A result that carries a child's account is still counted in bytes and
    /// lines, like every other note a call is given.
    #[test]
    fn a_note_about_a_child_is_counted_like_any_other() {
        let events = inside_a_hosted_command();
        let repair = recovery_with(&events, None, &[left_stopped("c1")]).repair;

        let (note, bytes, lines) = result_of(&repair, "call_a");
        assert_eq!(bytes, note.len() as u64);
        assert_eq!(lines, 1);
    }

    /// The hosted command is closed before the call that hosted it whatever was
    /// found below, so the order the repair has always had is kept.
    #[test]
    fn what_was_found_below_does_not_reorder_the_repair() {
        let events = inside_a_hosted_command();
        let with = recovery_with(&events, None, &[left_stopped("c1")]).repair;
        let without = recovery_with(&events, None, &[]).repair;

        let kinds = |repair: &[EventPayload]| -> Vec<&'static str> {
            repair
                .iter()
                .map(|payload| match payload {
                    EventPayload::CommandFinished { .. } => "command.finished",
                    EventPayload::ToolFinished { .. } => "tool.finished",
                    EventPayload::TurnFinished { .. } => "turn.finished",
                    _ => "other",
                })
                .collect()
        };
        assert_eq!(
            kinds(&with),
            ["command.finished", "tool.finished", "turn.finished"]
        );
        assert_eq!(kinds(&with), kinds(&without));
    }

    /// The turn the process died in is the one a resume closes, and whether one
    /// is left open is what says a session was running when the servo was killed.
    #[test]
    fn a_turn_that_never_finished_is_left_open() {
        let events = vec![
            committed(1, created()),
            committed(2, started("turn_1")),
            committed(3, reply("req_2", "msg_3", &[])),
        ];
        assert!(turn_left_open(&events));
    }

    #[test]
    fn a_turn_that_finished_or_never_started_is_not_left_open() {
        let finished = vec![
            committed(1, started("turn_1")),
            committed(2, finished("turn_1", TurnReason::Interrupted)),
        ];
        assert!(!turn_left_open(&finished), "a finished turn is closed");
        assert!(!turn_left_open(&[]), "an empty log ran nothing");
        assert!(
            !turn_left_open(&[committed(1, created()), committed(2, user("msg_1"))]),
            "a message with no turn started nothing"
        );
    }

    /// Only the last turn counts: an earlier one that never finished is past
    /// repairing, and the session moved on from it.
    #[test]
    fn only_the_last_turn_decides_whether_a_turn_was_left_open() {
        let moved_on = vec![
            committed(1, started("turn_1")),
            committed(2, started("turn_2")),
            committed(3, finished("turn_2", TurnReason::Completed)),
        ];
        assert!(!turn_left_open(&moved_on));

        let reopened = vec![
            committed(1, started("turn_1")),
            committed(2, finished("turn_1", TurnReason::Completed)),
            committed(3, started("turn_2")),
        ];
        assert!(turn_left_open(&reopened));
    }

    /// A store that hands over a slice rather than a vector is read the same way,
    /// with nothing dropped.
    #[test]
    fn a_stored_log_built_from_a_slice_keeps_its_events() {
        let log = StoredLog::from_slice(&[committed(1, started("turn_1"))]);
        assert_eq!(log.events.len(), 1);
        assert_eq!(log.dropped_bytes, 0);
    }

    fn shell_started(shell_id: &str, command: &str) -> EventPayload {
        EventPayload::ShellStarted {
            shell_id: CallId::from(shell_id),
            command: command.to_owned(),
            timeout_s: 120,
        }
    }

    fn shell_finished(shell_id: &str, msg_id: &str) -> EventPayload {
        EventPayload::ShellFinished {
            shell_id: CallId::from(shell_id),
            msg_id: MsgId::from(msg_id),
            command: "make".to_owned(),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            duration_ms: 3,
            output_inline: "ok".to_owned(),
            output_path: None,
            output_bytes: 2,
            output_lines: 1,
            binary: false,
        }
    }

    /// A person's command between two turns, which the process died in.
    fn a_command_the_process_died_in() -> Vec<Event> {
        vec![
            committed(1, created()),
            committed(2, user("msg_1")),
            committed(3, started("turn_2")),
            committed(4, reply("req_3", "msg_4", &[])),
            committed(5, finished("turn_2", TurnReason::Completed)),
            committed(6, shell_started("shell_5", "make")),
        ]
    }

    /// The command a person ran has no turn to be closed with, so a log whose last
    /// turn is over still has an open start. It gets the result a live interrupt
    /// would have written, so the model does not read a conversation in which the
    /// person's command never ended, and the id it is given is one nothing used.
    #[test]
    fn a_persons_command_the_process_died_in_is_closed_as_interrupted() {
        let recovery = recovery(&a_command_the_process_died_in());

        assert_eq!(recovery.repair.len(), 1, "{:?}", recovery.repair);
        let EventPayload::ShellFinished {
            shell_id,
            msg_id,
            command,
            exit_code,
            signal,
            timed_out,
            interrupted,
            output_inline,
            output_bytes,
            output_lines,
            ..
        } = &recovery.repair[0]
        else {
            panic!("a result for the command: {:?}", recovery.repair);
        };
        assert_eq!(shell_id.as_str(), "shell_5");
        assert_eq!(command, "make");
        assert_eq!((*exit_code, *signal, *timed_out), (None, None, false));
        assert!(interrupted);
        assert_eq!(output_inline.as_str(), NO_VERDICT_NOTE);
        assert_eq!(*output_bytes, NO_VERDICT_NOTE.len() as u64);
        assert_eq!(*output_lines, 1);
        assert_eq!(msg_id.as_str(), "msg_6", "the next id above shell_5");
        assert_eq!(recovery.last_counter, 6, "and nothing mints it again");
    }

    #[test]
    fn a_developer_message_id_raises_the_next_minted_id() {
        let mut events = a_command_the_process_died_in();
        events.push(committed(
            7,
            EventPayload::DeveloperMessage {
                msg_id: MsgId::from("msg_7"),
                content: "a background job settled".to_owned(),
                trigger: Some(servo_agent_sdk::WakeTrigger::BackgroundJobs { count: 1 }),
            },
        ));
        let recovery = recovery(&events);
        let EventPayload::ShellFinished { msg_id, .. } = &recovery.repair[0] else {
            panic!("a result for the command: {:?}", recovery.repair);
        };
        assert_eq!(msg_id.as_str(), "msg_8");
        assert_eq!(recovery.last_counter, 8);
    }

    /// What the executor found of the command's group is what the result says, the
    /// way it is for a model's command.
    #[test]
    fn a_persons_command_reports_what_became_of_its_process_group() {
        for (leftover, said) in [
            (Leftover::Stopped, "was stopped"),
            (Leftover::LeftAlone, "could not be confirmed stopped"),
            (Leftover::Ended, "may have finished"),
        ] {
            let recovery = recovery_with(&a_command_the_process_died_in(), Some(leftover), &[]);
            let EventPayload::ShellFinished { output_inline, .. } = &recovery.repair[0] else {
                panic!("a result for the command: {:?}", recovery.repair);
            };
            assert!(
                output_inline.contains(said),
                "{leftover:?}: {output_inline}"
            );
        }
    }

    /// A command that ended needs nothing, and closing it again would give the log
    /// two accounts of one command.
    #[test]
    fn a_persons_command_that_finished_is_not_closed_again() {
        let mut events = a_command_the_process_died_in();
        events.push(committed(7, shell_finished("shell_5", "msg_6")));
        let recovery = recovery(&events);
        assert!(recovery.is_empty(), "{:?}", recovery.repair);
        assert_eq!(
            recovery.last_counter, 6,
            "the ids the command used are counted, so none is issued twice"
        );
    }

    /// A session that has not had a turn can still have run a command, and its log
    /// has no `turn.started` to hang a repair on.
    #[test]
    fn a_persons_command_in_a_session_with_no_turn_is_closed() {
        let events = vec![
            committed(1, created()),
            committed(2, shell_started("shell_1", "pwd")),
        ];
        let recovery = recovery(&events);
        assert!(matches!(
            recovery.repair.as_slice(),
            [EventPayload::ShellFinished { shell_id, interrupted: true, .. }] if shell_id.as_str() == "shell_1"
        ));
        assert_eq!(recovery.turn_id, None, "no turn was open");
    }

    /// A request to rerun the command was open when the process died: it granted
    /// nothing, and the log says so before the command's own result, which says
    /// it was not rerun.
    #[test]
    fn a_persons_command_waiting_on_an_approval_is_denied_and_says_it_was_not_rerun() {
        let mut events = a_command_the_process_died_in();
        events.push(committed(
            7,
            EventPayload::ApprovalRequested {
                approval_id: ApprovalId::from("apr_7"),
                call_id: CallId::from("shell_5"),
                kind: servo_agent_sdk::ESCALATION_KIND.to_owned(),
                detail: servo_agent_sdk::Escalation {
                    exit_code: Some(1),
                    denials: Vec::new(),
                    grant: None,
                },
            },
        ));
        let recovery = recovery(&events);

        assert_eq!(
            recovery.repair[0],
            EventPayload::ApprovalResolved {
                approval_id: ApprovalId::from("apr_7"),
                decision: ApprovalDecision::Deny,
                by: ApprovalBy::Policy,
            }
        );
        let EventPayload::ShellFinished {
            output_inline,
            msg_id,
            ..
        } = &recovery.repair[1]
        else {
            panic!(
                "the command is closed after the approval: {:?}",
                recovery.repair
            );
        };
        assert_eq!(output_inline.as_str(), UNANSWERED_APPROVAL_NOTE);
        assert_eq!(msg_id.as_str(), "msg_8", "above apr_7");
    }

    /// A plugin command the person's command was hosting is closed once, before the
    /// result of the command that hosted it, whether or not a turn ever started to
    /// scan for it.
    #[test]
    fn an_invocation_a_persons_command_was_hosting_is_closed_once() {
        let invoked = EventPayload::CommandInvoked {
            call_id: Some(CallId::from("shell_1")),
            invocation_id: InvocationId::from("inv_1"),
            name: "context".to_owned(),
            argv: Vec::new(),
        };
        let closed = EventPayload::CommandFinished {
            invocation_id: InvocationId::from("inv_1"),
            exit_code: 1,
            duration_ms: 0,
        };
        for (name, turns) in [("with no turn", false), ("after a turn", true)] {
            let mut events = vec![committed(1, created())];
            if turns {
                events.push(committed(2, started("turn_2")));
                events.push(committed(3, finished("turn_2", TurnReason::Completed)));
            }
            let at = events.len() as u64;
            events.push(committed(at + 1, shell_started("shell_1", "context")));
            events.push(committed(at + 2, invoked.clone()));

            let repair = recovery(&events).repair;
            assert_eq!(repair.len(), 2, "{name}: {repair:?}");
            assert_eq!(repair[0], closed, "{name}");
            assert!(
                matches!(&repair[1], EventPayload::ShellFinished { .. }),
                "{name}: {repair:?}"
            );
        }
    }

    /// The repaired log folds to the message the live interrupt would have, so the
    /// resumed model is told what became of a command the person ran.
    #[test]
    fn a_repaired_persons_command_folds_to_an_interrupted_user_message() {
        let mut events = a_command_the_process_died_in();
        for payload in recovery_with(&events, Some(Leftover::Stopped), &[]).repair {
            let seq = events.len() as u64 + 1;
            events.push(committed(seq, payload));
        }
        let snapshot = crate::fold::fold(events);
        let last = snapshot.messages.last().expect("a message").text();
        assert!(
            last.starts_with("<shell command=\"make\">\ninterrupted by user\nservo was killed"),
            "{last}"
        );
        assert_eq!(snapshot.last_message_id, Some(MsgId::from("msg_6")));
    }

    /// A command a person ran that was hosting a plugin command can have been
    /// waiting on a session below it, so its result names that session, as a model's
    /// call would.
    #[test]
    fn a_persons_command_that_was_hosting_a_command_names_the_sessions_below() {
        let events = vec![
            committed(1, created()),
            committed(2, shell_started("shell_1", "make")),
            committed(3, invoked(Some("shell_1"), "inv_1")),
        ];
        let recovery = recovery_with(&events, Some(Leftover::Ended), &[left_stopped("c1")]);
        let said = recovery
            .repair
            .iter()
            .find_map(|payload| match payload {
                EventPayload::ShellFinished { output_inline, .. } => Some(output_inline.clone()),
                _ => None,
            })
            .expect("a result for the command");
        assert!(said.contains("waiting on session c1"), "{said}");
        assert!(
            recovery.repair.iter().any(
                |payload| matches!(payload, EventPayload::CommandFinished { invocation_id, .. } if invocation_id.as_str() == "inv_1")
            ),
            "the invocation it hosted is closed first"
        );
    }

    /// After a finished turn the turn's own repair already closes the plugin command
    /// the person's command was hosting, which says nothing about whether the
    /// sessions below it were still running: the log did, and the command is
    /// still named as the one that waited on them, with the invocation closed once.
    #[test]
    fn a_hosting_command_still_names_the_sessions_below_when_the_turn_repair_closed_its_invocation()
    {
        let events = vec![
            committed(1, created()),
            committed(2, started("turn_2")),
            committed(3, finished("turn_2", TurnReason::Completed)),
            committed(4, shell_started("shell_5", "make")),
            committed(5, invoked(Some("shell_5"), "inv_1")),
        ];
        let recovery = recovery_with(&events, Some(Leftover::Ended), &[left_stopped("c1")]);
        let closed = recovery
            .repair
            .iter()
            .filter(|payload| {
                matches!(payload, EventPayload::CommandFinished { invocation_id, .. } if invocation_id.as_str() == "inv_1")
            })
            .count();
        assert_eq!(closed, 1, "{:?}", recovery.repair);
        let said = recovery
            .repair
            .iter()
            .find_map(|payload| match payload {
                EventPayload::ShellFinished { output_inline, .. } => Some(output_inline.clone()),
                _ => None,
            })
            .expect("a result for the command");
        assert!(said.contains("waiting on session c1"), "{said}");
    }

    /// A command that hosted nothing cannot have been waiting on a child, so the
    /// sessions below are not blamed on it.
    #[test]
    fn a_persons_command_that_hosted_nothing_is_not_blamed_on_the_sessions_below() {
        let events = vec![
            committed(1, created()),
            committed(2, shell_started("shell_1", "make")),
        ];
        let said = |descendants: &[Descendant]| {
            recovery_with(&events, Some(Leftover::Ended), descendants)
                .repair
                .into_iter()
                .find_map(|payload| match payload {
                    EventPayload::ShellFinished { output_inline, .. } => Some(output_inline),
                    _ => None,
                })
                .expect("a result for the command")
        };
        assert_eq!(said(&[left_stopped("c1")]), said(&[]));
    }
}

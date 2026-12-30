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
    ApprovalBy, ApprovalDecision, ApprovalId, CallId, CommittedPayload, Event, EventPayload,
    InvocationId, MsgId, PERMISSIONS_ID, PermissionDecision, PermissionId, QuestionId,
    QuestionOutcome, Reaped, SessionId, TurnId, TurnReason,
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

/// Why a call is refused when servo ended while the owner was asked about it.
const UNANSWERED_PERMISSION_NOTE: &str = "servo ended before the user answered";

/// What a person's command reads when servo ended while asking whether to run it.
const UNSTARTED_APPROVAL_NOTE: &str = "servo ended before the request to run this command \
    without the sandbox was answered, so it did not run.";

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
    pub repair: Vec<CommittedPayload>,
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
                CommittedPayload::QuestionResolved { question_id: done, .. } if done == question_id
            )
        });
        if !settled {
            recovery.repair.push(CommittedPayload::QuestionResolved {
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
                CommittedPayload::McpElicitationResolved { server: done_server, request_id: done_id, .. }
                if done_server == &server && done_id == &request_id
            )
        });
        if !settled {
            recovery
                .repair
                .push(CommittedPayload::McpElicitationResolved {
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
        .filter_map(|event| event.seq())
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
        recovery.repair.push(CommittedPayload::CommandFinished {
            invocation_id,
            exit_code: 1,
            duration_ms: 0,
        });
    }

    // A question the model asked and nobody answered closed as cancelled, never
    // as an answer, before the call it was about is closed. This runs even when
    // the turn finished: a dangling request is never actionable on resume. The whole
    // log is read, because an agent can ask in one turn and still wait in a later one.
    let mut pending_questions: Vec<(&QuestionId, &CallId)> = Vec::new();
    for event in events {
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
        recovery.repair.push(CommittedPayload::QuestionResolved {
            question_id: (*question_id).clone(),
            outcome: QuestionOutcome::Cancelled,
        });
    }

    // A grant nobody answered granted nothing. Close it as refused on resume.
    let mut pending_grants: Vec<&servo_agent_sdk::GrantId> = Vec::new();
    for event in events {
        match &event.payload {
            EventPayload::GrantRequested { grant_id, .. } => pending_grants.push(grant_id),
            EventPayload::GrantResolved { grant_id, .. } => {
                pending_grants.retain(|id| *id != grant_id);
            }
            _ => {}
        }
    }
    for grant_id in pending_grants {
        recovery.repair.push(CommittedPayload::GrantResolved {
            grant_id: grant_id.clone(),
            decision: servo_agent_sdk::GrantDecision::Deny,
            by: ApprovalBy::Policy,
        });
    }

    // A permission nobody gave is a refusal. The whole log is read for them, and a
    // finished turn's too, because a background job can ask at any time and outlive
    // the turn it asked in.
    let waiting = unanswered_permissions(events);
    recovery
        .repair
        .extend(waiting.iter().map(refused_permission));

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
        recovery.repair.push(CommittedPayload::ApprovalResolved {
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
        if pending.iter().any(|(_, call)| *call == running)
            || waiting
                .iter()
                .any(|open| open.rerun && open.call_id == Some(running))
        {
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

    let mut never_started: Vec<&CallId> = waiting
        .iter()
        .filter(|open| !open.started)
        .filter_map(|open| open.call_id)
        .collect();
    for (index, call) in unanswered.into_iter().enumerate() {
        if let Some(at) = never_started.iter().position(|waited| **waited == call) {
            never_started.remove(at);
            recovery.repair.push(CommittedPayload::ToolVetoed {
                call_id: call,
                plugin: PERMISSIONS_ID.to_owned(),
                reason: UNANSWERED_PERMISSION_NOTE.to_owned(),
                content: Some(crate::session::not_run(UNANSWERED_PERMISSION_NOTE)),
            });
            continue;
        }
        // A call that never started produced nothing, and a call the log says
        // started but nobody can settle gets the note above instead of an empty
        // result. Everything else is the same synthesized interrupt the live path
        // writes: it may have produced output the dead process was holding.
        let note = if Some(index) == noted {
            note.as_deref()
        } else {
            None
        };
        recovery.repair.push(CommittedPayload::ToolFinished {
            call_id: call.clone(),
            shell_reset: false,
            shell: servo_agent_sdk::protocol::ShellRecord::default(),
            cwd: None,
            outcome: servo_agent_sdk::protocol::ExecOutcome::new(
                0,
                note.unwrap_or_default().to_owned(),
            )
            .with_exit_code(None)
            .with_signal(None)
            .with_timed_out(false)
            .with_interrupted(true)
            .with_output_path(None)
            .with_output_bytes(note.map_or(0, |note| note.len() as u64))
            .with_output_lines(u64::from(note.is_some()))
            .with_binary(false),
            parts: Vec::new(),
            annotations: Vec::new(),
        });
    }

    // The provider may bill the request that was out, and nothing else says that it was.
    recovery.repair.extend(crate::metering::left_out(events));
    recovery.repair.push(CommittedPayload::TurnFinished {
        turn_id,
        reason: TurnReason::Interrupted,
        stopped_by: None,
    });
    recovery
}

/// One permission question the log never answers.
struct OpenPermission<'a> {
    id: &'a PermissionId,
    call_id: Option<&'a CallId>,
    /// The line had run once and was stopped at a guarded file.
    rerun: bool,
    /// The call it belongs to was running, whether or not its line was the one
    /// asked about: a Servo command inside it can ask as well.
    started: bool,
}

fn unanswered_permissions(events: &[Event]) -> Vec<OpenPermission<'_>> {
    let mut open: Vec<OpenPermission<'_>> = Vec::new();
    let mut running: Vec<&CallId> = Vec::new();
    for event in events {
        match &event.payload {
            EventPayload::ToolStarted { call_id, .. } => running.push(call_id),
            EventPayload::ToolFinished { call_id, .. } => running.retain(|id| *id != call_id),
            EventPayload::PermissionRequested {
                permission_id,
                call_id,
                rerun,
                ..
            } => open.push(OpenPermission {
                id: permission_id,
                call_id: call_id.as_ref(),
                rerun: *rerun,
                started: call_id.as_ref().is_some_and(|id| running.contains(&id)),
            }),
            EventPayload::PermissionResolved { permission_id, .. } => {
                open.retain(|asked| asked.id != permission_id);
            }
            _ => {}
        }
    }
    open
}

fn refused_permission(open: &OpenPermission<'_>) -> CommittedPayload {
    CommittedPayload::PermissionResolved {
        permission_id: open.id.clone(),
        answer: PermissionDecision::Deny,
        by: ApprovalBy::Policy,
        reason: Some("servo ended before the user answered".to_owned()),
        keyed: Vec::new(),
    }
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
        let (closing, waiting, unstarted, asking, hosting) = {
            // What the log itself says is open names who was hosting, and what the
            // turn's repair has closed since only says what is left to close: a
            // command the turn's repair settled was still hosting when the process
            // died, and the sessions below it were still running.
            let logged = Settled {
                payloads: payloads(events).collect(),
            };
            let repaired: Vec<EventPayload> = recovery
                .repair
                .iter()
                .cloned()
                .map(EventPayload::from)
                .collect();
            let settled = Settled {
                payloads: payloads(events).chain(&repaired).collect(),
            };
            let mut closing = Vec::new();
            let mut waiting = false;
            let mut unstarted = false;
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
                            closing.push(CommittedPayload::CommandFinished {
                                invocation_id: invocation_id.clone(),
                                exit_code: 1,
                                duration_ms: 0,
                            });
                        }
                    }
                    EventPayload::ApprovalRequested {
                        approval_id,
                        call_id,
                        detail,
                    } if call_id == *shell_id && !settled.approval(approval_id) => {
                        waiting = true;
                        // Nothing refused and no status: it was asked ahead.
                        unstarted = detail.denials.is_empty() && detail.exit_code.is_none();
                        closing.push(CommittedPayload::ApprovalResolved {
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
                        closing.push(CommittedPayload::QuestionResolved {
                            question_id: question_id.clone(),
                            outcome: QuestionOutcome::Cancelled,
                        });
                    }
                    _ => {}
                }
            }
            (closing, waiting, unstarted, asking, hosting)
        };
        recovery.repair.extend(closing);

        // A verdict is about one group, and the record it came from names no
        // command: it is the newest command's, since each one is closed or
        // reconciled before the next begins.
        // Sessions below this one can only have been waited on by a command that
        // was hosting a plugin command, the same rule a model's call follows.
        let note: Cow<'static, str> = if unstarted {
            Cow::Borrowed(UNSTARTED_APPROVAL_NOTE)
        } else if waiting {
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
        recovery.repair.push(CommittedPayload::ShellFinished {
            shell_id: (*shell_id).clone(),
            msg_id: MsgId::from(format!("msg_{}", recovery.last_counter)),
            command: (*command).to_owned(),
            outcome: servo_agent_sdk::protocol::ExecOutcome::new(0, note.to_string())
                .with_exit_code(None)
                .with_signal(None)
                .with_timed_out(false)
                .with_interrupted(true)
                .with_output_path(None)
                .with_output_bytes(note.len() as u64)
                .with_output_lines(1)
                .with_binary(false),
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
        if let EventPayload::ModelResponse { blocks, .. } = &event.payload {
            calls.extend(blocks.iter().filter_map(|block| match block {
                servo_agent_sdk::AssistantBlock::ToolCall(call) => Some(call.call_id.clone()),
                _ => None,
            }));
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
        | EventPayload::OutsideMessage { msg_id, .. }
        | EventPayload::DeveloperMessage { msg_id, .. }
        | EventPayload::AgentReport { msg_id, .. }
        | EventPayload::HookContext { msg_id, .. }
        | EventPayload::AgentDirections { msg_id, .. }
        | EventPayload::ModelResponse { msg_id, .. } => msg_id.as_str(),
        EventPayload::TurnStarted { turn_id } | EventPayload::TurnFinished { turn_id, .. } => {
            turn_id.as_str()
        }
        EventPayload::ModelRequest { req_id, .. } => req_id.as_str(),
        EventPayload::ModelError { req_id, .. } | EventPayload::ModelRetry { req_id, .. } => {
            req_id.as_str()
        }
        EventPayload::ApprovalRequested { approval_id, .. } => approval_id.as_str(),
        EventPayload::PermissionRequested { permission_id, .. } => permission_id.as_str(),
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
mod tests;

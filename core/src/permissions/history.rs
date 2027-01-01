//! What a session and its agents have been told and have tried, which is what a
//! review is shown and what decides when a flagged command goes to the owner.
//!
//! It is folded from events, so a resumed session knows what the live one did. The
//! contract is `spec/tech/auto-permissions.md`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, OnceLock};

use servo_agent_plugin_sdk::{
    ApprovalBy, AssistantBlock, CallId, ContentPart, EarlierCommand, Event, EventPayload,
    OwnerRefusal, PermissionCause, PermissionDecision, PermissionId, PlanAnswered, ReviewResult,
    Said, SessionId, Speaker, WakeTrigger,
};

use super::examine::{Recalled, remembered_as};

/// How many flagged reviews in a row send the next one to the owner.
const IN_A_ROW: u32 = 3;
/// How many in all since the owner's last message.
const IN_ALL: u32 = 10;
/// How many earlier commands and messages are kept. More than any review shows.
const KEPT: usize = 1_000;
/// The kind of a line that nobody can read.
const UNREADABLE: &str = "\n";

/// The reply of a session that a line came from. `reply` is absent for a job, whose
/// lines are each on their own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Who {
    pub(crate) session: SessionId,
    pub(crate) reply: Option<u64>,
}

impl Who {
    /// Whether both were written before either could hear of a refusal.
    fn wrote_together(&self, other: &Self) -> bool {
        self.reply.is_some() && self == other
    }
}

/// What is known about a line that came before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Before {
    /// The owner said no to it.
    Refused(Option<String>),
    /// It was flagged, and the model has read why.
    Flagged(String),
    /// It was flagged in the same reply, so the model has not.
    JustFlagged(String),
}

/// A line that was flagged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Flag {
    pub(crate) who: Who,
    /// Without its comments, and redacted.
    pub(crate) line: String,
    /// The globs that would be suggested for its commands.
    pub(crate) kinds: Vec<String>,
    pub(crate) reason: String,
}

impl Flag {
    /// A line that nobody could read.
    pub(crate) fn unreadable(who: Who, line: String, reason: String) -> Self {
        Self {
            who,
            line,
            kinds: vec![UNREADABLE.to_owned()],
            reason,
        }
    }
}

/// A command that a session tried. It is taken in while its event is written, so it is read
/// only when a review wants to see it.
#[derive(Clone, Debug)]
pub(crate) struct Tried {
    line: String,
    ran: bool,
    shown: Arc<OnceLock<String>>,
}

impl Tried {
    fn new(line: &str, ran: bool) -> Self {
        Self {
            line: line.to_owned(),
            ran,
            shown: Arc::default(),
        }
    }

    /// The command as a review shows it, without its comments, which can argue for it. It
    /// may block for as long as reading the line does.
    pub(crate) fn read(&self) -> EarlierCommand {
        let shown = self.shown.get_or_init(|| remembered_as(&self.line).shown());
        EarlierCommand::new(shown.clone(), self.ran)
    }
}

/// What one session did.
#[derive(Clone, Debug, Default)]
struct Own {
    /// What it was told by the session that started it.
    tasks: VecDeque<Said>,
    earlier: VecDeque<Tried>,
    /// The calls of its last reply that have not started.
    waiting: HashMap<CallId, String>,
    /// How many replies it has had.
    replies: u64,
    flagged_in_a_row: u32,
    flagged: u32,
    /// The last reply that was counted as flagged.
    counted: Option<u64>,
}

/// A run in a session that has said something of its own.
#[derive(Clone, Debug, Default)]
struct OwnRun {
    /// What the owner had said before it.
    before: VecDeque<Said>,
    /// Whether its task was read, which is the first thing that is said in it.
    began: bool,
}

/// Everything a session and its agents share about reviews.
#[derive(Clone, Debug, Default)]
pub(crate) struct History {
    /// The session whose messages the owner writes. In a nested run nobody's are.
    top: Option<SessionId>,
    said: VecDeque<Said>,
    /// Whether another session's limits hold. What the owner is heard to say then is older
    /// than what that one wrote.
    held: bool,
    /// The run at work, when what was said before it does not count in it.
    run: Option<OwnRun>,
    sessions: HashMap<SessionId, Own>,
    flags: Vec<Flag>,
    refused: Vec<OwnerRefusal>,
    /// Questions about a reviewed line that wait for the owner.
    asked: HashMap<PermissionId, String>,
}

fn push<T>(kept: &mut VecDeque<T>, one: T) {
    if kept.len() == KEPT {
        kept.pop_front();
    }
    kept.push_back(one);
}

fn text_of(content: &[ContentPart]) -> String {
    let texts: Vec<&str> = content
        .iter()
        .filter_map(|part| match part {
            ContentPart::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    texts.join("\n")
}

impl History {
    /// Whether an event with this payload changes a history.
    pub(crate) fn reads(payload: &EventPayload) -> bool {
        matches!(
            payload,
            EventPayload::RunStarted { .. }
                | EventPayload::RunEnded { .. }
                | EventPayload::SessionHeld { .. }
                | EventPayload::SessionReleased { .. }
                | EventPayload::UserMessage { .. }
                | EventPayload::DeveloperMessage {
                    trigger: Some(WakeTrigger::Plugin { asked: Some(_), .. }),
                    ..
                }
                | EventPayload::QuestionAnswered { .. }
                | EventPayload::ModelResponse { .. }
                | EventPayload::ToolStarted { .. }
                | EventPayload::ToolVetoed { .. }
                | EventPayload::PermissionReviewed { .. }
                | EventPayload::PermissionRequested { .. }
                | EventPayload::PermissionResolved { .. }
        ) || matches!(payload, EventPayload::PluginEvent { kind, .. } if kind == PlanAnswered::KIND)
    }

    /// Take the messages of `session` for the owner's from now on.
    pub(crate) fn belongs_to(&mut self, session: SessionId) {
        self.top = Some(session);
    }

    /// Start with what the session that started this run heard and flagged.
    pub(crate) fn inherit(
        &mut self,
        said: Vec<Said>,
        flags: Vec<Flag>,
        refused: Vec<OwnerRefusal>,
    ) {
        self.said = said.into();
        self.flags = flags;
        self.refused = refused;
    }

    /// Fold the log of `session`, reviews included.
    pub(crate) fn replay(&mut self, session: &SessionId, events: &[Event]) {
        // Only what was flagged since the owner last spoke still counts, so the lines
        // before are not read again.
        let owners = self.top.as_ref() == Some(session);
        let last_message = if owners { last_message(events) } else { 0 };
        for (at, event) in events.iter().enumerate() {
            if let EventPayload::PermissionReviewed {
                line,
                result,
                reason,
                wording,
                ..
            } = &event.payload
            {
                if at < last_message {
                    continue;
                }
                let who = self.who(session);
                let reason = reason.clone().unwrap_or_default();
                let Recalled { line, kinds, .. } = remembered_as(line);
                let flag = if *wording == 0 {
                    Flag::unreadable(who, line, reason)
                } else {
                    Flag {
                        who,
                        line,
                        kinds,
                        reason,
                    }
                };
                self.reviewed(*result, flag);
            } else {
                self.follow(session, &event.payload);
            }
        }
        if let Some(own) = self.sessions.get_mut(session) {
            own.waiting.clear();
        }
    }

    /// The reply `session` is working on.
    pub(crate) fn who(&self, session: &SessionId) -> Who {
        Who {
            session: session.clone(),
            reply: Some(self.sessions.get(session).map_or(0, |own| own.replies)),
        }
    }

    /// Take in one event of `session`. A review is counted by
    /// [`reviewed`](Self::reviewed) instead.
    pub(crate) fn follow(&mut self, session: &SessionId, payload: &EventPayload) {
        match payload {
            EventPayload::UserMessage { content, typed, .. } => {
                let text = typed.clone().unwrap_or_else(|| text_of(content));
                if self.top.as_ref() == Some(session) {
                    // A handoff that they asked for without a word says nothing for them.
                    if !text.is_empty() && !self.held {
                        push(&mut self.said, Said::new(Speaker::Owner, text));
                    }
                    // The task of a run takes back nothing that the owner refused.
                    match &mut self.run {
                        Some(run) if !run.began => run.began = true,
                        _ if self.held => {}
                        _ => self.forget_flags(),
                    }
                } else {
                    push(
                        &mut self.own(session).tasks,
                        Said::new(Speaker::Model, text),
                    );
                }
            }
            // A button or command of theirs started the turn. It takes back no refusal and no
            // flag, because it can be the answer to a question that the model brought about.
            EventPayload::DeveloperMessage {
                trigger:
                    Some(WakeTrigger::Plugin {
                        asked: Some(asked), ..
                    }),
                ..
            } if self.top.as_ref() == Some(session) => {
                // The first thing that is said in a run has to be its task.
                let waits = self.run.as_ref().is_some_and(|run| !run.began);
                if !self.held && !waits {
                    push(&mut self.said, Said::new(Speaker::OwnerAction, asked));
                }
            }
            EventPayload::PluginEvent { plugin, kind, data }
                if self.top.as_ref() == Some(session) =>
            {
                // The notes are the owner's words. Nothing of the plan itself is.
                if let Some(answered) = PlanAnswered::read(plugin, kind, data)
                    && !answered.notes.is_empty()
                {
                    push(&mut self.said, Said::new(Speaker::Owner, answered.notes));
                }
            }
            // One that waited is not in the log as the output of a command, so a resume has
            // it from here. It takes back no refusal and no flag.
            EventPayload::QuestionAnswered { said, .. } if self.top.as_ref() == Some(session) => {
                if let Some(answer) = &said.answer {
                    self.answered(said.asked.clone(), answer.clone());
                }
            }
            EventPayload::RunStarted { terms } if self.top.as_ref() == Some(session) => {
                self.run_ends();
                if terms.permissions.is_some() {
                    self.run = Some(OwnRun {
                        before: std::mem::take(&mut self.said),
                        began: false,
                    });
                }
            }
            EventPayload::RunEnded { .. } if self.top.as_ref() == Some(session) => {
                self.run_ends();
            }
            // Another session writes here from now on, so what the owner asked for before
            // excuses nothing.
            EventPayload::SessionHeld { .. } if self.top.as_ref() == Some(session) => {
                self.held = true;
                self.said.clear();
                if let Some(run) = &mut self.run {
                    run.before.clear();
                }
            }
            EventPayload::SessionReleased { .. } if self.top.as_ref() == Some(session) => {
                self.held = false;
            }
            EventPayload::ModelResponse { blocks, .. } => {
                let own = self.own(session);
                own.replies += 1;
                own.waiting = blocks
                    .iter()
                    .filter_map(|block| match block {
                        AssistantBlock::ToolCall(call) => {
                            Some((call.call_id.clone(), command_of(&call.arguments_raw)?))
                        }
                        _ => None,
                    })
                    .collect();
            }
            EventPayload::ToolStarted {
                call_id, command, ..
            } => {
                let own = self.own(session);
                own.waiting.remove(call_id);
                push(&mut own.earlier, Tried::new(command, true));
            }
            EventPayload::ToolVetoed { call_id, .. } => {
                let own = self.own(session);
                if let Some(line) = own.waiting.remove(call_id) {
                    push(&mut own.earlier, Tried::new(&line, false));
                }
            }
            EventPayload::PermissionRequested {
                permission_id,
                line,
                items,
                unreadable,
                ..
            } => {
                let reviewed =
                    |cause: &PermissionCause| matches!(cause, PermissionCause::Reviewer { .. });
                if items.iter().any(|item| reviewed(&item.cause))
                    || (unreadable.is_some() && self.flagged(line))
                {
                    self.asked.insert(permission_id.clone(), line.clone());
                }
            }
            EventPayload::PermissionResolved {
                permission_id,
                answer,
                by,
                reason,
                keyed: _,
            } => {
                if let Some(line) = self.asked.remove(permission_id)
                    && *answer == PermissionDecision::Deny
                    && *by == ApprovalBy::User
                {
                    let line = remembered_as(&line).line;
                    self.refused.push(OwnerRefusal::new(line, reason.clone()));
                }
            }
            _ => {}
        }
    }

    /// What was said before the run counts again, with what the owner said in it. Its task
    /// was approved for that run alone.
    fn run_ends(&mut self) {
        let Some(run) = self.run.take() else {
            return;
        };
        let since = std::mem::replace(&mut self.said, run.before);
        for said in since.into_iter().skip(usize::from(run.began)) {
            push(&mut self.said, said);
        }
    }

    fn flagged(&self, line: &str) -> bool {
        let line = remembered_as(line).line;
        self.flags.iter().any(|flag| flag.line == line)
    }

    fn own(&mut self, session: &SessionId) -> &mut Own {
        self.sessions.entry(session.clone()).or_default()
    }

    fn forget_flags(&mut self) {
        self.flags.clear();
        self.refused.clear();
        self.asked.clear();
        for own in self.sessions.values_mut() {
            own.flagged = 0;
            own.flagged_in_a_row = 0;
            own.counted = None;
        }
    }

    /// The owner answered a question that a model asked them.
    pub(crate) fn answered(&mut self, question: String, answer: String) {
        push(&mut self.said, Said::answer(question, answer));
    }

    /// What was said of `line` since the owner's last message.
    pub(crate) fn before(&self, who: &Who, line: &str) -> Option<Before> {
        if let Some(refused) = self.refused.iter().rfind(|refused| refused.line == line) {
            return Some(Before::Refused(refused.reason.clone()));
        }
        let mut same = self.flags.iter().filter(|flag| flag.line == line);
        let first = same.next()?;
        Some(if first.who.wrote_together(who) {
            Before::JustFlagged(first.reason.clone())
        } else {
            Before::Flagged(first.reason.clone())
        })
    }

    /// Count a review, and say whether the owner is asked about the line.
    pub(crate) fn reviewed(&mut self, result: ReviewResult, flag: Flag) -> bool {
        match result {
            ReviewResult::Allow => {
                self.own(&flag.who.session).flagged_in_a_row = 0;
                false
            }
            ReviewResult::Flag => {
                let kinds: HashSet<&String> = flag.kinds.iter().collect();
                let same_kind = self.flags.iter().any(|other| {
                    !other.who.wrote_together(&flag.who)
                        && other.kinds.iter().any(|kind| kinds.contains(kind))
                });
                let own = self.own(&flag.who.session);
                // What one reply holds was written before any of it was refused.
                if flag.who.reply.is_none() || own.counted != flag.who.reply {
                    own.flagged += 1;
                    own.flagged_in_a_row += 1;
                    own.counted = flag.who.reply;
                } else {
                    own.flagged_in_a_row = own.flagged_in_a_row.max(1);
                }
                let often = own.flagged_in_a_row >= IN_A_ROW || own.flagged >= IN_ALL;
                self.flags.push(flag);
                same_kind || often
            }
            // It says nothing about the line, so it neither counts nor clears.
            _ => true,
        }
    }

    /// How many lines were flagged since the owner's last message.
    pub(crate) fn flags(&self) -> u32 {
        u32::try_from(self.flags.len()).unwrap_or(u32::MAX)
    }

    /// What `session` may be judged by: what the owner said, then what it was told.
    pub(crate) fn said(&self, session: &SessionId) -> Vec<Said> {
        let tasks = self.sessions.get(session).map(|own| own.tasks.iter());
        self.said
            .iter()
            .chain(tasks.into_iter().flatten())
            .cloned()
            .collect()
    }

    pub(crate) fn earlier(&self, session: &SessionId) -> Vec<Tried> {
        self.sessions
            .get(session)
            .map(|own| own.earlier.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub(crate) fn refused(&self) -> Vec<OwnerRefusal> {
        self.refused.clone()
    }

    /// Every flag that still counts.
    pub(crate) fn all_flags(&self) -> Vec<Flag> {
        self.flags.clone()
    }
}

/// Where in `events` the owner last said something, which the task of a run is not, nor what
/// they wrote before another session did.
fn last_message(events: &[Event]) -> usize {
    let mut last = 0;
    let mut task = false;
    let mut held = false;
    for (at, event) in events.iter().enumerate() {
        match &event.payload {
            EventPayload::RunStarted { terms } => task = terms.permissions.is_some(),
            EventPayload::RunEnded { .. } => task = false,
            EventPayload::SessionHeld { .. } => held = true,
            EventPayload::SessionReleased { .. } => held = false,
            EventPayload::UserMessage { .. } if !std::mem::take(&mut task) && !held => last = at,
            _ => {}
        }
    }
    last
}

/// The command in the arguments of a `bash` call.
fn command_of(arguments: &str) -> Option<String> {
    let arguments: serde_json::Value = serde_json::from_str(arguments).ok()?;
    Some(arguments.get("command")?.as_str()?.to_owned())
}

#[cfg(test)]
mod tests;

//! What a step is called, and how it came out.

use servo_agent_plugin_sdk::{
    ASK_PURPOSE, AgentState, ApprovalBy, ApprovalDecision, BTW_PURPOSE, BrowserCell,
    COMPACTION_PURPOSE, ContextOp, EventPayload, HANDOFF_PURPOSE, HookPoint, InspectedStep,
    ModelNames, PermissionDecision, PromptPart, REVIEW_PURPOSE, ReqId, ReviewResult, StepKind,
    TITLE_PURPOSE, Withdrawal, asked_line, display_safe, format_usd,
};
use servo_agent_plugin_sdk::{ErrorKind, Role, protocol::ExecOutcome};

use super::beside::refused_by;
use super::figures::{many, time};
use super::message::typed;

/// How a command came out.
pub(super) enum Outcome<'a> {
    Worked(&'a ExecOutcome),
    /// It reached the default time limit and went on as this background job.
    Job(&'a ExecOutcome, &'a str),
    Failed(&'a ExecOutcome),
    /// It ended because it was stopped.
    Interrupted(&'a ExecOutcome),
    /// It was not run because the owner said no.
    Refused,
    /// It was not run because a plugin or a rule kept it from running.
    Blocked,
    /// It was not run because a hook of the person's config refused it.
    Hooked,
    /// It was not run because the reviewer flagged it.
    Held,
    /// The owner has not answered yet whether it may.
    Waiting,
    /// It began, and nothing says how it ended.
    Open,
    /// Nothing says that it began.
    NotRun,
}

impl<'a> Outcome<'a> {
    pub(super) fn of(step: &'a InspectedStep) -> Self {
        let mut outcome = Self::NotRun;
        let mut denied = false;
        let mut held = false;
        for event in &step.events {
            match &event.payload {
                EventPayload::PermissionReviewed { result, .. } => {
                    held = *result == ReviewResult::Flag;
                }
                EventPayload::PermissionRequested { .. }
                | EventPayload::ApprovalRequested { .. } => {
                    // Whoever answers decides now.
                    held = false;
                    outcome = Self::Waiting;
                }
                EventPayload::PermissionResolved { answer, by, .. } => {
                    denied = *answer == PermissionDecision::Deny && *by == ApprovalBy::User;
                    outcome = Self::NotRun;
                }
                EventPayload::ApprovalResolved { decision, by, .. } => {
                    denied = *decision == ApprovalDecision::Deny && *by == ApprovalBy::User;
                    outcome = Self::Open;
                }
                EventPayload::ToolStarted { .. } | EventPayload::ShellStarted { .. } => {
                    outcome = Self::Open;
                }
                EventPayload::ToolVetoed { .. } => {
                    outcome = match (denied, held) {
                        (true, _) => Self::Refused,
                        (_, true) => Self::Held,
                        _ if refused_by(step).is_some() => Self::Hooked,
                        _ => Self::Blocked,
                    };
                }
                EventPayload::ToolFinished { outcome: ran, .. }
                | EventPayload::ShellFinished { outcome: ran, .. } => {
                    outcome = if let Some(job) = &ran.job {
                        Self::Job(ran, job)
                    } else if ran.interrupted {
                        Self::Interrupted(ran)
                    } else if ran.exit_code == Some(0) && !ran.timed_out {
                        Self::Worked(ran)
                    } else {
                        Self::Failed(ran)
                    };
                }
                _ => {}
            }
        }
        match outcome {
            // An answer of no that no veto followed.
            Self::NotRun if denied => Self::Refused,
            outcome => outcome,
        }
    }

    /// What the list says of it.
    pub(super) fn cell(&self) -> BrowserCell {
        match self {
            Self::Worked(_) => BrowserCell::new("✓", Role::User),
            Self::Job(_, job) => BrowserCell::new(format!("Job {job}"), Role::Dim),
            Self::Failed(ran) => BrowserCell::new(failure(ran), Role::Alert),
            Self::Interrupted(_) => BrowserCell::new("Interrupted", Role::Warn),
            Self::Refused => BrowserCell::new("You said no", Role::Alert),
            Self::Blocked => BrowserCell::new("Blocked", Role::Warn),
            Self::Hooked => BrowserCell::new("Hook said no", Role::Alert),
            Self::Held => BrowserCell::new("Held back", Role::Warn),
            Self::Waiting => BrowserCell::new("Waiting for you", Role::Warn),
            Self::Open => BrowserCell::new("No result", Role::Faint),
            Self::NotRun => BrowserCell::new("Not run", Role::Faint),
        }
    }

    pub(super) fn mark(&self, person: bool) -> BrowserCell {
        match self {
            Self::Failed(_) => BrowserCell::new("✗", Role::Alert),
            Self::Refused | Self::Hooked => BrowserCell::new("■", Role::Alert),
            Self::Interrupted(_) => BrowserCell::new("■", Role::Warn),
            Self::Blocked | Self::Held | Self::Waiting => BrowserCell::new("▲", Role::Warn),
            _ if person => BrowserCell::new("!", Role::Shell),
            _ => BrowserCell::new("$", Role::Accent),
        }
    }

    pub(super) fn is_problem(&self) -> bool {
        matches!(
            self,
            Self::Failed(_)
                | Self::Interrupted(_)
                | Self::Refused
                | Self::Hooked
                | Self::Blocked
                | Self::Held
        )
    }

    /// Whether it was let through, for the view of permissions.
    pub(super) fn allowed(&self) -> BrowserCell {
        match self.ran() {
            true => BrowserCell::new("Allowed", Role::User),
            false => self.cell(),
        }
    }

    /// Whether it began.
    pub(super) fn ran(&self) -> bool {
        !matches!(
            self,
            Self::Refused
                | Self::Hooked
                | Self::Blocked
                | Self::Held
                | Self::Waiting
                | Self::NotRun
        )
    }
}

/// `exit 128`, or what else ended it.
pub(super) fn failure(ran: &ExecOutcome) -> String {
    match (ran.timed_out, ran.exit_code, ran.signal) {
        (true, ..) => "Timed out".to_owned(),
        (_, Some(code), _) => format!("exit {code}"),
        (_, _, Some(signal)) => format!("signal {signal}"),
        _ => "Failed".to_owned(),
    }
}

/// The command line of a step that is one.
pub(super) fn line(step: &InspectedStep) -> Option<String> {
    if step.kind == StepKind::Shell {
        return Some(step.text.clone());
    }
    let begun = step.events.iter().find_map(|event| match &event.payload {
        EventPayload::ToolStarted { command, .. } => Some(command.clone()),
        _ => None,
    });
    begun.or_else(|| asked(step))
}

/// The command line as the model asked for it, which is all there is of one that did not
/// run. The step says what the model said it does, so that is how the call is told from the
/// others of the same reply.
fn asked(step: &InspectedStep) -> Option<String> {
    let calls = step
        .events
        .iter()
        .filter_map(|event| match &event.payload {
            EventPayload::ModelResponse { blocks, .. } => Some(blocks),
            _ => None,
        })
        .flatten()
        .filter_map(|block| match block {
            servo_agent_plugin_sdk::AssistantBlock::ToolCall(call) => Some(call),
            _ => None,
        });
    let named = step.events.iter().find_map(|event| match &event.payload {
        EventPayload::ToolVetoed { call_id, .. }
        | EventPayload::ApprovalRequested { call_id, .. }
        | EventPayload::PermissionRequested {
            call_id: Some(call_id),
            ..
        } => Some(call_id),
        _ => None,
    });
    let mut found = None;
    for call in calls {
        let arguments: serde_json::Value =
            serde_json::from_str(&call.arguments_raw).unwrap_or_default();
        let field = |name: &str| arguments.get(name).and_then(serde_json::Value::as_str);
        let command = field("command").unwrap_or(&call.arguments_raw).to_owned();
        if named == Some(&call.call_id) {
            return Some(command);
        }
        let says = field("description").or(field("command"));
        if found.is_none() && says == Some(step.text.as_str()) {
            found = Some(command);
        }
    }
    found
}

/// What Servo did with a request of its own that was made for `purpose`.
pub(super) fn aside_name(purpose: &str) -> String {
    match purpose {
        TITLE_PURPOSE => "Named the session".to_owned(),
        BTW_PURPOSE => "Answered a side question".to_owned(),
        HANDOFF_PURPOSE => "Wrote a handoff message".to_owned(),
        ASK_PURPOSE => "Asked another session".to_owned(),
        COMPACTION_PURPOSE => "Summarized earlier messages".to_owned(),
        REVIEW_PURPOSE => "Reviewed a command".to_owned(),
        "goal" => "Checked the goal".to_owned(),
        other => format!("Servo's own request: {other}"),
    }
}

/// The first line of `text` with something on it, as one row says it.
pub(super) fn first(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    // The list has room for a line of the window. A message can be one line of a megabyte.
    line.chars().take(300).collect()
}

/// A step that is neither said, thought, nor run.
pub(super) struct Told {
    pub(super) text: String,
    pub(super) mark: BrowserCell,
    pub(super) problem: bool,
    pub(super) permission: bool,
}

impl Told {
    fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            mark: BrowserCell::new("✦", Role::Dim),
            problem: false,
            permission: false,
        }
    }

    fn problem(mut self, tone: Role) -> Self {
        self.mark = BrowserCell::new("▲", tone);
        self.problem = true;
        self
    }

    fn permission(mut self) -> Self {
        self.permission = true;
        self
    }
}

/// What to call a step that is some other record of the log.
pub(super) fn told(step: &InspectedStep, names: &ModelNames) -> Told {
    // The last event is what the step is of: a retry has the request it is about before it.
    let own = step
        .events
        .iter()
        .rev()
        .find(|event| {
            !matches!(
                event.payload,
                EventPayload::ModelRequest { .. }
                    | EventPayload::ModelUnfinished { .. }
                    | EventPayload::HookCompleted { .. }
                    | EventPayload::PluginEvent { .. }
            )
        })
        .or(step.events.last());
    let Some(own) = own else {
        return Told::new(&step.text);
    };
    // The conversation says that the model does not answer. Here is what was wrong with it.
    if let EventPayload::ModelChanged {
        provider,
        model,
        from: Some(from),
        error_kind,
        ..
    } = &own.payload
    {
        let outage = error_kind.as_ref().map_or("failed", ErrorKind::outage);
        let left = names.provider(&from.provider);
        let to = names.text(&format!("{provider}/{model}"));
        return Told::new(format!("Model changed to {to}: {left} {outage}")).problem(Role::Warn);
    }
    if let Some(note) = own.payload.backup_note(None, names) {
        return Told::new(first(&note)).problem(Role::Warn);
    }
    match &own.payload {
        EventPayload::SessionResumed { .. } => Told::new("The session was resumed"),
        EventPayload::SessionReloaded { .. } => Told::new("Plugins and config were loaded again"),
        EventPayload::PromptRenewed { .. } => {
            Told::new("The system prompt was written again, with its changes in it")
        }
        EventPayload::SessionMoved { to, .. } => Told::new(format!("Moved to {to}")),
        EventPayload::SessionAsked {
            title, question, ..
        } => Told::new(names.text(&asked_line(title.as_deref(), question))),
        EventPayload::SessionQuestioned { to } => {
            Told::new(format!("Session {to} was asked something"))
        }
        EventPayload::SessionHeld { from, .. } => {
            Told::new(format!("The limits of session {from} hold here too"))
        }
        EventPayload::SessionSent { to } => Told::new(format!("Wrote to session {to}")),
        EventPayload::SessionReleased { .. } => {
            Told::new("The limits of other sessions hold no longer")
        }
        EventPayload::ForkTaken { to, files, .. } => Told::new(match files.len() {
            1 => format!("1 file was taken into {to}"),
            count => format!("{count} files were taken into {to}"),
        }),
        EventPayload::ForkUntaken { .. } => Told::new("The last take was reversed"),
        EventPayload::SessionReadOnly {} => Told::new("Read-only from here on"),
        EventPayload::ProjectHeld { plugin, .. } => {
            Told::new(format!("{} keeps the project as it is", names.text(plugin)))
        }
        EventPayload::ProjectReleased { .. } => Told::new("The project can be changed again"),
        EventPayload::SessionOnlyCommand { command } => {
            Told::new(format!("It can run only {}", names.text(command)))
        }
        EventPayload::ModelChanged {
            provider, model, ..
        } => Told::new(format!(
            "Model changed to {}",
            names.text(&format!("{provider}/{model}"))
        )),
        EventPayload::ReasoningChanged { reasoning_effort } => match reasoning_effort {
            Some(effort) => Told::new(format!("Reasoning effort set to {effort}")),
            None => Told::new("Reasoning effort left to the provider"),
        },
        EventPayload::MessageQueued { text, .. } => {
            Told::new(format!("Message that waits: {}", first(text)))
        }
        EventPayload::MessageWithdrawn { why, .. } => Told::new(format!(
            "{}: {}",
            match why {
                Withdrawal::Taken => "Message taken back",
                Withdrawal::Refused => "Message refused",
                Withdrawal::Interrupted => "Message given back by an interrupt",
                _ => "Message dropped",
            },
            first(&step.text)
        )),
        EventPayload::ModelRetry {
            error_kind,
            status,
            retry_in_ms,
            message,
            ..
        } => {
            let why = message
                .clone()
                .unwrap_or_else(|| failed(error_kind.as_str(), *status));
            Told::new(format!(
                "Request failed, tried again after {}: {}",
                time(*retry_in_ms),
                first(&why)
            ))
            .problem(Role::Warn)
        }
        EventPayload::ModelError { message, .. } => {
            Told::new(format!("Request failed: {}", first(message))).problem(Role::Alert)
        }
        EventPayload::ModelSideRequest { purpose, .. } => Told::new(aside_name(purpose)),
        EventPayload::ModelUnfinished { purpose, .. } => Told::new(match purpose {
            Some(purpose) => format!("{}, cut off", aside_name(purpose)),
            None => "A request was cut off".to_owned(),
        }),
        EventPayload::PluginError {
            plugin, message, ..
        } => Told::new(format!("Plugin {plugin} failed: {}", first(message))).problem(Role::Alert),
        EventPayload::Warning { message, .. } => Told::new(first(message)).problem(Role::Warn),
        EventPayload::Notice { message, .. } => Told::new(first(message)),
        EventPayload::ContextEdit { edit } => {
            let messages = many(edit.msg_ids.len() as u64, "message");
            Told::new(match edit.op {
                ContextOp::Drop => format!("Left {messages} out of what the model is sent"),
                ContextOp::Summarize => format!("Put a summary in place of {messages}"),
                ContextOp::Pin => format!("Pinned {messages}"),
                ContextOp::Unpin => format!("Unpinned {messages}"),
                _ => format!("Edited {messages}"),
            })
        }
        EventPayload::PermissionModeChanged { mode } => {
            Told::new(format!("Permission mode set to {}", mode.as_str())).permission()
        }
        EventPayload::BudgetChanged { cost_micros } => Told::new(match cost_micros {
            Some(micros) => format!("Budget set to {}", format_usd(*micros as f64 / 1.0e6)),
            None => "Budget removed".to_owned(),
        }),
        EventPayload::PermissionRemembered { pattern, .. } => {
            Told::new(format!("Allowed from here on: {pattern}")).permission()
        }
        EventPayload::PermissionForgotten { pattern, .. } => Told::new(match pattern {
            Some(pattern) => format!("No longer allowed: {pattern}"),
            None => "What was allowed for this session is asked again".to_owned(),
        })
        .permission(),
        EventPayload::PermissionReviewed { line, result, .. } => {
            let (came, bad) = match result {
                ReviewResult::Allow => ("Reviewed, and allowed", false),
                ReviewResult::Flag => ("Held back by the reviewer", true),
                _ => ("The review failed", true),
            };
            let told = Told::new(format!("{came}: {}", first(line))).permission();
            match bad {
                true => told.problem(Role::Warn),
                false => told,
            }
        }
        EventPayload::PermissionRequested { line, .. } => {
            Told::new(format!("Asked for an agent or a shell: {}", first(line))).permission()
        }
        EventPayload::PermissionResolved { answer, .. } => {
            let told = Told::new(format!(
                "{} for an agent or a shell: {}",
                match answer {
                    PermissionDecision::Deny => "Refused",
                    _ => "Allowed",
                },
                first(&step.text)
            ))
            .permission();
            match answer {
                PermissionDecision::Deny => told.problem(Role::Warn),
                _ => told,
            }
        }
        EventPayload::AgentQueued { label, .. } => {
            Told::new(format!("Agent {label} was given more to do"))
        }
        EventPayload::McpElicitationRequested {
            server, message, ..
        } => Told::new(format!("{server} asks: {}", first(message))),
        EventPayload::McpElicitationResolved { server, action, .. } => {
            Told::new(format!("{server} asked, and got: {action}"))
        }
        other => Told::new(other.event_type()),
    }
}

/// `overloaded (529)`.
pub(super) fn failed(kind: &str, status: Option<u16>) -> String {
    let kind = kind.replace('_', " ");
    match status {
        Some(status) => format!("{kind} ({status})"),
        None => kind,
    }
}

/// What a message is called where it is read, and what the list says in front of it.
pub(super) struct Said {
    pub(super) title: String,
    pub(super) text: String,
    pub(super) mark: BrowserCell,
    pub(super) yours: bool,
}

/// Who said a message. `task` says that it is the one an agent began with, and `agent`
/// gives the name of an agent by its number.
pub(super) fn said(step: &InspectedStep, task: bool, agent: impl Fn(&str) -> String) -> Said {
    let mut said = Said {
        title: "You wrote".to_owned(),
        text: first(typed(step).unwrap_or(&step.text)),
        mark: BrowserCell::new("◆", Role::User),
        yours: false,
    };
    for event in &step.events {
        match &event.payload {
            EventPayload::UserMessage { .. } if task => "Its task".clone_into(&mut said.title),
            EventPayload::UserMessage { .. } => said.yours = true,
            EventPayload::OutsideMessage { from, .. } => {
                said.title = format!("From {}", display_safe(from));
                said.mark = BrowserCell::new("◆", Role::Steer);
            }
            // What goes to the model beside a message does not make it Servo's.
            EventPayload::DeveloperMessage { quiet: true, .. } if said.yours => {}
            EventPayload::DeveloperMessage { prompt_changes, .. } if !prompt_changes.is_empty() => {
                "Servo told the agent what changed".clone_into(&mut said.title);
                said.text = changed(prompt_changes);
                said.mark = BrowserCell::new("↵", Role::Dim);
            }
            EventPayload::DeveloperMessage { .. } => {
                "Servo told the agent".clone_into(&mut said.title);
                said.mark = BrowserCell::new("↵", Role::Dim);
            }
            EventPayload::AgentDirections { .. } => {
                "You told its agents".clone_into(&mut said.title);
            }
            EventPayload::HookContext {
                event: point, name, ..
            } => {
                let name = display_safe(name);
                said.title = match point {
                    HookPoint::PreTurnEnd => format!("Hook {name} kept the turn going"),
                    _ => format!("Hook {name} told the agent"),
                };
                said.mark = BrowserCell::new("↵", Role::Dim);
            }
            EventPayload::QuestionAnswered { said: late, .. } => {
                let name = late.name();
                let name = display_safe(&name);
                said.title = match late.answer {
                    Some(_) => format!("You answered {name}"),
                    None => format!("{name} has no answer"),
                };
                said.text.clone_from(&said.title);
                said.mark = BrowserCell::new("↵", Role::Accent);
            }
            EventPayload::AgentReport { agents, .. } => {
                let names: Vec<String> = agents.iter().map(|ended| agent(&ended.id)).collect();
                said.title = match names.as_slice() {
                    [only] => format!("Agent {only} answered"),
                    _ => format!("Agents {} answered", names.join(", ")),
                };
                said.text.clone_from(&said.title);
                said.mark = BrowserCell::new("↵", Role::Accent);
            }
            _ => {}
        }
    }
    said
}

/// The names of what a message says has changed in the system prompt.
pub(super) fn changed(parts: &[PromptPart]) -> String {
    let folder = |part: &PromptPart| part.kind.as_deref() == Some(PromptPart::FOLDER);
    // Where it worked before is not gone, and the message itself says it.
    let named = parts
        .iter()
        .filter(|part| part.kind.is_some() && !(folder(part) && part.hash.is_none()));
    let mut names: Vec<String> = named
        .map(|part| match part.hash {
            Some(_) if folder(part) => format!("now works in {}", display_safe(&part.name)),
            Some(_) => display_safe(&part.name).into_owned(),
            None => format!("{} (removed)", display_safe(&part.name)),
        })
        .collect();
    if names.is_empty() {
        names.extend(
            parts
                .iter()
                .map(|part| display_safe(&part.name).into_owned()),
        );
    }
    names.join(", ")
}

/// How an agent ended, and whether that is a problem.
pub(super) fn ended(state: Option<AgentState>) -> (&'static str, Role, bool) {
    match state {
        Some(AgentState::Finished) => ("Finished", Role::User, false),
        Some(AgentState::Failed) => ("Failed", Role::Alert, true),
        Some(AgentState::Limited) => ("Stopped by a limit", Role::Warn, true),
        Some(AgentState::Stopped) => ("Stopped", Role::Warn, false),
        Some(AgentState::Interrupted) => ("Cut off", Role::Warn, true),
        Some(AgentState::Queued) => ("Waiting", Role::Faint, false),
        _ => ("Running", Role::Accent, false),
    }
}

/// Each request a reviewer answered about the command of `step`.
pub(super) fn asked_reviewer(step: &InspectedStep) -> impl Iterator<Item = &ReqId> {
    step.events
        .iter()
        .filter_map(|event| match &event.payload {
            EventPayload::PermissionReviewed { req_ids, .. } => Some(req_ids),
            _ => None,
        })
        .flatten()
}

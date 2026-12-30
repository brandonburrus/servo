//! Asking the configured handlers, in a session and outside one.
//!
//! In a session [`HookChain::observe`](super::HookChain::observe) asks them, records each in
//! the log, and remembers which are off. A command that no session runs, such as `servo
//! worktree rm`, has neither: [`run_handlers`] asks each once and hands back what failed.

use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use servo_agent_sdk::{
    ConfiguredHook, Confinement, HandlerCtx, HookOutcome, HookPayload, HookPoint, RegisteredHook,
};

use super::text::HookText;
use super::{Verdict, can_block, can_stop, ordered, panic_message};
use crate::RedactionBoundary;

/// What the handlers of a point answered outside a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandlersRun {
    pub verdict: Verdict,
    /// The handlers that failed. A handler that fails decides nothing.
    pub faults: Vec<HandlerFault>,
}

/// A configured handler that gave no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandlerFault {
    /// `<type>#<index>`, as a session's log names the handler.
    pub handler: String,
    /// What went wrong, scrubbed of secrets.
    pub message: String,
}

/// Ask the configured handlers at the payload's point where no session is open, in
/// configuration order, until one of them ends the point.
///
/// `timeouts` holds the `hook_timeout_s` of each plugin, which caps its handlers. Dropping
/// the future ends the handler that runs. `confinement` is what the programs of a project
/// run in, and without it they do not run.
pub async fn run_handlers(
    registered: &[RegisteredHook],
    timeouts: &BTreeMap<String, Duration>,
    mut payload: HookPayload,
    cwd: &Path,
    redaction: &RedactionBoundary,
    confinement: Option<Confinement>,
) -> HandlersRun {
    let boundary = redaction.clone();
    let ctx = HandlerCtx::new(cwd)
        .with_redactor(Arc::new(move |text: &str| boundary.redact_text(text)))
        .with_confinement(confinement);
    if payload.cwd.is_none() {
        payload.cwd = Some(cwd.to_string_lossy().into_owned());
    }
    let mut faults = Vec::new();
    for entry in ordered(registered)
        .remove(&payload.point)
        .unwrap_or_default()
    {
        let Some(hook) = entry.hook.configured_hook() else {
            continue;
        };
        let timeout = allowed(&*hook, &entry.plugin, timeouts);
        match ask(&*hook, payload.clone(), &ctx, timeout).await {
            Ok(Answer {
                verdict: Verdict::Continue,
                ..
            }) => {}
            Ok(Answer { verdict, .. }) => return HandlersRun { verdict, faults },
            Err(fault) => faults.push(HandlerFault {
                handler: hook.handler_id(),
                message: ctx.redact(&fault.message),
            }),
        }
    }
    HandlersRun {
        verdict: Verdict::Continue,
        faults,
    }
}

/// How long `hook` may run: what it asks for, up to the cap of its plugin.
pub(super) fn allowed(
    hook: &dyn ConfiguredHook,
    plugin: &str,
    timeouts: &BTreeMap<String, Duration>,
) -> Duration {
    let own = hook.timeout();
    timeouts.get(plugin).map_or(own, |cap| own.min(*cap))
}

/// What one handler answered.
pub(super) struct Answer {
    /// The outcome as `hook.completed` names it.
    pub(super) label: &'static str,
    /// The outcome as the trace names it.
    pub(super) span: &'static str,
    pub(super) verdict: Verdict,
    /// What the model is to read, at a point where a handler can say something to it. For
    /// a block of the end of a turn, that is its reason.
    pub(super) context: Option<HookText>,
}

/// Why one handler gave no answer that counts.
pub(super) struct Fault {
    /// The outcome as `hook.completed` names it.
    pub(super) label: &'static str,
    pub(super) message: String,
    /// Whether the handler is not to be asked again before a reload.
    pub(super) turns_off: bool,
}

/// Ask one handler, and check that the point can carry its answer.
pub(super) async fn ask(
    hook: &dyn ConfiguredHook,
    payload: HookPayload,
    ctx: &HandlerCtx,
    timeout: Duration,
) -> Result<Answer, Fault> {
    let point = payload.point;
    let fault = |label, message, turns_off| Fault {
        label,
        message,
        turns_off,
    };
    let called = AssertUnwindSafe(hook.call(payload, ctx)).catch_unwind();
    let outcome = match tokio::time::timeout(timeout, called).await {
        Ok(Ok(Ok(outcome))) => scrubbed(outcome, ctx),
        Ok(Ok(Err(error))) => {
            return Err(fault("error", format!("the hook raised: {error}"), false));
        }
        Ok(Err(panic)) => {
            let message = format!("the hook panicked: {}", panic_message(&*panic));
            return Err(fault("error", message, true));
        }
        Err(_) => {
            let message = format!("the hook did not answer within {}s", timeout.as_secs_f64());
            return Err(fault("timeout", message, true));
        }
    };
    let plugin = hook.handler_id();
    let mut context = None;
    let (label, span, verdict) = match outcome {
        HookOutcome::Continue => ("continued", "continue", Verdict::Continue),
        HookOutcome::Stop { reason } if can_stop(point) => (
            "stopped",
            "stop",
            Verdict::Stop {
                plugin,
                reason,
                kind: None,
                hint: None,
            },
        ),
        HookOutcome::Deny { reason }
            if matches!(
                point,
                HookPoint::ToolBefore | HookPoint::PermissionRequest | HookPoint::McpElicitation
            ) =>
        {
            ("denied", "deny", Verdict::Deny { plugin, reason })
        }
        HookOutcome::Allow { reason } if point == HookPoint::PermissionRequest => {
            ("allowed", "allow", Verdict::Allow { plugin, reason })
        }
        HookOutcome::Ask { reason }
            if matches!(
                point,
                HookPoint::PermissionRequest | HookPoint::McpElicitation
            ) =>
        {
            ("asked", "ask", Verdict::Ask { plugin, reason })
        }
        HookOutcome::Block { reason } if can_block(point) => {
            if point == HookPoint::PreTurnEnd {
                let why = match reason.trim() {
                    "" => "The hook gave no reason.",
                    why => why,
                };
                context = HookText::new(point, hook, why);
            }
            ("denied", "block", Verdict::Block { plugin, reason })
        }
        HookOutcome::Context { text } => {
            if takes_context(point) {
                context = HookText::new(point, hook, &text);
            }
            ("continued", "continue", Verdict::Continue)
        }
        other => {
            let message = format!("{other:?} is not an answer at {point}");
            return Err(fault("error", message, false));
        }
    };
    Ok(Answer {
        label,
        span,
        verdict,
        context,
    })
}

/// Whether the model reads what a handler at `point` gives it.
fn takes_context(point: HookPoint) -> bool {
    matches!(
        point,
        HookPoint::SessionStart | HookPoint::UserMessage | HookPoint::ToolAfter
    )
}

/// `outcome` with its reason or text as anybody may be told it. That is logged, shown, sent
/// to other processes, and read by the model, so it is scrubbed before it is one.
fn scrubbed(mut outcome: HookOutcome, ctx: &HandlerCtx) -> HookOutcome {
    if let HookOutcome::Stop { reason }
    | HookOutcome::Deny { reason }
    | HookOutcome::Allow { reason }
    | HookOutcome::Ask { reason }
    | HookOutcome::Block { reason }
    | HookOutcome::Context { text: reason } = &mut outcome
    {
        *reason = ctx.redact(reason);
    }
    outcome
}

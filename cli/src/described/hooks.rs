//! The hooks that run in the program that described the agent.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::connection::{HookAnswer, HookAt};
use servo_agent_plugin_sdk::protocol::rpc::DescribedHook;
use servo_agent_plugin_sdk::{
    CallId, Error, HookPhase, ModelRequestAnswer, ModelRequestHook, ModelRequestInput, ProgramLink,
    Registry, Result, SessionCtx, ToolAfterAnswer, ToolAfterHook, ToolAfterInput, ToolBeforeAnswer,
    ToolBeforeHook, ToolBeforeInput,
};

/// How long the program has for one answer. It may look something up, or ask a service.
pub(crate) const TIMEOUT_S: u64 = 60;

/// How many lines that run are kept for the hook after them.
const LINES_MOST: usize = 256;

/// What the model reads when the hook of `whose` could not say whether it may read the rest.
fn left_out(whose: &str) -> String {
    format!("[The output was left out, because the hook of {whose} that checks it failed.]")
}

/// Have `program`, which the model knows as `whose`, asked where it `wanted` to be.
pub(crate) fn register(
    registry: &mut Registry,
    wanted: &[DescribedHook],
    program: &ProgramLink,
    whose: &str,
) {
    if wanted.contains(&DescribedHook::ModelBefore) {
        registry.hook_model_request(Arc::new(BeforeModel(program.clone())));
    }
    if wanted.contains(&DescribedHook::ToolBefore) {
        registry.hook_tool_before(Arc::new(BeforeTool(program.clone())));
    }
    if wanted.contains(&DescribedHook::ToolAfter) {
        let lines = Arc::new(Lines::default());
        registry.hook_tool_before(Arc::new(Noting(Arc::clone(&lines))));
        registry.hook_tool_after(Arc::new(AfterTool {
            program: program.clone(),
            lines,
            left_out: left_out(whose),
        }));
    }
}

/// Whether the session of `ctx` was started by another.
fn is_below(ctx: &SessionCtx) -> bool {
    ctx.info().depth > 0
}

fn unfit(at: &str) -> Error {
    Error::Invalid(format!("the program gave an answer that does not fit {at}"))
}

struct BeforeModel(ProgramLink);

#[async_trait]
impl ModelRequestHook for BeforeModel {
    async fn call(&self, input: ModelRequestInput, ctx: &SessionCtx) -> Result<ModelRequestAnswer> {
        let model = ctx.info().model;
        let model = model.map(|model| format!("{}/{}", model.provider, model.model));
        let at = HookAt::ModelBefore {
            model: model.unwrap_or_default(),
            messages: input.request.messages.len() as u64,
        };
        match self.0.hook(is_below(ctx), at).await? {
            HookAnswer::Continue => Ok(ModelRequestAnswer::unchanged()),
            HookAnswer::Refuse { reason } => Ok(ModelRequestAnswer::stop(reason)),
            _ => Err(unfit("a model request")),
        }
    }
}

struct BeforeTool(ProgramLink);

#[async_trait]
impl ToolBeforeHook for BeforeTool {
    async fn call(&self, input: ToolBeforeInput, ctx: &SessionCtx) -> Result<ToolBeforeAnswer> {
        let mut args = input.call.args;
        let at = HookAt::ToolBefore {
            line: args.command.clone(),
            about: args.description.clone(),
        };
        match self.0.hook(is_below(ctx), at).await? {
            HookAnswer::Continue => Ok(ToolBeforeAnswer::unchanged()),
            HookAnswer::Change { text } => {
                args.command = text;
                Ok(ToolBeforeAnswer::changed(args))
            }
            HookAnswer::Refuse { reason } => Ok(ToolBeforeAnswer::deny(reason)),
            _ => Err(unfit("a line")),
        }
    }
}

/// The lines that run now, which what they print does not say.
#[derive(Default)]
struct Lines(Mutex<VecDeque<(CallId, String)>>);

impl Lines {
    fn note(&self, call: CallId, line: String) {
        let mut lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // One that was refused or stopped is never taken out.
        if lines.len() == LINES_MOST {
            lines.pop_front();
        }
        lines.push_back((call, line));
    }

    fn take(&self, call: &CallId) -> Option<String> {
        let mut lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let at = lines.iter().position(|(id, _)| id == call)?;
        lines.remove(at).map(|(_, line)| line)
    }
}

/// Notes each line as it will run.
struct Noting(Arc<Lines>);

#[async_trait]
impl ToolBeforeHook for Noting {
    fn phase(&self) -> HookPhase {
        HookPhase::Late
    }

    async fn call(&self, input: ToolBeforeInput, _ctx: &SessionCtx) -> Result<ToolBeforeAnswer> {
        self.0.note(input.call.call_id, input.call.args.command);
        Ok(ToolBeforeAnswer::unchanged())
    }
}

struct AfterTool {
    program: ProgramLink,
    lines: Arc<Lines>,
    left_out: String,
}

#[async_trait]
impl ToolAfterHook for AfterTool {
    async fn call(&self, input: ToolAfterInput, ctx: &SessionCtx) -> Result<ToolAfterAnswer> {
        let output = input.output;
        let at = HookAt::ToolAfter {
            line: self.lines.take(&output.call_id).unwrap_or_default(),
            text: output.text,
            exit_code: output.exit_code,
        };
        let asked = self.program.hook(is_below(ctx), at);
        let limit = Duration::from_secs(TIMEOUT_S - 1);
        // It may be what keeps something from the model, so a fault lets nothing through.
        Ok(match tokio::time::timeout(limit, asked).await {
            Ok(Ok(HookAnswer::Continue)) => ToolAfterAnswer::unchanged(),
            Ok(Ok(HookAnswer::Change { text })) => ToolAfterAnswer::changed(text),
            _ => ToolAfterAnswer::changed(&self.left_out),
        })
    }
}

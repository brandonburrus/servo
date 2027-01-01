//! `servo run`: one task, no frontend, exit codes as the spec defines them.
//!
//! The session is opened, placed and closed by the session manager, the one path
//! every surface opens through. What is a command line's alone is here: its
//! flags, its stream, its lines, and its exit code.

use std::future::Future;
use std::io::{IsTerminal as _, Read, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use servo_agent_core::{Attachment, AttachmentError, MAX_ATTACHMENT_BYTES, ReasoningProfile};
use servo_agent_core::{HandedBackground, LockedDir, ProjectConfigPolicy, SinkError, StoreError};
use servo_agent_core::{Inherited, LastReply, ProjectContent, RunTrust, TuiConfig};
use servo_agent_plugin_sdk::protocol::{AnswerError, AnswerResult, WorkflowState};
use servo_agent_plugin_sdk::signals::SignalWatcher;
use servo_agent_plugin_sdk::{
    AgentWorkspace, BackgroundProcesses, BackgroundWakeEvent, CommandLevel, grouped, joined,
};
use servo_agent_plugin_sdk::{ChildSpec, CreateOpts, Input, OpenOptions, SessionHandle, SessionId};
use servo_agent_plugin_sdk::{
    EndReason, Error, PermissionMode, TurnOutcome, TurnReason, WorktreeChoice,
};
use servo_agent_plugin_sdk::{HostContext, RunWorkflow, WorkflowOutlook};
use servo_agent_plugin_sdk::{Reaped, SessionSource, SessionSurfaces as _, Warning};
use servo_agent_plugin_sdk::{ReasoningEffort, SpendLimits, StopKind, StoppedBy};
use servo_agent_plugin_workflows::Ready;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_util::sync::CancellationToken;

use crate::answer::{AnswerSchema, SchemaSource};
use crate::app::{self, Given};
use crate::args::{Access, Fail, Resume, RunArgs, Task};
use crate::assemble::{self, First, OpenError, StartPermissions};
use crate::manager::{Manager, Unopened};
use crate::plugins;
use crate::relay::RelaySink;
use crate::sessions;
use crate::sink::{Mode, StreamSink};
use crate::style;
use crate::table::printable_json;
use crate::verbs::{Load, Owner, Verb};
use crate::waits::Waits;

mod detached;

/// The level a run shows: the flag when it was given, and `tui.bash_verbosity` when it
/// was not.
///
/// The flag's own default is not a third answer. `--bash-verbosity description` and no
/// flag at all are different requests, and only the first of them outranks the
/// setting the terminal surface reads from the same file.
fn command_level(flag: Option<CommandLevel>, tui: &TuiConfig) -> CommandLevel {
    flag.unwrap_or(tui.shown.commands)
}

/// What a run leaves for its caller to delete, once nothing holds it any more.
#[derive(Debug, Default)]
pub(crate) struct Left {
    /// The session of a run that was not to be saved, with what its config was read under.
    pub(crate) unsaved: Option<(SessionId, Given)>,
    /// The copy `--fork` made, until the run has opened it.
    pub(crate) fork: Option<SessionId>,
}

/// Run one task and return the exit code it earned.
pub(crate) async fn run(
    args: RunArgs,
    access: Access,
    verb: &Verb,
    mut given: Given,
    left: &mut Left,
) -> Result<u8, Fail> {
    if args.detach {
        return detached::run(args, access, verb, given, left).await;
    }
    let RunArgs {
        task,
        json,
        no_stream,
        quiet,
        commands,
        agent,
        workflow,
        sets_up,
        inputs,
        model,
        effort,
        resume,
        approve,
        permissions,
        on_ask,
        worktree,
        attach,
        from,
        output_schema,
        limits,
        max_time,
        no_session,
        name,
        detach: _,
        base,
        fork,
        read_only,
        simple,
        trust,
        // Settings of this run, which `given` has.
        plugins: _,
        allow: _,
        deny: _,
    } = args;
    // Before the store is touched: a run that may not start leaves nothing behind.
    let permissions = StartPermissions {
        mode: permissions,
        on_ask,
        nested: access == Access::AgentBash,
        parent: caller_permissions(access, permissions, |name| std::env::var_os(name))?,
    };
    // `--no-stream` is one request knob, so it travels as one: in `params`, where
    // the encoder reads it and where the record of what was sent keeps it.
    let mut params = serde_json::Map::new();
    if no_stream {
        params.insert("stream".to_owned(), serde_json::Value::Bool(false));
    }

    // The store, the lock and what a killed servo left running come first, and
    // the task is read only after them: a `-` task waits for stdin to close, which
    // can take as long as whatever is writing to it, and the command a killed
    // servo left running must not keep writing to the workspace for that whole
    // wait. A task that is empty or cannot be read fails the run, so reading it
    // after the command is settled is also what leaves that command settled when
    // the task itself ends the run.
    let resume = match resume {
        Some(target) if fork => Some(forked(&target, left, &given)?),
        resume => resume,
    };
    let mut opening = match assemble::opening_without_blocking(resume.clone(), None).await {
        Ok(opening) => opening,
        Err(OpenError::Locked(held)) => {
            return Err(match &resume {
                Some(resume) => sessions::resuming::refused(resume, held, access),
                None => held,
            });
        }
        Err(error) => return Err(error.into_fail()),
    };
    // The newest session may be one the store could not read, and continuing an
    // older conversation without a word would look like the newest one resumed.
    // What the reconciliation could not settle is a command that may still be
    // writing to this workspace.
    for warning in opening.skipped.drain(..).chain(opening.recovery.drain(..)) {
        warn(&warning);
    }
    let resuming = opening.locked.is_some();
    let stored = opening.locked.as_ref().and_then(LockedDir::cwd);
    let stored = stored.as_deref().map(Path::new);
    noted(simple, trust, stored, &mut given)?;
    let policy = verb.needs.policy()?;
    let workflow = match &workflow {
        Some(name) => {
            let inputs = (!sets_up).then_some(inputs.as_slice());
            Some(ready(name, inputs, policy, &given).await?)
        }
        None => None,
    };
    let task = workflow.is_none().then_some(task);
    let (task, schema) = task_and_schema(task, output_schema.as_ref())?;
    // Read and checked before a session is made for them, like the task: a file
    // that cannot be sent ends the run with nothing stored under its name.
    let attachments = read_attachments(&attach)?;
    let mut chosen = Chosen {
        model,
        effort,
        worktree,
        limits,
        read_only,
    };
    let run_as = chosen.defined(agent.as_deref(), stored, policy, &given, resuming, access)?;
    let Chosen {
        model,
        effort,
        worktree,
        ..
    } = chosen;

    // What the session says waits in the relay until there is a writer, which
    // its own config styles.
    let relay = Arc::new(RelaySink::default());
    let mut open = OpenOptions::headless()
        .with_params(params)
        .with_limits(limits)
        .with_attachments(attachments.clone())
        .with_forward(relay.clone());
    if let Some(effort) = effort {
        open = open.with_effort(effort);
    }
    if let Some(schema) = &schema {
        open = open.with_output_schema(schema.schema().clone());
    }
    if let Some(policy) = approve {
        open = open.with_approval(policy);
    }
    let manager = Manager::new(policy, given.clone())
        .placing_at_once()
        .starting_with(First {
            permissions,
            read_only,
            name,
            base,
            run_as: run_as.map(Arc::new),
            source: Some(SessionSource::Run),
            ..First::default()
        });
    let opened = if resuming {
        // A resumed session keeps its workspace, and its model unless `-m` asks
        // for another.
        manager.resume_in(opening, model, open, Some(warn)).await
    } else {
        let mut opts = CreateOpts::none().with_open(open);
        opts.worktree = worktree_choice(worktree, access);
        opts.model = model;
        opts.unsaved = no_session;
        manager.create_in(Some(opening), opts).await
    }
    .map_err(Unopened::into_fail)?;
    let session = opened.session;
    left.unsaved = no_session.then(|| (session.id(), given));
    left.fork = None;
    let (hint, tui) = manager
        .style(&session)
        .expect("the manager just opened this session");
    style::adopt(&tui.theme);
    let _waits = Waits::say(manager.statuses(&session).unwrap_or_default());

    let mode = if json {
        Mode::Jsonl
    } else {
        Mode::Human {
            quiet,
            commands: command_level(commands, &tui),
        }
    };
    // An answer that has to be checked is not drawn before it has been.
    let stream = !no_stream && schema.is_none();
    let sink = StreamSink::of_run(mode, stream, hint.into(), &tui, schema.is_none())
        .whole_replies(schema.is_some());
    let sink = Arc::new(sink);
    if !quiet {
        for line in &opened.notes {
            style::say(style::stderr(line));
        }
    }
    for warning in &opened.warnings {
        warn(warning);
    }
    for warning in &opened.shadowed {
        style::say(style::stderr(format_args!("servo: {}", warning.message)));
    }
    relay.install(sink.clone());

    // Only a signal stops the writing of the answer. The time limit cancels the run alone.
    let signalled = CancellationToken::new();
    let cancel = signalled.child_token();
    watch_interrupt(signalled.clone());

    // A background job armed with `wake` can wake this headless run into a
    // developer turn too, and so can an agent's answer. The run takes both listeners
    // over from the session, so each is heard only between the turns the run is
    // printing, and none after a turn that ends the run. They are installed before the
    // first turn so what settles while it runs is already heard. The guard clears the
    // wakes on every exit from this function, including a panic.
    let (heard, mut hears) = tokio::sync::mpsc::unbounded_channel();
    let background = manager.background(&session);
    let _wake_listener = background
        .as_ref()
        .map(|background| WakeListenerGuard(Arc::clone(background)));
    if let Some(background) = &background {
        let answers = heard.clone();
        background.set_answer_listener(move || {
            let _ = answers.send(Heard::Answer);
        });
        background.set_wake_listener(Some(Arc::new(move |event| {
            let _ = heard.send(Heard::Wake(event));
        })));
    }

    let conversation = Conversation {
        manager: &manager,
        session: &session,
        sink: &sink,
        cancel: &cancel,
        draws: !json && schema.is_none(),
        saved: !no_session,
    };
    let waiting = || background.is_some() && !session.standing().finished;
    let clock = max_time
        .as_ref()
        .map(|limit| Clock::start(limit.after, cancel.clone()));
    let task = task.map(|task| {
        Input::new(task)
            .with_attachments(attachments)
            .with_from(from)
    });
    let begun = match &workflow {
        Some(workflow) if sets_up => {
            let done = workflow.set_up(session.as_ref(), &cancel).await;
            done.map(style::say)
        }
        Some(workflow) => workflow.start(Arc::clone(&session) as _).await,
        None => Ok(()),
    };
    let mut finished = match begun {
        Ok(()) if sets_up => Finished {
            code: 0,
            reason: EndReason::Completed,
            named: false,
        },
        Ok(()) => conversation.hold(task, &mut hears, waiting).await,
        Err(error) => conversation.failed(Some(error)),
    };
    if finished.code == 0
        && let Some((code, line)) = workflow.as_ref().and_then(|_| unfinished(session.as_ref()))
    {
        finished.code = code;
        style::say(line);
    }
    let expired = clock.is_some_and(Clock::stop);
    // A run that was done when the time came up keeps what it earned.
    if let Some(limit) = &max_time
        && expired
        && (finished.code == INTERRUPTED || waiting())
    {
        finished.code = LIMITED;
        finished.reason = EndReason::Interrupted;
        for line in time_lines(&limit.typed, !no_session) {
            style::say(line);
        }
    }
    let result = match &schema {
        Some(schema) if finished.code == 0 => {
            let reply = manager.last_reply(&session);
            let result = checked(schema, &reply, sink.cut_short());
            for line in misfit_lines(&result, json) {
                style::say(line);
            }
            if !result.valid {
                finished.code = MISFIT;
                Some(result)
            } else if json {
                Some(result)
            } else {
                // Progress goes to stderr, and may still be on its way there.
                sink.settle();
                let write = move || write_answer(&mut std::io::stdout().lock(), &reply.text);
                match unless_cancelled(write, &signalled).await {
                    Some(written) => {
                        finished.code = delivered(written.map_err(|error| error.to_string()));
                        Some(result)
                    }
                    None => {
                        finished = Finished {
                            code: 3,
                            reason: EndReason::Interrupted,
                            named: false,
                        };
                        None
                    }
                }
            }
        }
        Some(_) if finished.code == 1 && sink.schema_refused() => {
            style::say(style::hint(
                "the endpoint did not take the --output-schema; leave out what it names, \
                     or choose another model with -m",
            ));
            finished.code = 2;
            None
        }
        _ => None,
    };
    if let Some(background) = &background {
        background.set_wake_listener(None);
    }
    for line in refused_lines(&sink.refused()) {
        style::say(line);
    }
    for agent in session.agents().await.unwrap_or_default() {
        if agent.state.is_live() && !agent.id.contains('.') {
            style::say(style::stderr(format_args!(
                "servo: agent {} ({}) was still working and is stopped",
                agent.id, agent.label
            )));
        }
    }
    // The session is over either way, so `session.end` hooks run on both paths: a
    // plugin that wrote a file at `session.start` cleans it up here, and only the
    // reason tells it why. Closing shuts the children down first and then stops
    // the commands the session hosts before it lets go of the writer; one that
    // would not stop is this run's record being short too. `end` writes as well,
    // so a sink that took everything until now can still fail here, and the exit
    // code is the last place a run can say its record is short.
    let answered = json && result.as_ref().is_some_and(|result| result.valid);
    let (stopping, log_failure) = manager.end(&session, finished.reason, result).await;
    if answered {
        finished.code = delivered(sink.delivered());
    } else if finished.code == 0
        && let Some(why) = sink.unwritten()
    {
        finished.code = delivered(Err(why));
    }
    // After the answer and the teardown, so the fetch never holds up a turn.
    manager.settle_refreshes().await;
    Ok(report_teardown_failure(
        log_failure.as_ref(),
        stopping.as_ref(),
        finished.named && log_failure.is_some(),
        finished.code,
    ))
}

/// The workflow `name`, checked before there is a session for it. Without `inputs` only its
/// `setup` is to run.
async fn ready(
    name: &str,
    inputs: Option<&[String]>,
    policy: ProjectConfigPolicy,
    given: &Given,
) -> Result<Ready, Fail> {
    let (host, cwd) = workflow_host(None, policy, given)?;
    let ready = match inputs {
        Some(inputs) => Ready::new(&host, &cwd, name, inputs).await,
        None => Ready::to_set_up(&host, name).await,
    };
    ready.map_err(|error| unready(name, &error))
}

fn unready(name: &str, error: &servo_agent_plugin_sdk::Error) -> Fail {
    Fail::new(
        error.message(),
        format!("servo workflow show {name} has its inputs, and servo workflow ls lists all"),
    )
}

/// What finds the workflows for a session in `cwd`, and that folder.
fn workflow_host(
    cwd: Option<&Path>,
    policy: ProjectConfigPolicy,
    given: &Given,
) -> Result<(HostContext, PathBuf), Fail> {
    let (sources, setup, plugins) = app::load_at(cwd, policy, Load::Listing, given)?;
    app::require_plugin(&plugins, Some(WORKFLOWS))?;
    let host = app::host_context(&sources);
    let support = crate::workflows::support(&setup.plugins, &host, &sources);
    Ok((host.with_extension(support), sources.cwd))
}

/// The workflow that the run of an automation in `cwd` begins with, checked before there is a
/// session for it, and what is known of it.
pub(crate) async fn begins_with(
    run: &RunWorkflow,
    cwd: &Path,
    policy: ProjectConfigPolicy,
    given: &Given,
) -> Result<(Ready, WorkflowOutlook), Fail> {
    let (host, cwd) = workflow_host(Some(cwd), policy, given)?;
    let ready = Ready::of_run(&host, &cwd, run).await;
    ready.map_err(|error| unready(&run.name, &error))
}

/// The exit code of a workflow that has not finished, and what to say about it.
fn unfinished(session: &dyn SessionHandle) -> Option<(u8, String)> {
    let (state, reason) = servo_agent_plugin_workflows::stands(session)?;
    let code = match state {
        WorkflowState::Finished => return None,
        WorkflowState::Limited => LIMITED,
        _ => 1,
    };
    let reason = reason.map_or_else(String::new, |reason| format!(": {reason}"));
    let line = format_args!("servo: the workflow is {state}{reason}").to_string();
    Some((code, style::stderr(line)))
}

/// The copy of the session `target` names that a `--fork` goes on in. It is `left` until the
/// run has opened it.
fn forked(target: &Resume, left: &mut Left, given: &Given) -> Result<Resume, Fail> {
    let named = match target {
        Resume::Latest => None,
        Resume::Id(id) => Some(id.as_str()),
    };
    let copy = sessions::fork_to_resume(named, given)?;
    left.fork = Some(copy.clone());
    Ok(Resume::Id(copy.to_string()))
}

/// The project of `dir`, or else of this directory, trusted as it is now, and the line that
/// says so. Nothing of it is stored.
/// Say what `--simple` leaves out, and take `--trust` for the project in `dir`.
fn noted(simple: bool, trust: bool, dir: Option<&Path>, given: &mut Given) -> Result<(), Fail> {
    if simple {
        style::say(style::stderr(plugins::SIMPLE_NOTICE));
    }
    if trust {
        given.trust = Some(trusted_for_this_run(dir)?);
    }
    Ok(())
}

/// The task, unless a workflow takes its place, and the schema its answer is held to.
fn task_and_schema(
    task: Option<Task>,
    schema: Option<&SchemaSource>,
) -> Result<(Option<String>, Option<AnswerSchema>), Fail> {
    // Standard input is read once.
    let piped = schema != Some(&SchemaSource::Stdin);
    let task = task
        .map(|task| read_text(task, "task", piped))
        .transpose()?;
    let schema = schema.map(AnswerSchema::read).transpose()?;
    Ok((task, schema))
}

fn trusted_for_this_run(dir: Option<&Path>) -> Result<RunTrust, Fail> {
    let here;
    let dir = match dir {
        Some(dir) => dir,
        None => {
            here = std::env::current_dir().map_err(|error| {
                Fail::new(
                    format!("the working directory could not be read: {error}"),
                    "run servo from a directory that exists",
                )
            })?;
            &here
        }
    };
    let content =
        ProjectContent::resolve(dir).map_err(|error| Fail::new(error.problem(), error.hint()))?;
    let trust = RunTrust::of(content);
    style::say(style::stderr(format_args!(
        "servo: {} is trusted for this run",
        trust.root()
    )));
    Ok(trust)
}

/// What the session whose command started this run allows it, when one did.
///
/// It may not be told to be looser, and a caller that has permissions to hand on
/// but cannot be reached is a refusal, because this run would otherwise start
/// with none.
fn caller_permissions(
    access: Access,
    asked: Option<PermissionMode>,
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<Option<Inherited>, Fail> {
    if access != Access::AgentBash || env("SERVO_PERMISSIONS").is_none() {
        return Ok(None);
    }
    let token = env("SERVO_TOKEN").and_then(|token| token.into_string().ok());
    let (Some(socket), Some(token)) = (env("SERVO_SOCKET"), token) else {
        return Err(Fail::new(
            "the session that started this run did not say where it is",
            "run the command from the session, with its SERVO_ variables unchanged",
        ));
    };
    let inherited = Inherited::from_session(Path::new(&socket), &token).map_err(|error| {
        Fail::new(
            error.to_string(),
            "a run started from a session takes that session's permissions, so it has to be open",
        )
    })?;
    if asked.is_some_and(|asked| asked < inherited.mode()) {
        return Err(Fail::new(
            format!(
                "--permissions {} is looser than the session that started this run, which is in \
                 {}",
                asked.unwrap_or_default().as_str(),
                inherited.mode().as_str()
            ),
            "drop the flag; the run takes the session's mode",
        ));
    }
    Ok(Some(inherited))
}

/// What to say at the end about the commands nobody could give permission for.
///
/// Like a stop's, these are lines in words, so `-q` and `--json` keep them.
fn refused_lines(refused: &[String]) -> Vec<String> {
    if refused.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![style::stderr(format_args!(
        "warning: {} permission, and nobody could give it:",
        match refused.len() {
            1 => "1 command needed".to_owned(),
            many => format!("{many} commands needed"),
        }
    ))];
    lines.extend(
        refused
            .iter()
            .map(|line| style::stderr(format_args!("  {line}"))),
    );
    lines.push(style::hint(
        "change the entry or mode that asked for it, or start servo without a command to be asked",
    ));
    lines
}

/// A line the run has to say about itself, apart from what the session says.
pub(crate) fn warn(warning: &Warning) {
    style::say(style::stderr(format_args!("warning: {}", warning.message)));
}

/// Where a fresh run asks to work, given its flags and who started it: a checkout
/// is host-side work the sandbox refuses, so a run a bash tool started ignores
/// `worktree.auto`, as it is refused the flag.
fn worktree_choice(choice: WorktreeChoice, access: Access) -> WorktreeChoice {
    match choice {
        WorktreeChoice::Auto if access == Access::AgentBash => WorktreeChoice::Off,
        choice => choice,
    }
}

/// What the command line chose, which an agent definition fills in where that says nothing.
pub(crate) struct Chosen {
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<ReasoningEffort>,
    pub(crate) worktree: WorktreeChoice,
    pub(crate) limits: SpendLimits,
    pub(crate) read_only: bool,
}

impl Chosen {
    /// Follow the definition `agent` of the project in `dir`, when one is named.
    #[allow(clippy::too_many_arguments)]
    fn defined(
        &mut self,
        agent: Option<&str>,
        dir: Option<&Path>,
        policy: ProjectConfigPolicy,
        given: &Given,
        resuming: bool,
        access: Access,
    ) -> Result<Option<ChildSpec>, Fail> {
        agent
            .map(|name| {
                let spec = definition(name, self.model.take(), dir, policy, given)?;
                self.following(spec, resuming, access)
            })
            .transpose()
    }

    /// What is left of the definition `spec` without what was chosen over it.
    pub(crate) fn following(
        &mut self,
        mut spec: ChildSpec,
        resuming: bool,
        access: Access,
    ) -> Result<ChildSpec, Fail> {
        // The person asked for it, and is warned where nothing holds the session to it.
        spec.allow_unenforced_read_only |= self.read_only;
        // A resumed session keeps the directory it was started in.
        if resuming {
            spec.workspace = AgentWorkspace::Given;
        }
        self.worktree = defined_worktree(&spec, std::mem::take(&mut self.worktree), access)?;
        self.model = spec.model.take();
        self.effort = self.effort.take().or(spec.effort.take());
        // A flag stands in for the definition's limit of the same kind, as it does for an
        // agent. The others stay.
        for (flag, defined) in [
            (self.limits.requests, &mut spec.limits.requests),
            (self.limits.tokens, &mut spec.limits.tokens),
            (self.limits.cost_micros, &mut spec.limits.cost_micros),
        ] {
            if flag.is_some() {
                *defined = None;
            }
        }
        Ok(spec)
    }
}

/// What `servo run --workflow` says while nothing runs them.
const WORKFLOWS: Owner = Owner {
    id: servo_agent_plugin_workflows::ID,
    off: Some("the workflows plugin is disabled, so no workflow can run"),
};

/// What `servo run --agent` says while nothing reads definitions.
const DEFINITIONS: Owner = Owner {
    id: servo_agent_plugin_agents::PLUGIN_ID,
    off: Some("the agents plugin is disabled, so no agent definitions are read"),
};

/// The agent definition `name` as `dir`, or else this directory, has it. `model` is the one the
/// command line named, which wins.
///
/// The session reads the config again, so such a run walks the project twice. Each read
/// is trusted on its own walk: a config written between them was never judged.
pub(crate) fn definition(
    name: &str,
    model: Option<String>,
    dir: Option<&Path>,
    policy: ProjectConfigPolicy,
    overrides: &Given,
) -> Result<ChildSpec, Fail> {
    let (sources, setup, plugins) = app::load_at(dir, policy, Load::Listing, overrides)?;
    app::require_plugin(&plugins, Some(DEFINITIONS))?;
    let config = servo_agent_core::plugin_config(
        &setup.plugins,
        DEFINITIONS.id,
        &app::host_context(&sources),
    );
    servo_agent_plugin_agents::definition(&config, name, model).map_err(|error| {
        Fail::new(
            error.message(),
            "definitions are Markdown files in ~/.servo/agents, or in .servo/agents of a \
             trusted project",
        )
    })
}

/// Where a run that follows `spec` works, when the command line asked for `choice`.
pub(crate) fn defined_worktree(
    spec: &ChildSpec,
    choice: WorktreeChoice,
    access: Access,
) -> Result<WorktreeChoice, Fail> {
    match choice {
        WorktreeChoice::New(_) if spec.read_only => Err(Fail::new(
            "a read-only agent cannot have a worktree",
            "drop --worktree",
        )),
        // One it could not write to is of no use.
        WorktreeChoice::Auto if spec.read_only => Ok(WorktreeChoice::Off),
        // What a bash tool call may not ask for, it may not get from a file either.
        WorktreeChoice::Auto
            if spec.workspace == AgentWorkspace::Own && access == Access::AgentBash =>
        {
            Err(Fail::new(
                "an agent definition that works in a worktree is not available from a bash tool call",
                "pass --no-worktree to work in this directory",
            ))
        }
        WorktreeChoice::Auto if spec.workspace == AgentWorkspace::Own => {
            Ok(WorktreeChoice::New(None))
        }
        choice => Ok(choice),
    }
}

/// What a run's turns came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Finished {
    code: u8,
    reason: EndReason,
    /// The log's failure was already said.
    named: bool,
}

/// The session a run holds its turns with, and what it says them through.
struct Conversation<'a> {
    manager: &'a Manager,
    session: &'a Arc<dyn SessionHandle>,
    sink: &'a StreamSink,
    cancel: &'a CancellationToken,
    /// Whether each turn's answer is printed as the turn ends.
    draws: bool,
    /// Whether the session can be resumed.
    saved: bool,
}

/// How often an interrupt is asked again while a turn has not ended.
const INTERRUPT_AGAIN: Duration = Duration::from_millis(100);

/// The exit code of a run that was interrupted, and of one a limit stopped.
const INTERRUPTED: u8 = 3;
const LIMITED: u8 = 4;

/// How often a run that waits asks whether there is still something to wait for.
const LOOK_AGAIN: Duration = Duration::from_millis(100);

impl Conversation<'_> {
    /// Hold the task's turn, when there is one, then a developer turn for each settled job and each agent's
    /// answer that `hears` brings, until a turn does not finish of its own accord or
    /// nothing the session started is `waiting` to be heard.
    async fn hold(
        &self,
        task: Option<Input>,
        hears: &mut UnboundedReceiver<Heard>,
        waiting: impl Fn() -> bool,
    ) -> Finished {
        let mut next = task;
        let mut finished = Finished {
            code: 0,
            reason: EndReason::Completed,
            named: false,
        };
        // The last turn that was printed.
        let mut seen = None;
        loop {
            let held = match next.take() {
                Some(input) => {
                    let sent = self.interrupting(self.session.send(input)).await;
                    self.settled(sent.map(drop)).await
                }
                None => match self.next(hears, &waiting).await {
                    Next::Heard(heard) => {
                        match heard {
                            Heard::Wake(event) => self.manager.wake(self.session, &event),
                            Heard::Answer => self.manager.read_answers(self.session),
                        }
                        self.settled(Ok(())).await
                    }
                    Next::Cancelled => {
                        return Finished {
                            code: 3,
                            reason: EndReason::Interrupted,
                            named: false,
                        };
                    }
                    Next::Nothing => return finished,
                },
            };
            self.costs().await;
            let turn = match held {
                // The answer was read by a turn that ran meanwhile, so none ran for it.
                Ok(turn) if seen.as_ref() == Some(&turn.turn_id) => continue,
                Ok(turn) if turn.reason != TurnReason::Error => turn,
                held => return self.failed(held.err()),
            };
            seen = Some(turn.turn_id.clone());
            if self.draws {
                print_answer(&turn.text, self.sink);
            }
            for line in stop_lines(turn.reason, turn.stopped_by.as_ref(), self.saved) {
                style::say(line);
            }
            finished = Finished {
                code: exit_code(turn.reason, turn.stopped_by.as_ref()),
                reason: end_reason(turn.reason),
                named: false,
            };
            // Only a turn that finished of its own accord leaves the session
            // waiting for another wake. A stop and an interrupt end the run with
            // the outcome that turn earned.
            if turn.reason != TurnReason::Completed || self.cancel.is_cancelled() {
                return finished;
            }
        }
    }

    /// The turn that ends the wait for an idle session, when `sent` started one.
    async fn settled(&self, sent: Result<(), Error>) -> Result<TurnOutcome, Error> {
        let waited = self.interrupting(self.session.wait_idle()).await;
        sent.and(waited)
    }

    /// Wait for the next thing to hear. What is already there is heard before an
    /// interrupt, and a wait for something still to come ends on one instead of
    /// hanging Ctrl-C.
    async fn next(&self, hears: &mut UnboundedReceiver<Heard>, waiting: impl Fn() -> bool) -> Next {
        loop {
            // Asked first: what is no longer waited for has been heard by then.
            let waits = waiting();
            if let Ok(heard) = hears.try_recv() {
                return Next::Heard(heard);
            }
            if !waits {
                return Next::Nothing;
            }
            tokio::select! {
                biased;
                Some(heard) = hears.recv() => return Next::Heard(heard),
                () = self.cancel.cancelled() => return Next::Cancelled,
                // An agent that is stopped, or a wake whose jobs are gone, says nothing.
                () = tokio::time::sleep(LOOK_AGAIN) => {}
            }
        }
    }

    /// Have the turn that ended say what it cost. A price that is slow to come is left out.
    async fn costs(&self) {
        const PATIENCE: Duration = Duration::from_millis(500);
        if !self.sink.shows_cost() {
            return;
        }
        let asked = tokio::time::timeout(PATIENCE, self.session.spending_totals()).await;
        let totals = asked.ok().and_then(Result::ok).flatten();
        self.sink.cost(totals.unwrap_or_default().messages);
    }

    /// Say why a turn failed, and end the run on it. `refused` is what the send
    /// or the wait answered; a turn that ran says why in the session's record.
    fn failed(&self, refused: Option<Error>) -> Finished {
        if self.sink.streamed() {
            self.sink.break_line();
        }
        let error = refused
            .map(|error| error.to_string())
            .or_else(|| self.sink.failure())
            .unwrap_or_else(|| "the turn failed".to_owned());
        let failure = self.manager.log_failure(self.session);
        for line in failure_lines(self.sink.told(), failure.as_ref(), &error) {
            style::say(line);
        }
        // `failure_lines` names the log whenever it has a failure to name.
        Finished {
            code: 1,
            reason: EndReason::Error,
            named: failure.is_some(),
        }
    }

    /// Await `work` on the session, passing it the interrupt if one comes. The
    /// interrupt is asked again while `work` goes on: one that lands before the
    /// turn has started finds nothing to stop.
    async fn interrupting<T>(&self, work: impl Future<Output = T>) -> T {
        tokio::pin!(work);
        // `work` is polled first, so a send is queued ahead of the interrupt.
        tokio::select! {
            biased;
            done = &mut work => return done,
            () = self.cancel.cancelled() => {}
        }
        loop {
            let _ = self.session.interrupt().await;
            if let Ok(done) = tokio::time::timeout(INTERRUPT_AGAIN, &mut work).await {
                return done;
            }
        }
    }
}

/// What a killed servo left running of one session, now that it is settled.
///
/// A resume records it. Whoever resumes nothing drops it, and the background jobs with it.
#[derive(Debug)]
pub(crate) struct LeftRunning {
    /// The verdicts on the commands it left behind.
    pub(crate) left_behind: Vec<Reaped>,
    /// Whether this run may rewrite the file those verdicts were written to, or remove it
    /// once they are recorded. It may not when it could not read it.
    pub(crate) rewrite: bool,
    /// Whether something was left that could not be settled, and may still run.
    pub(crate) unsettled: bool,
    /// What became of its background jobs, for the session that takes them over.
    pub(crate) background: Option<HandedBackground>,
}

impl LeftRunning {
    /// A session that had nothing before.
    pub(crate) fn nothing() -> Self {
        Self {
            left_behind: Vec::new(),
            rewrite: true,
            unsettled: false,
            background: None,
        }
    }
}

/// Settle every command a killed servo left running, and keep what was found.
///
/// Called on a resume, before anything that can fail, and the executor it uses is
/// the one the session's records were written by, not a config's choice: a
/// reconcile that could not read its own records would leave the group alone
/// without saying so.
///
/// It takes the locked directory rather than a session because it runs before
/// either the index or the log is read: `run/` is all it needs, and a session
/// whose index or log cannot be read is exactly the one whose leftover command
/// must not be left running.
///
/// Returns what it found, and what could not be done about any of it, which the person has
/// to be told.
pub(crate) fn reconcile(locked: &LockedDir) -> (LeftRunning, Vec<Warning>) {
    let mut recovery = Vec::new();
    let (pending, rewrite) = pending_outcomes(locked.pending_reaped(), &mut recovery);
    let (mut left_behind, mut background_pending) = split_pending(pending);
    // Each verdict is stored as the executor reaches it, before the next record is
    // touched. The executor deletes the record it settled, so the file is the only
    // account of that command until `Session::resume` commits it, and a crash
    // during the pass would otherwise take every verdict already reached with it.
    // One window remains, and only storage inside the executor could close it: a
    // crash between the executor's own deletion and this call loses that verdict.
    let mut unstoreable = false;
    let found = app::reconcile_shell(&locked.run_dir()).reconcile_with(|record, outcome| {
        // The file name is the record's identity, and the only one a `Gone` has:
        // it is kept beside the verdict so the next resume settles this record
        // rather than counting a second opinion on it. A name that is not UTF-8 is
        // no identity at all, which leaves the pid rule in charge.
        let record = record.file_name().and_then(std::ffi::OsStr::to_str);
        merge_verdict(&mut left_behind, record, outcome);
        if rewrite
            && let Err(error) =
                locked.remember_reaped(&encode_pending(&left_behind, &background_pending))
        {
            // A store that cannot take one verdict cannot take the rest either.
            // The pass stops here so the records it has not reached are left on
            // disk for the next resume, instead of being settled into nothing.
            unstoreable = true;
            recovery.push(Warning::new(
                format!(
                    "what the resume found running could not be stored: {error}; \
                     the records not yet reached were left for the next resume"
                ),
                "check that the session directory is writable and has free space, then resume \
                 again",
            ));
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    });
    // A record that could not be reconciled names a command that may still be
    // running. The resume goes on, but the person is told rather than left with a
    // workspace something might still be writing to.
    recovery.extend(found.failed.iter().cloned().map(|message| {
        Warning::new(
            message,
            "check whether that command is still running and stop it, then resume again",
        )
    }));
    let service = servo_agent_core::Background::new(
        Arc::new(servo_agent_core::LocalExecutor::new()),
        Vec::new(),
        std::time::Duration::from_secs(2),
        locked.dir(),
    );
    let background = service.reconcile();
    for outcome in &background.reaped {
        // Each background verdict is its own fact: `merge_verdict` collapses
        // unnamed `Gone` outcomes, so give every fresh one a distinct marker
        // that cannot collide with the last encoded pending list.
        let marker = format!("{BACKGROUND_RECORD_PREFIX}{}", background_pending.len());
        merge_verdict(&mut background_pending, Some(&marker), outcome);
    }
    let unverified = background.unverified.iter();
    for (ids, reason) in grouped(unverified.map(|job| (&job.id, &job.reason))) {
        let (jobs, hint) = match ids.len() {
            1 => (
                "background job",
                "check whether that background job is still running and stop it before resuming",
            ),
            _ => (
                "background jobs",
                "check whether those background jobs are still running and stop them before \
                 resuming",
            ),
        };
        recovery.push(Warning::new(
            format!("{jobs} {} may still be running: {reason}", joined(&ids)),
            hint,
        ));
    }
    recovery.extend(background.failed.iter().cloned().map(|message| {
        Warning::new(
            message,
            "check whether that background job is still running and stop it, then resume again",
        )
    }));
    if rewrite
        && !(background.reaped.is_empty() && background.failed.is_empty())
        && let Err(error) =
            locked.remember_reaped(&encode_pending(&left_behind, &background_pending))
    {
        // Background findings are not the foreground command's verdict, so a
        // sidecar write that only carries them cannot mark the foreground
        // command unsettled. The recovery line still says what could not be
        // kept for the next resume.
        recovery.push(Warning::new(
            format!(
                "what the resume found running in background jobs could not be stored: {error}"
            ),
            "check that the session directory is writable and has free space, then resume again",
        ));
    }
    let report = servo_agent_core::BackgroundReconciliation {
        reaped: background_pending
            .into_iter()
            .map(|(reaped, _)| reaped)
            .collect(),
        unverified: background.unverified.clone(),
        failed: background.failed.clone(),
    };
    let found_any =
        !report.reaped.is_empty() || !report.unverified.is_empty() || !report.failed.is_empty();
    // The live session adopts this service and reports this reconciliation:
    // reconciling again would lose the job ids and unverified statuses this
    // pass found, and reporting the verdicts here would attribute them to the
    // foreground command that `left_behind` is about.
    let background = found_any.then(|| HandedBackground::new(service, report));
    // A record this pass could not settle, a pass that could not read what an
    // earlier one found, and a pass that stopped because it could not store a
    // verdict all leave a command that may still be running. Nothing here can say
    // which turn any of them belonged to, so the resume must not claim the
    // interrupted command was stopped or gone on the strength of another record.
    // A sidecar that could not be read is treated the same way because the outcome
    // it held — an unverified one included — is exactly the sort that says a group
    // may still be running.
    let unsettled = !found.failed.is_empty() || !rewrite || unstoreable;
    // `Session::resume` reports the verdicts; the records they settled have done
    // their work by now, and the log's `command.reaped` names a process, not a
    // file. Background outcomes are beside them, because a background job is not the
    // foreground command that was running.
    let left = LeftRunning {
        left_behind: left_behind.into_iter().map(|(reaped, _)| reaped).collect(),
        rewrite,
        unsettled,
        background,
    };
    (left, recovery)
}

/// Sidecar record-name prefix marking a verdict that belongs to a background job
/// rather than the foreground command. `run/` records keep their own names.
const BACKGROUND_RECORD_PREFIX: &str = "background/job:";

/// Put foreground verdicts first, then background ones under private marker names
/// so a later resume can tell the two apart in the sidecar's flat list.
fn encode_pending(foreground: &[Pending], background: &[Pending]) -> Vec<Pending> {
    let mut encoded = foreground.to_vec();
    encoded.extend(background.iter().enumerate().map(|(index, (reaped, _))| {
        (
            reaped.clone(),
            Some(format!("{BACKGROUND_RECORD_PREFIX}{index}")),
        )
    }));
    encoded
}

/// Split sidecar verdicts back into foreground and background lists. A marker
/// record is background and has no `run/` file name of its own; everything else
/// is a foreground record, legacy untagged entries included.
fn split_pending(pending: Vec<Pending>) -> (Vec<Pending>, Vec<Pending>) {
    let mut foreground = Vec::new();
    let mut background = Vec::new();
    for (reaped, record) in pending {
        if record
            .as_deref()
            .is_some_and(|name| name.starts_with(BACKGROUND_RECORD_PREFIX))
        {
            background.push((reaped, None));
        } else {
            foreground.push((reaped, record));
        }
    }
    (foreground, background)
}

/// A verdict and the name of the `run/` record that settled it, when the name is
/// known.
///
/// The pair rather than a named type keeps the store's contract a pair of plain
/// values: the name is `None` for an outcome an older build wrote, or a record
/// whose name is not UTF-8, and those fall back to the process number.
type Pending = (Reaped, Option<String>);

/// Fold one verdict into what the resume has to report, with a record counted
/// once.
///
/// A settled record is deleted by the executor, so `Stopped` and `Gone` normally
/// arrive once. An `Unverified` record is kept for a later attempt, so the same
/// record arrives again on every resume, and a record that was `Unverified` and is
/// settled this time is the same record in both. Either way the fresh verdict
/// replaces the pending one rather than becoming a second event or a second line
/// of warning in a single resume.
fn merge_verdict(merged: &mut Vec<Pending>, record: Option<&str>, outcome: &Reaped) {
    merged.retain(|kept| !same_record(kept, record, outcome));
    merged.push((outcome.clone(), record.map(str::to_owned)));
}

/// Outcomes an earlier resume reached, and whether this run may rewrite the file
/// they live in.
///
/// A file that cannot be read or parsed may hold a verdict about a group that is
/// still running, so it is left exactly as it is rather than replaced: the warning
/// is the only trace until someone looks at it. The verdicts this run reaches are
/// still applied, they only have nowhere durable to go.
fn pending_outcomes(
    pending: Result<Vec<Pending>, StoreError>,
    recovery: &mut Vec<Warning>,
) -> (Vec<Pending>, bool) {
    match pending {
        Ok(outcomes) => (outcomes, true),
        Err(error) => {
            recovery.push(Warning::new(
                format!("what an earlier resume found running could not be read: {error}"),
                "check that the session directory and its run/ files are readable, then resume \
                 again",
            ));
            (Vec::new(), false)
        }
    }
}

/// Whether a kept outcome and a fresh one are the same verdict on the same record.
///
/// The record's file name is the identity. The executor deletes the record it
/// settled, so a `Gone` verdict names no process at all, and a later resume can
/// find a different group under a number a pending verdict still mentions; a fresh
/// verdict therefore replaces the pending one for the record it settled whatever
/// its pid. When either side has no name — a sidecar an older build wrote, or a
/// record whose name is not UTF-8 — the process number is all there is to compare,
/// which is the rule this followed before. Two `Gone` verdicts with no number are
/// one fact.
fn same_record(kept: &Pending, record: Option<&str>, outcome: &Reaped) -> bool {
    match (kept.1.as_deref(), record) {
        (Some(kept), Some(fresh)) => kept == fresh,
        _ => same_pid(&kept.0, outcome),
    }
}

/// Whether two verdicts name the same process: the fallback identity for a record
/// whose name is unknown.
fn same_pid(one: &Reaped, other: &Reaped) -> bool {
    match (pid(one), pid(other)) {
        (Some(one), Some(other)) => one == other,
        // Only `Gone` names no process, and two of those are one fact: there was
        // nothing left to stop or to report.
        (None, None) => true,
        _ => false,
    }
}

/// The process group an outcome names, when it names one.
fn pid(reaped: &Reaped) -> Option<u32> {
    match reaped {
        Reaped::Stopped { pid } | Reaped::Unverified { pid, .. } => Some(*pid),
        Reaped::Gone => None,
        _ => None,
    }
}

/// What to say when a turn failed.
///
/// A log failure outranks the model's, and is said even when the frontend already
/// rendered the model error: a reply that was not recorded is the thing the
/// person can still act on, and silence about it makes the session look saved.
fn failure_lines(
    told: bool,
    log_failure: Option<&SinkError>,
    error: &impl std::fmt::Display,
) -> Vec<String> {
    if let Some(failure) = log_failure {
        return log_failure_lines(failure);
    }
    if told {
        return Vec::new();
    }
    vec![
        style::error(error),
        style::hint("run it again with --json to see the log"),
    ]
}

/// What to say about a log whose last record did not parse.
///
/// A torn final record is dropped rather than guessed at, but the run says so: a
/// session that quietly lost its last command is worse than a noisy one.
pub(crate) fn torn_log_warning(dropped: u64) -> Option<Warning> {
    (dropped > 0).then(|| {
        Warning::new(
            format!("{dropped} bytes at the end of the log were incomplete and were dropped"),
            "check what the interrupted turn left running, and let turns finish or stop servo \
             cleanly next time",
        )
    })
}

/// The files `--attach` named, each read whole and checked.
pub(crate) fn read_attachments(paths: &[PathBuf]) -> Result<Vec<Attachment>, Fail> {
    paths.iter().map(|path| read_attachment(path)).collect()
}

/// One file, refused here with the path the person typed when it cannot be sent.
///
/// The size is read before the bytes and the read itself is capped a byte past
/// the limit, so a path that names a huge file, or a file that is still growing,
/// never fills memory before it is turned away.
fn read_attachment(path: &Path) -> Result<Attachment, Fail> {
    let shown = path.display();
    let unreadable = |error: std::io::Error| {
        Fail::new(
            format!("{shown} could not be read: {error}"),
            "check the path given to --attach",
        )
    };
    let name = path.file_name().map_or_else(
        || shown.to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let metadata = std::fs::metadata(path).map_err(unreadable)?;
    if !metadata.is_file() {
        return Err(Fail::new(
            format!("{shown} is not a file"),
            "--attach takes a file, not a directory or a device",
        ));
    }
    if metadata.len() > MAX_ATTACHMENT_BYTES as u64 {
        return Err(refused(AttachmentError::TooLarge {
            name,
            bytes: usize::try_from(metadata.len()).unwrap_or(usize::MAX),
        }));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| {
            file.take(MAX_ATTACHMENT_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
        })
        .map_err(unreadable)?;
    let attachment = Attachment::new(&name, bytes);
    attachment.kind().map_err(refused)?;
    Ok(attachment)
}

fn refused(error: AttachmentError) -> Fail {
    Fail::new(error.to_string(), error.hint())
}

/// Refuse a file of a kind the model this run will use is declared not to take.
///
/// The session checks again when it takes the message, but by then it is made;
/// asking here is what lets the run end with nothing stored for it.
pub(crate) fn check_declared_parts(
    profile: &ReasoningProfile,
    provider: &str,
    model: &str,
    attachments: &[Attachment],
) -> Result<(), Fail> {
    for attachment in attachments {
        let part = servo_agent_core::attachment_part(attachment.kind().map_err(refused)?);
        if !profile.accepts(part) {
            return Err(Fail::new(
                profile.part_refusal_problem(provider, model, part),
                profile.part_refusal_hint(part),
            ));
        }
    }
    Ok(())
}

/// The text of a task or a message, whichever `what` says, from the arguments or from stdin.
/// `piped` is whether what is piped in beside one in the arguments goes with it.
pub(crate) fn read_text(given: Task, what: &str, piped: bool) -> Result<String, Fail> {
    let text = match given {
        Task::Missing => {
            return Err(Fail::new(
                "run needs a task",
                "pass the task, or - to read it from stdin",
            ));
        }
        Task::Text(text) => {
            if text.trim().is_empty() {
                return Err(empty(what));
            }
            let stdin = std::io::stdin();
            if !piped || stdin.is_terminal() {
                return Ok(text);
            }
            return Ok(match read_piped(stdin, LARGEST_INPUT, STILL_READING)? {
                Some(input) => with_piped(&text, &input),
                None => text,
            });
        }
        Task::Stdin => {
            let stdin = std::io::stdin();
            read_piped(stdin, LARGEST_TASK, STILL_READING)?.ok_or_else(|| empty(what))?
        }
    };
    if text.trim().is_empty() {
        return Err(empty(what));
    }
    Ok(text)
}

fn empty(what: &str) -> Fail {
    Fail::new(
        format!("the {what} is empty"),
        format!("pass a {what}, or - to read it from stdin"),
    )
}

/// The most that can be piped in beside a task.
const LARGEST_INPUT: usize = 1024 * 1024;

/// The most that a task read from stdin can be.
const LARGEST_TASK: usize = 4 * LARGEST_INPUT;

/// How long the pipe is read before the person is told what is waited for.
const STILL_READING: Duration = Duration::from_secs(2);

/// All of `input`, or `None` when there is nothing in it. It is read until whoever writes
/// to it closes it, which is said once after `patience`.
fn read_piped(input: impl Read, most: usize, patience: Duration) -> Result<Option<String>, Fail> {
    const HINT: &str = "write it to a file and name the file in the task, or attach an image, \
                        a PDF, or audio with --attach";
    let (done, waits) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        // A sender that is gone has read everything.
        if waits.recv_timeout(patience) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            style::say(style::stderr(
                "servo: reading standard input until it closes; pass </dev/null if nothing \
                     is piped in",
            ));
        }
    });
    let mut bytes = Vec::new();
    let read = input.take(most as u64 + 1).read_to_end(&mut bytes);
    drop(done);
    read.map_err(|error| {
        Fail::new(
            format!("stdin could not be read: {error}"),
            "pass </dev/null when nothing is piped in",
        )
    })?;
    if bytes.len() > most {
        let most = most / LARGEST_INPUT;
        return Err(Fail::new(
            format!("the piped input is over {most} MiB"),
            HINT,
        ));
    }
    let text = String::from_utf8(bytes)
        .ok()
        .filter(|text| !text.contains('\0'))
        .ok_or_else(|| Fail::new("the piped input is not text", HINT))?;
    Ok((!text.trim().is_empty()).then_some(text))
}

/// The task with what was piped in after it, marked as what it is.
fn with_piped(task: &str, input: &str) -> String {
    let input = input.strip_suffix('\n').unwrap_or(input);
    format!("{task}\n\n<stdin>\n{input}\n</stdin>")
}

/// The final assistant text, on stdout, where a script can read it.
///
/// A reply the writer already drew as it arrived is not drawn a second time: the
/// text is on the stream, and the only thing the turn's end still owes it is the
/// end of its line. `--no-stream` is the run that never drew any of it, and that
/// one gets the whole answer here, once.
fn print_answer(answer: &str, sink: &StreamSink) {
    if sink.streamed() {
        sink.break_line();
        return;
    }
    if !answer.is_empty() {
        // Through the writer, not around it: progress still queued is drawn by
        // the thread that owns the stream, and the answer belongs after it.
        sink.answer(answer.to_owned());
    }
}

/// The exit code of a run whose answer does not fit its schema.
pub(crate) const MISFIT: u8 = 6;

/// Check the run's answer. A reply that was refused or cut off is no answer, whatever its
/// text happens to parse as, and neither is one that had a secret: what is left of it is
/// not what the model answered.
pub(crate) fn checked(
    schema: &AnswerSchema,
    reply: &LastReply,
    cut_short: Option<&str>,
) -> AnswerResult {
    let secret = reply
        .redacted
        .then_some("it has a secret, which Servo does not print");
    let checked = match cut_short.or(secret) {
        Some(why) => Err(vec![AnswerError::new("", why)]),
        None => schema.check(&reply.text),
    };
    match checked {
        Ok(value) => AnswerResult::fits(value),
        Err(errors) => AnswerResult::misfit(errors, reply.text.as_str()),
    }
}

/// Write an answer that fits as the model wrote it, safe to read on a terminal.
fn write_answer(out: &mut impl Write, answer: &str) -> std::io::Result<()> {
    writeln!(out, "{}", printable_json(answer.trim().to_owned()))?;
    out.flush()
}

/// What `write` came to, or `None` when the run was interrupted first. It has a thread of
/// its own, since a pipe nobody reads holds it for good.
async fn unless_cancelled(
    write: impl FnOnce() -> std::io::Result<()> + Send + 'static,
    cancel: &CancellationToken,
) -> Option<std::io::Result<()>> {
    let (done, written) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = done.send(write());
    });
    tokio::select! {
        written = written => {
            Some(written.unwrap_or_else(|_| Err(std::io::Error::other("the write did not end"))))
        }
        () = cancel.cancelled() => None,
    }
}

/// The exit code of a run whose answer fits. It says that the answer was printed, so it
/// is not `0` when that failed.
fn delivered(written: Result<(), String>) -> u8 {
    match written {
        Ok(()) => 0,
        Err(why) => {
            style::say(style::error(format_args!(
                "the answer could not be written: {why}"
            )));
            1
        }
    }
}

/// What to say about an answer that does not fit: why, then the answer itself, unless
/// the log on stdout has it.
pub(crate) fn misfit_lines(result: &AnswerResult, json: bool) -> Vec<String> {
    if result.valid {
        return Vec::new();
    }
    let mut lines = vec![style::error("the answer does not fit --output-schema")];
    // Both quote the model.
    let safe = |text: &str| servo_agent_plugin_sdk::display_safe(text).into_owned();
    lines.extend(
        result
            .errors
            .iter()
            .map(|error| format!("  {}", safe(&error.to_string()))),
    );
    if let Some(answer) = result
        .answer
        .as_deref()
        .filter(|text| !json && !text.is_empty())
    {
        lines.push("the answer was:".to_owned());
        lines.push(safe(answer));
    }
    lines
}

/// How a log the sink would not take is put to the person running it.
fn log_failure_lines(failure: &SinkError) -> Vec<String> {
    vec![
        style::error(format_args!(
            "the session log could not be written: {failure}"
        )),
        style::hint("check that the session directory is writable, then run it again"),
    ]
}

/// Report a log failure the run has not already named, and leave a nonzero code.
///
/// Only teardown can latch a failure this late: everything the turn wrote was
/// reported by the branch that saw it fail. A run whose turn succeeded still has
/// to say its last events were lost, because otherwise it exits 0 over a log
/// missing the `session.ended` a resume reads.
fn report_teardown_failure(
    log_failure: Option<&SinkError>,
    stopping: Option<&Error>,
    named: bool,
    code: u8,
) -> u8 {
    if let Some(failure) = log_failure
        && !named
    {
        for line in log_failure_lines(failure) {
            style::say(line);
        }
    }
    // A command that would not stop is the log missing a `command.finished`, and
    // it is said whether or not a write was already named: it is the other way a
    // run can end with a record that is short.
    if let Some(error) = stopping {
        style::say(style::error(error));
    }
    // A failure outranks only a clean exit. `max` leaves the more specific codes
    // alone: an interrupt (3) or a limit stop (4) still says why the run ended,
    // and the failure above is already on stderr for whoever reads it.
    if log_failure.is_some_and(|_| !named) || stopping.is_some() {
        return code.max(1);
    }
    code
}

/// The exit code a turn that ended `reason` earns.
///
/// What a stop was for decides, never which plugin made it. A limit is its own
/// outcome, `4`: it is the one stop a person fixes by raising a limit and
/// resuming, so a script has to tell it from a clean finish. A hook fault is a
/// failure, `1`. A command that needed permission, under `--on-ask fail`, is `5`:
/// a script fixes it by allowing the command. Any other stop ended the turn on purpose and exits `0`.
pub(crate) fn exit_code(reason: TurnReason, stopped_by: Option<&StoppedBy>) -> u8 {
    match reason {
        TurnReason::Completed => 0,
        TurnReason::Stopped => match stopped_by.and_then(|stop| stop.kind.as_ref()) {
            Some(kind) if kind.as_str() == StopKind::LIMIT => LIMITED,
            Some(kind) if kind.as_str() == StopKind::HOOK_FAULT => 1,
            Some(kind) if kind.as_str() == StopKind::PERMISSION => 5,
            _ => 0,
        },
        TurnReason::Interrupted => INTERRUPTED,
        TurnReason::Error => 1,
        _ => 1,
    }
}

/// How a hint tells a person to go on with the session.
const RESUME: &str = "resume the session with servo run -r";

/// What to say when a limit or a fault ended the turn: the reason it was given,
/// and how to go on.
///
/// These are lines in words, so `-q` and `--json` do not drop them, as they do not
/// drop a failed run's. A plugin words its own reason and hint, so they are the
/// lines themselves rather than something prefixed to them.
///
/// A session that is not `saved` cannot be resumed, whatever the advice was written for.
pub(crate) fn stop_lines(
    reason: TurnReason,
    stopped_by: Option<&StoppedBy>,
    saved: bool,
) -> Vec<String> {
    let Some(stop) = stopped_by.filter(|_| reason == TurnReason::Stopped) else {
        return Vec::new();
    };
    let hint = match stop.kind.as_ref().map(StopKind::as_str) {
        Some(StopKind::LIMIT | StopKind::PERMISSION) => stop.hint.clone(),
        // The host made this stop, so there is no plugin's advice to pass on.
        Some(StopKind::HOOK_FAULT) => stop.hint.clone().or_else(|| {
            Some(format!(
                "check what the {} plugin reported, then {RESUME}",
                stop.plugin
            ))
        }),
        _ => return Vec::new(),
    };
    let hint = match hint {
        Some(hint) if !saved => Some(hint.replace(RESUME, "run it again")),
        hint => hint,
    };
    std::iter::once(style::error(&stop.reason))
        .chain(hint.map(style::hint))
        .collect()
}

/// Cancels a run when `--max-time` is up, as an interrupt does.
struct Clock {
    task: tokio::task::JoinHandle<()>,
    expired: Arc<AtomicBool>,
}

impl Clock {
    fn start(after: Duration, cancel: CancellationToken) -> Self {
        let expired = Arc::new(AtomicBool::new(false));
        let set = Arc::clone(&expired);
        let task = tokio::spawn(async move {
            tokio::select! {
                biased;
                // Someone else ended the run, and the time is not why.
                () = cancel.cancelled() => {}
                () = tokio::time::sleep(after) => {
                    set.store(true, Ordering::SeqCst);
                    cancel.cancel();
                }
            }
        });
        Self { task, expired }
    }

    /// Stop the clock, and say whether it is what cancelled the run.
    fn stop(self) -> bool {
        self.task.abort();
        self.expired.load(Ordering::SeqCst)
    }
}

/// What a run that `--max-time` stopped says. A session that is not `saved` cannot
/// be resumed.
fn time_lines(typed: &str, saved: bool) -> [String; 2] {
    let hint = if saved {
        "resume the session with servo run -r, with a higher --max-time or without it"
    } else {
        "run it again with a higher --max-time, or without it"
    };
    [
        style::error(format!(
            "time limit reached: {typed}, the limit on this run"
        )),
        style::hint(hint),
    ]
}

/// Clears the background wake listener when the headless run leaves, whether it
/// returns or unwinds.
struct WakeListenerGuard(Arc<servo_agent_core::Background>);

impl Drop for WakeListenerGuard {
    fn drop(&mut self) {
        self.0.set_wake_listener(None);
    }
}

/// What a run is told between its turns, each worth a turn of its own.
enum Heard {
    /// Jobs it asked to be woken for settled.
    Wake(BackgroundWakeEvent),
    /// An agent it started has answered.
    Answer,
}

/// What a run that holds its session open does next.
enum Next {
    Heard(Heard),
    Cancelled,
    /// Nothing more is coming.
    Nothing,
}

/// How a turn's reason is recorded on the session when it ends the run.
fn end_reason(reason: TurnReason) -> EndReason {
    match reason {
        TurnReason::Interrupted => EndReason::Interrupted,
        TurnReason::Error => EndReason::Error,
        TurnReason::Completed | TurnReason::Stopped => EndReason::Completed,
        _ => EndReason::Error,
    }
}

/// What a termination signal means to a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CtrlC {
    /// Ask the turn to stop, so it can finish as interrupted and be closed that
    /// way rather than left open mid-turn.
    Interrupt,
    /// The ask was not enough: leave without waiting for the turn to unwind.
    Exit,
}

/// The first signal is an ask, the second is a decision.
fn on_ctrl_c(seen: &mut bool) -> CtrlC {
    if *seen {
        CtrlC::Exit
    } else {
        *seen = true;
        CtrlC::Interrupt
    }
}

/// Turn the first termination signal into a cancel and the second into a hard
/// exit.
///
/// The turn unwinds on the token, which is what gives the tool's process group
/// its chance to be signalled; a person pressing Ctrl-C twice, or a supervisor
/// asking twice, does not want to wait for that.
fn watch_interrupt(cancel: CancellationToken) {
    let Some(mut signals) = SignalWatcher::install() else {
        return;
    };
    tokio::spawn(async move {
        let mut seen = false;
        while signals.recv().await.is_some() {
            match on_ctrl_c(&mut seen) {
                CtrlC::Interrupt => cancel.cancel(),
                CtrlC::Exit => std::process::exit(3),
            }
        }
    });
}

/// End the process at the first termination signal, for what is left to do once the
/// runtime that watched for them is gone. The default action does not come back with it.
pub(crate) async fn exit_on_signal() {
    if let Some(mut signals) = SignalWatcher::install()
        && signals.recv().await.is_some()
    {
        std::process::exit(3);
    }
}

#[cfg(test)]
pub(crate) mod tests;

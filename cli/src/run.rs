//! `servo run`: one task, no frontend, exit codes as the spec defines them.

use std::collections::BTreeMap;
use std::io::Read;
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value};

use servo_core::{
    BlobStore, ChildHost, Children, CurrentSession, DiscardEvents, Dispatcher, Emitter, Hosting,
    LockedDir, ModelSelector, NewSession, OpenSession, Session, SessionSettings, SinkError,
    StoreError, Turn,
};
use servo_plugin_api::Reaped;
use servo_plugin_api::{EndReason, Error, RegisteredCommand, SessionHandle};
use servo_protocol::{Message, Refusal, SessionId, TurnReason};
use tokio_util::sync::CancellationToken;

use crate::app;
use crate::args::{Fail, RunArgs, Task};
use crate::child::{self, ChildSessions};
use crate::hint;
use crate::sessions;
use crate::shim;
use crate::sink::{Mode, StreamSink};

const SERVO_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Run one task and return the exit code it earned.
pub(crate) async fn run(args: RunArgs) -> Result<u8, Fail> {
    let RunArgs {
        task,
        events_jsonl,
        no_stream,
        quiet,
        model,
        resume,
    } = args;
    // `--no-stream` is one request knob, so it travels as one: in `params`, where
    // the encoder reads it and where the record of what was sent keeps it.
    let mut params = serde_json::Map::new();
    if no_stream {
        params.insert("stream".to_owned(), serde_json::Value::Bool(false));
    }

    let (store, cwd) = sessions::store()?;

    // The store and the lock come first on a resume: the lock decides whether this
    // run may write at all, and it is held from here until the index is read, so
    // nothing else can open the session in between. The index and the log are read
    // below, once the command a killed servo left running has been settled.
    let resuming = resume.is_some();
    let locked = match &resume {
        Some(request) => Some(sessions::resume(&store, request, &cwd)?),
        None => None,
    };

    // A command keeps its own process group, so one started by a servo that was
    // killed is still running and can still be writing to this workspace. It is
    // settled here, before the index, the log, the config, the prompt or the
    // model: this run holds the session's lock from `resume` to `into_session`,
    // and neither an `meta.json` nor a log that cannot be read is allowed to fail
    // the resume first, because that would leave the killed servo's command
    // racing the next session for the same files. Only the lock and `run/` are
    // needed, which is why it can come first.
    let (left_behind, rewrite, unsettled) = match locked.as_ref() {
        Some(locked) => reconcile(locked),
        None => (Vec::new(), true, false),
    };

    // The task is read only now. A `-` task waits for stdin to close, which can
    // take as long as whatever is writing to it, and the command a killed servo
    // left running must not keep writing to the workspace for that whole wait. A
    // task that is empty or cannot be read fails the run, so reading it after the
    // command is settled is also what leaves that command settled when the task
    // itself ends the run.
    let task = read_task(task)?;

    // The index is read and the log repaired here, on the same lock the
    // reconciliation above held. This is where an unreadable log or a directory
    // that cannot be identified fails the resume, and it now fails it after the
    // command a killed servo left running has been settled. The index the log
    // rebuilds is what decides the endpoint below: where the log recorded a model
    // change that the index write dropped, a resume must not prepare the endpoint
    // the log says was left behind. A half-written final record cannot be appended
    // to, so it is dropped as part of the read.
    let stored = match locked {
        Some(locked) => {
            let open = locked.into_session().map_err(sessions::fail)?;
            Some(open.scan().map_err(sessions::fail)?)
        }
        None => None,
    };

    // A torn final record is dropped rather than guessed at, but the run says so:
    // a session that quietly lost its last command is worse than a noisy one.
    if let Some(open) = stored.as_ref()
        && let Some(warning) = torn_log_warning(open.dropped_bytes())
    {
        eprintln!("warning: {warning}");
    }

    let spec = match (model.as_deref(), stored.as_ref()) {
        (Some(flag), _) => Some(flag.to_owned()),
        // No `-m`: the stored model answers, spelled the way config parses it,
        // so the resume reaches the endpoint that served the session, and the
        // index just rebuilt from the log is what says which one that is.
        (None, Some(open)) => {
            let meta = open.meta();
            Some(format!("{}/{}", meta.provider, meta.model))
        }
        (None, None) => None,
    };
    let stored_cwd = stored.as_ref().map(|open| open.meta().cwd);
    let prepared = app::prepare(
        spec.as_deref(),
        // A run is the top of the tree: nothing spawned above it to inherit from.
        None,
        // The stored directory, so the project layers are the workspace's and not
        // wherever the resume was typed: B's config cannot change or block A.
        stored_cwd.as_deref().map(Path::new),
    )?;

    // A resumed session keeps the directory it was started in, so its prompt
    // describes that workspace and not wherever the resume was typed.
    //
    // A resume's string is the one the index was written with, and that was the
    // string `sessions::store` accepted; a fresh run's directory is the process
    // directory that store has just accepted. Neither is a lossy rendering, so
    // the only fallback is the store's own string for the same directory.
    let session_cwd = stored_cwd.unwrap_or_else(|| {
        prepared
            .cwd
            .to_str()
            .map_or_else(|| cwd.clone(), str::to_owned)
    });
    for warning in prepared.plugins.warnings() {
        eprintln!("warning: {warning}");
    }

    let open = match stored {
        Some(open) => open,
        None => store
            .create(NewSession {
                cwd: session_cwd.clone(),
                model: prepared.config.model.id.clone(),
                provider: prepared.config.model.provider.clone(),
                api: prepared.config.endpoint.api.clone(),
                servo_version: SERVO_VERSION.to_owned(),
            })
            .map_err(sessions::fail)?,
    };
    // Every session reaches this point with its log already read: a resume scanned
    // it above, and `create` hands one back as if it had been.
    let open = Arc::new(open);

    // What this session hosts, and the prompt that says so. A resumed child keeps
    // the filter it was spawned under: the session that started it recorded the
    // spec, so a resume reads that back instead of this workspace's config, which
    // would hand the child every command the config hosts -- the commands its
    // parent deliberately left out among them.
    let resumed = child::resumed_child(&store, &open.meta(), &prepared.plugins)?;
    let commands: Vec<RegisteredCommand> = match &resumed {
        Some(resumed) => resumed.commands.clone(),
        None => prepared.plugins.commands().to_vec(),
    };
    let hosted: Vec<String> = commands
        .iter()
        .map(|registered| registered.spec().name.clone())
        .collect();
    // A spawned session describes the commands it hosts and not the ones it does
    // not, and keeps the base its spawn put in place: the index in its prompt is
    // what a model reads to decide what to try, and the base is the role it was
    // started with.
    let prompt = match &resumed {
        Some(resumed) => prepared.child_prompt(&session_cwd, &hosted, resumed.base.as_deref()),
        None => prepared.prompt_for(&session_cwd),
    };
    if let Some(warning) = app::budget_warning(&prompt) {
        eprintln!("warning: {warning}");
    }

    let mode = if events_jsonl {
        Mode::Jsonl
    } else {
        Mode::Human { quiet }
    };
    let context = hint::Context {
        provider: prepared.config.model.provider.clone(),
        api: prepared.config.endpoint.api.clone(),
        base_url: prepared.config.endpoint.base_url.clone(),
        api_key_env: prepared.config.endpoint.api_key_env.clone(),
    };
    let sink = Arc::new(StreamSink::new(mode, context));
    let emitter = Emitter::new(open.sink(sink.clone()));

    // The session's command socket, before the shell: what a shell needs to find
    // a plugin command by name is the `PATH` entry the dispatcher installs, and
    // what a `bash` call needs to have its invocations attributed is the same
    // handle. A session whose plugins host no command gets neither.
    // The children this run starts outlive the handles on them, so one registry
    // holds every driver: that is what lets them be ended before the process is.
    let started_children = Children::new();
    // The knobs this run sends with its own prompt are the knobs its children send
    // with theirs: a child asks the same endpoint.
    let children: Arc<dyn ChildHost> =
        ChildSessions::new(store.clone(), started_children.clone(), params.clone());
    // Shared with the session below, so a `/model` switch reaches the children
    // started after it rather than being inherited from startup's answer.
    let selector = ModelSelector::new(prepared.config.model_selector());
    let handle: Arc<dyn SessionHandle> = CurrentSession::handle(
        Hosting::new(open.meta().id.clone(), open.meta().depth, &session_cwd)
            // What this session hosts and the model it asks: every child of it
            // inherits both, and the child's filter can only narrow the first.
            .with_commands(hosted)
            .with_model(selector.clone()),
        children,
        emitter.clone(),
        started_children.clone(),
    );
    let dispatcher = start_dispatcher(
        Some(open.meta().id),
        Some(open.bin_dir()),
        &commands,
        emitter.clone(),
        Some(handle),
    )?;
    let extra_env = dispatcher
        .as_ref()
        .map_or_else(Vec::new, |dispatcher| dispatcher.shell_env());

    // The shell a run uses, which is the one the config shapes: a timeout, an
    // output limit, and the session's own `outputs/` directory. What a killed
    // servo left running was already settled above, with `app::reconcile_shell`.
    let shell = prepared.shell(Path::new(&session_cwd), Some(open.as_ref()), &extra_env)?;

    // The prompt is stored as well as hashed, so the one this session ran with
    // can be read back. A record pointing at a blob that was never written
    // cannot be rebuilt once the date or the directory changes, so this fails
    // before the first event is committed or any request is sent.
    store_prompt(&open, prompt.text())?;
    let provider = prepared.provider()?;

    let blobs: Arc<dyn BlobStore> = open.clone();
    let settings = SessionSettings {
        session_id: open.meta().id,
        // A session started by hand is at the top, and nothing spawns above it.
        parent_id: None,
        depth: 0,
        cwd: session_cwd,
        model: prepared.config.model.id.clone(),
        provider: prepared.config.model.provider.clone(),
        api: prepared.config.endpoint.api.clone(),
        executor: prepared.config.sandbox.mode.clone(),
        servo_version: SERVO_VERSION.to_owned(),
        plugins: prepared.plugins.refs(),
        params,
        providers: Some(Arc::new(prepared.providers())),
        retry: servo_core::RetryPolicy::default(),
        blobs: Some(blobs),
        dispatcher,
        hooks: prepared.plugins.hooks().to_vec(),
        hook_timeouts: hook_timeouts(&prepared.config.plugin),
    };
    let mut session = if resuming {
        Session::resume(
            settings,
            prompt,
            Arc::new(provider),
            shell,
            emitter,
            &open.log(),
            left_behind,
            unsettled,
        )
    } else {
        Session::start(settings, prompt, Arc::new(provider), shell, emitter)
    };
    session.share_model(&selector);
    // `Session::resume` is where the interrupted results and `command.reaped`
    // are committed. A log failure there means the outcomes are still not
    // recorded, so the file stays for the next resume to apply; a commit that
    // landed despite one is replayed once, which repeats a line rather than
    // losing it. A file this run could not read is not its to remove.
    if session.log_failure().is_none() && rewrite {
        open.forget_reaped();
    }

    let cancel = CancellationToken::new();
    watch_interrupt(cancel.clone());

    // The session is over either way, so `session.end` hooks run on both paths: a
    // plugin that wrote a file at `session.start` cleans it up here, and only the
    // reason tells it why. `run` drives exactly one turn, so a cancelled turn is
    // the only interruption this frontend can hand a session.
    // Where this turn starts, so its answer is the one printed: a turn a hook
    // stopped before the input was committed adds nothing, and the newest
    // assistant message is then the previous turn's.
    let before = session.messages().len();
    let (code, reason, named) = match session.send(&task, &cancel).await {
        Ok(turn) => {
            if !events_jsonl {
                print_answer(&session, before, &sink);
            }
            let reason = if turn.reason == TurnReason::Interrupted {
                EndReason::Interrupted
            } else {
                EndReason::Completed
            };
            (exit_code(turn), reason, false)
        }
        Err(error) => {
            let failure = session.log_failure();
            for line in failure_lines(sink.told(), failure.as_ref(), &error) {
                eprintln!("{line}");
            }
            // `failure_lines` names the log whenever it has a failure to name.
            (1, EndReason::Error, failure.is_some())
        }
    };
    // Children first: a child is the parent's to clean up, and a driver that the
    // process exited before was a `session.end` hook that never ran. A child whose
    // own teardown could not be recorded is the run's record being short too.
    let child_failure = started_children.shutdown().await;
    session.end(reason).await;
    // `end` writes too — a hook that fails while tearing down appends
    // `plugin.error` — so a sink that took everything until now can fail here,
    // after the lines above were already decided. The exit code is the last
    // place a run can still say its record is short.
    let parent_failure = session.log_failure();
    // Only the parent's own failure can have been named above: a child's teardown
    // runs after the branch that reports the turn.
    Ok(report_teardown_failure(
        parent_failure.as_ref().or(child_failure.as_ref()),
        named && parent_failure.is_some(),
        code,
    ))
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
/// Returns the verdicts `Session::resume` has to report, whether this run may
/// rewrite the file an earlier one wrote them to, and whether this pass left a
/// record it could not settle.
fn reconcile(locked: &LockedDir) -> (Vec<Reaped>, bool, bool) {
    let (mut left_behind, rewrite) = pending_outcomes(locked.pending_reaped());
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
        if rewrite && let Err(error) = locked.remember_reaped(&left_behind) {
            // A store that cannot take one verdict cannot take the rest either.
            // The pass stops here so the records it has not reached are left on
            // disk for the next resume, instead of being settled into nothing.
            unstoreable = true;
            eprintln!(
                "warning: what the resume found running could not be stored: {error}; \
                 the records not yet reached were left for the next resume"
            );
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    });
    // A record that could not be reconciled names a command that may still be
    // running. The resume goes on, but the person is told rather than left with a
    // workspace something might still be writing to.
    for line in &found.failed {
        eprintln!("warning: {line}");
    }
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
    // file.
    (
        left_behind.into_iter().map(|(reaped, _)| reaped).collect(),
        rewrite,
        unsettled,
    )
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
fn pending_outcomes(pending: Result<Vec<Pending>, StoreError>) -> (Vec<Pending>, bool) {
    match pending {
        Ok(outcomes) => (outcomes, true),
        Err(error) => {
            eprintln!("warning: what an earlier resume found running could not be read: {error}");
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
    }
}

/// What to say when a turn failed.
///
/// A log failure outranks the model's, and is said even when the frontend already
/// rendered the model error: a reply that was not recorded is the thing the
/// person can still act on, and silence about it makes the session look saved.
fn failure_lines(told: bool, log_failure: Option<&SinkError>, error: &Error) -> Vec<String> {
    if let Some(failure) = log_failure {
        return log_failure_lines(failure);
    }
    if told {
        return Vec::new();
    }
    vec![
        format!("error: {error}"),
        "  hint: run it again with `--events jsonl` to see the log".to_owned(),
    ]
}

/// Store the prompt this run will send, or refuse to run.
///
/// The log records the prompt's hash, so a prompt that is not stored leaves a
/// record that cannot be resolved or reproduced later. Failing here leaves the
/// session with no committed event, which is a session that never started.
pub(crate) fn store_prompt(open: &OpenSession, prompt: &str) -> Result<(), Fail> {
    open.write_blob(prompt.as_bytes())
        .map(|_| ())
        .map_err(|error| {
            Fail::new(
                format!("the system prompt could not be stored: {error}"),
                format!(
                    "check that {} is writable, then run it again",
                    open.dir().display()
                ),
            )
        })
}

/// What to say about a log whose last record did not parse.
///
/// A torn final record is dropped rather than guessed at, but the run says so: a
/// session that quietly lost its last command is worse than a noisy one.
fn torn_log_warning(dropped: u64) -> Option<String> {
    (dropped > 0)
        .then(|| format!("{dropped} bytes at the end of the log were incomplete and were dropped"))
}

/// The task text, from the arguments or from stdin.
fn read_task(task: Task) -> Result<String, Fail> {
    let text = match task {
        Task::Missing => {
            return Err(Fail::new(
                "`run` needs a task",
                "pass the task, or `-` to read it from stdin",
            ));
        }
        Task::Text(text) => text,
        Task::Stdin => {
            let mut text = String::new();
            std::io::stdin()
                .read_to_string(&mut text)
                .map_err(|error| {
                    Fail::new(
                        format!("stdin could not be read: {error}"),
                        "pass the task as an argument instead",
                    )
                })?;
            text
        }
    };
    if text.trim().is_empty() {
        return Err(Fail::new(
            "the task is empty",
            "pass a task, or `-` to read it from stdin",
        ));
    }
    Ok(text)
}

/// The final assistant text, on stdout, where a script can read it.
fn print_answer(session: &Session, before: usize, sink: &StreamSink) {
    if let Some(answer) =
        answer_since(&session.messages(), before).filter(|answer| !answer.is_empty())
    {
        // Through the writer, not around it: progress still queued is drawn by
        // the thread that owns the stream, and the answer belongs after it.
        sink.answer(answer);
    }
}

/// The answer the turn that started at `before` produced, if it produced one.
///
/// `turn_answer` reads a turn out of a transcript by looking for its user
/// message, which a hook that stops a turn at `TurnStart` never commits: the
/// scan then covers the previous turn and prints its answer as this one's. The
/// transcript's own position is the only account of what this turn added.
fn answer_since(messages: &[Message], before: usize) -> Option<String> {
    turn_answer(messages.get(before..).unwrap_or_default())
}

/// The newest assistant text in the turn the transcript ends in.
///
/// The scan starts after the last user message, not at the start of the
/// transcript: a resume restores the answers of every earlier turn, so searching
/// the whole thing would print the previous turn's answer when this turn's
/// request was cancelled before it replied. A turn can have several assistant
/// messages — one per tool round — and the newest is the one the model settled
/// on. A turn with no user message at all is scanned whole, which is only what
/// `start` produces before the task is sent.
fn turn_answer(messages: &[Message]) -> Option<String> {
    let turn = messages
        .iter()
        .rposition(|message| matches!(message, Message::User { .. }))
        .map_or(0, |last_user| last_user + 1);
    messages[turn..]
        .iter()
        .rev()
        .find_map(|message| match message {
            Message::Assistant { content, .. } => Some(content.clone()),
            _ => None,
        })
}

/// The per-plugin hook timeouts, from `plugin.<id>.hook_timeout_s`.
///
/// Seconds, and at least one: a zero would turn every hook into an instant timeout,
/// which is a plugin quietly switched off. A plugin that should not run hooks at
/// all is one whose settings say `disabled`.
pub(crate) fn hook_timeouts(
    plugin: &BTreeMap<String, Map<String, Value>>,
) -> BTreeMap<String, Duration> {
    plugin
        .iter()
        .filter_map(|(id, settings)| {
            let seconds = settings.get("hook_timeout_s")?.as_u64()?;
            Some((id.clone(), Duration::from_secs(seconds.max(1))))
        })
        .collect()
}

/// Start the socket a session's plugin commands answer on, when it hosts any.
///
/// A session with no commands gets no socket and no `PATH` entry: there would be
/// nothing to find and nothing to talk to, and an empty directory on `PATH` is
/// one more thing for a shell to search.
fn start_dispatcher(
    session: Option<SessionId>,
    bin: Option<std::path::PathBuf>,
    commands: &[RegisteredCommand],
    emitter: Emitter,
    handle: Option<Arc<dyn SessionHandle>>,
) -> Result<Option<Arc<Dispatcher>>, Fail> {
    if commands.is_empty() {
        return Ok(None);
    }
    let dispatcher = Dispatcher::start(session, bin, commands, emitter, handle)
        .map_err(|error| Fail::new(error.problem(), error.hint()))?;
    // A command hidden behind another binary of the same name is worth knowing
    // about and not worth refusing: the shell decides which one it runs, and it
    // runs the first on `PATH`, which is the shim.
    for warning in dispatcher.warnings() {
        eprintln!("servo: {warning}");
    }
    Ok(Some(Arc::new(dispatcher)))
}

/// `servo run --cmd <name> [args…]`: one plugin command, run in a session of its
/// own.
///
/// This is the same path a shim takes, minus the session: the dispatcher is
/// started for this process alone, so a command can be tried without a `run`
/// beside it, and its output reaches the terminal the way it would from a shell.
pub(crate) async fn command(argv: Vec<String>) -> Result<u8, Fail> {
    let Some((name, rest)) = argv.split_first() else {
        return Err(Fail::new(
            "`run --cmd` needs the name of a command",
            "try `servo plugin ls` to see what this build hosts",
        ));
    };
    let name = name.clone();
    let rest = rest.to_vec();
    // The plugin settings alone: `--cmd` runs one command and never asks a model
    // anything, so a machine with no endpoint configured can still try one.
    let plugins = app::load_plugins()?;
    let emitter = Emitter::new(Arc::new(DiscardEvents));
    // `run --cmd` is a command with no session behind it, so a command that asks
    // for a child is told there is no session to ask.
    let dispatcher = start_dispatcher(None, None, plugins.commands(), emitter, None)?;
    // A build that hosts no commands at all has not found this name either, and a
    // shell beside `servo run --cmd` has to see the same status either way: an
    // unknown command is 127 whether or not something else was installed.
    let Some(dispatcher) = dispatcher else {
        eprintln!("servo: `{name}` is not a command this session hosts");
        eprintln!("servo: try `servo plugin ls` to see what this build hosts");
        return Ok(Refusal::UnknownCommand.exit_code() as u8);
    };
    let client = shim::Client::of(&dispatcher);
    // The client is blocking, and the session answering it is a task on this
    // runtime: blocking the thread it needs would wait forever.
    let outcome = tokio::task::spawn_blocking(move || client.call(&name, &rest))
        .await
        .map_err(|_| {
            Fail::new(
                "the command runner did not finish",
                "this is a bug in servo",
            )
        })?;
    match outcome {
        // The same rule as a shim: a command's code is its low byte, so `run
        // --cmd` exits with what the shell beside it would have seen.
        Ok(code) => Ok(code.rem_euclid(256) as u8),
        Err(error) => {
            error.print();
            Ok(error.code())
        }
    }
}

/// How a log the sink would not take is put to the person running it.
fn log_failure_lines(failure: &SinkError) -> Vec<String> {
    vec![
        format!("error: the session log could not be written: {failure}"),
        "  hint: check that the session directory is writable, then run it again".to_owned(),
    ]
}

/// Report a log failure the run has not already named, and leave a nonzero code.
///
/// Only teardown can latch a failure this late: everything the turn wrote was
/// reported by the branch that saw it fail. A run whose turn succeeded still has
/// to say its last events were lost, because otherwise it exits 0 over a log
/// missing the `session.ended` a resume reads.
fn report_teardown_failure(failure: Option<&SinkError>, named: bool, code: u8) -> u8 {
    match failure {
        Some(failure) if !named => {
            for line in log_failure_lines(failure) {
                eprintln!("{line}");
            }
            code.max(1)
        }
        _ => code,
    }
}

fn exit_code(turn: Turn) -> u8 {
    match turn.reason {
        TurnReason::Completed => 0,
        TurnReason::Interrupted => 3,
        TurnReason::Error => 1,
        // A plugin stopping a turn on purpose is not a failure: it ended the turn
        // and said why, and the reason is on the turn in the log.
        TurnReason::Stopped => 0,
    }
}

/// Turn the first Ctrl-C into a cancel and the second into a hard exit.
///
/// The loop unwinds on the token, which is what gives the tool's process group
/// its chance to be signalled; a person pressing Ctrl-C twice does not want to
/// wait for that.
fn watch_interrupt(cancel: CancellationToken) {
    tokio::spawn(async move {
        let mut seen = false;
        #[cfg(unix)]
        let mut signals = {
            use tokio::signal::unix::{SignalKind, signal};
            match signal(SignalKind::interrupt()) {
                Ok(signals) => signals,
                Err(_) => return,
            }
        };
        loop {
            #[cfg(unix)]
            let arrived = signals.recv().await.is_some();
            #[cfg(not(unix))]
            let arrived = tokio::signal::ctrl_c().await.is_ok();
            if !arrived {
                return;
            }
            if seen {
                std::process::exit(3);
            }
            seen = true;
            cancel.cancel();
        }
    });
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io;

    use servo_core::{BLOBS_DIR, NewSession, SessionStore, SinkError};
    use servo_plugin_api::{Error, Reaped};

    use super::{
        Pending, StoreError, answer_since, failure_lines, merge_verdict, pending_outcomes,
        report_teardown_failure, store_prompt, torn_log_warning, turn_answer,
    };
    use servo_protocol::Message;

    /// The sink already showed the model error; the storage failure still has to
    /// be named, because it is the one that changes what the log holds.
    #[test]
    fn a_latched_log_failure_is_reported_distinctly_from_a_model_error() {
        let failure = SinkError::new(io::ErrorKind::StorageFull, "no space left on device");
        let error = Error::Other("the model failed".to_owned());

        let lines = failure_lines(true, Some(&failure), &error);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[0].contains("the session log could not be written"),
            "{lines:?}"
        );
        assert!(lines[0].contains("no space left on device"), "{lines:?}");
        assert!(!lines[0].contains("the model failed"), "{lines:?}");

        // Without a log failure, a model error the sink already rendered is not
        // repeated, and one it did not render still is.
        assert!(failure_lines(true, None, &error).is_empty());
        let lines = failure_lines(false, None, &error);
        assert!(lines[0].contains("the model failed"), "{lines:?}");
    }

    #[test]
    fn a_whole_log_says_nothing() {
        assert_eq!(torn_log_warning(0), None);
    }

    /// Resuming restores earlier turns, so a request cancelled before it replied
    /// leaves the previous answer in the transcript. Printing it would report the
    /// old turn as this task's output.
    #[test]
    fn a_turn_with_no_reply_prints_nothing_of_the_previous_one() {
        let transcript = [
            Message::user("the earlier question"),
            Message::assistant("the earlier answer"),
            Message::user("the question that was cancelled"),
        ];
        assert_eq!(turn_answer(&transcript), None);
    }

    /// A turn can reply between tool rounds; the last assistant message is the one
    /// the model settled on.
    #[test]
    fn the_newest_answer_of_the_current_turn_is_the_one_printed() {
        let transcript = [
            Message::user("the earlier question"),
            Message::assistant("the earlier answer"),
            Message::user("the current question"),
            Message::assistant("a reply before a tool"),
            Message::assistant("the final reply"),
        ];
        assert_eq!(
            turn_answer(&transcript).as_deref(),
            Some("the final reply"),
            "the newest answer within the turn, not the previous turn's"
        );
    }

    /// A turn a hook stopped before the input was committed added nothing, and the
    /// transcript's newest answer is still the previous turn's.
    #[test]
    fn a_turn_that_added_no_messages_prints_nothing() {
        let transcript = [
            Message::user("the earlier question"),
            Message::assistant("the earlier answer"),
        ];
        assert_eq!(answer_since(&transcript, transcript.len()), None);
    }

    /// The answer is read from what this turn added, not from the whole
    /// transcript.
    #[test]
    fn only_the_answer_this_turn_added_is_printed() {
        let transcript = [
            Message::user("the earlier question"),
            Message::assistant("the earlier answer"),
            Message::user("the current question"),
            Message::assistant("the current answer"),
        ];
        assert_eq!(
            answer_since(&transcript, 2).as_deref(),
            Some("the current answer")
        );
    }

    /// `session.end` can be the first write the sink refuses, which makes the exit
    /// code the only place the run can still report it.
    #[test]
    fn a_log_failure_only_teardown_hit_still_fails_the_run() {
        let failure = SinkError::new(io::ErrorKind::StorageFull, "no space left on device");
        assert_eq!(report_teardown_failure(Some(&failure), false, 0), 1);
        // A run that was interrupted for another reason keeps its own code: the
        // record being short does not turn a signal into an error.
        assert_eq!(report_teardown_failure(Some(&failure), false, 3), 3);
    }

    #[test]
    fn a_log_failure_the_run_already_named_is_not_reported_twice() {
        let failure = SinkError::new(io::ErrorKind::StorageFull, "no space left on device");
        assert_eq!(report_teardown_failure(Some(&failure), true, 1), 1);
        assert_eq!(report_teardown_failure(None, false, 0), 0);
    }

    #[test]
    fn a_torn_tail_is_reported_with_what_it_cost() {
        let warning = torn_log_warning(17).expect("a warning");
        assert!(warning.starts_with("17 bytes"), "{warning}");
        assert!(warning.contains("dropped"), "{warning}");
    }

    /// A session whose blob directory a regular file occupies, so no prompt can
    /// be stored in it.
    fn open_with_a_blocked_blob_dir() -> (tempfile::TempDir, servo_core::OpenSession) {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        let open = store
            .create(NewSession {
                cwd: dir.path().to_string_lossy().into_owned(),
                model: "gpt-5".to_owned(),
                provider: "openai".to_owned(),
                api: "chat-completions".to_owned(),
                servo_version: "0.1.0".to_owned(),
            })
            .expect("a session");
        let blobs = open.dir().join(BLOBS_DIR);
        if blobs.is_dir() {
            fs::remove_dir_all(&blobs).expect("remove the blob directory");
        }
        fs::write(&blobs, b"not a directory").expect("block the blob path");
        (dir, open)
    }

    #[test]
    fn a_prompt_that_cannot_be_stored_fails_the_run() {
        let (_dir, open) = open_with_a_blocked_blob_dir();
        let error =
            store_prompt(&open, "the system prompt").expect_err("the blob cannot be written");
        assert!(
            error
                .to_string()
                .contains("system prompt could not be stored"),
            "{error}"
        );
    }

    #[test]
    fn a_stored_prompt_reads_back() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        let open = store
            .create(NewSession {
                cwd: dir.path().to_string_lossy().into_owned(),
                model: "gpt-5".to_owned(),
                provider: "openai".to_owned(),
                api: "chat-completions".to_owned(),
                servo_version: "0.1.0".to_owned(),
            })
            .expect("a session");
        store_prompt(&open, "the system prompt").expect("stored");
        let stored = fs::read_dir(open.dir().join(BLOBS_DIR))
            .expect("the blob directory")
            .next()
            .expect("one blob")
            .expect("a blob entry");
        assert_eq!(
            fs::read(stored.path()).expect("the blob"),
            b"the system prompt"
        );
    }

    fn new_session(cwd: &str) -> NewSession {
        NewSession {
            cwd: cwd.to_owned(),
            model: "gpt-5".to_owned(),
            provider: "openai".to_owned(),
            api: "chat-completions".to_owned(),
            servo_version: "0.1.0".to_owned(),
        }
    }

    /// A created session that has logged one event, which is also what writes the
    /// index a resume reads before its log.
    fn indexed_session(store: &SessionStore) -> (servo_protocol::SessionId, std::path::PathBuf) {
        let open = std::sync::Arc::new(store.create(new_session("/work")).expect("a session"));
        let id = open.meta().id.clone();
        let session_dir = open.dir().to_path_buf();
        let events = open.sink(std::sync::Arc::new(servo_core::DiscardEvents));
        events
            .write(servo_protocol::Event::committed(
                1,
                "2026-12-09T10:00:00.000Z",
                servo_protocol::EventPayload::UserMessage {
                    msg_id: servo_protocol::MsgId::from("msg_1"),
                    content: vec![servo_protocol::ContentPart::Text {
                        text: "hello".to_owned(),
                    }],
                },
            ))
            .expect("publish the index");
        drop(events);
        drop(open);
        (id, session_dir)
    }

    /// The record the executor settled is gone from `run/`, so the file is the
    /// only account of it until `Session::resume` commits the outcome. A resume
    /// that never got that far leaves the next one to apply it.
    #[test]
    fn an_outcome_this_process_could_not_commit_comes_back_to_the_next_resume() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        let (id, _session_dir) = indexed_session(&store);
        let reaped = vec![
            (
                Reaped::Stopped { pid: 4242 },
                Some("5000-0.guard".to_owned()),
            ),
            (Reaped::Gone, None),
        ];
        store
            .open_locked(&id)
            .expect("the lock")
            .remember_reaped(&reaped)
            .expect("remember");

        // The next resume takes the lock the way `sessions::resume` does, finds
        // nothing of its own to reap, and still has the lost outcome to apply.
        let next = store.open_locked(&id).expect("the lock");
        assert_eq!(
            next.pending_reaped().expect("the outcomes"),
            reaped,
            "a `Gone` verdict carries no event, so losing it would cost the note"
        );
    }

    /// An outcome file a crash tore can hold the only account of a group that is
    /// still running. It is reported and left where it is, rather than read as
    /// nothing and then replaced with what this resume happened to find, so the
    /// outcomes it might hold are not lost to a second crash either.
    #[test]
    fn an_outcome_file_that_cannot_be_read_is_kept_rather_than_replaced() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        let (id, _session_dir) = indexed_session(&store);
        let open = store.open_locked(&id).expect("the lock");

        let reaped = vec![(
            Reaped::Stopped { pid: 4242 },
            Some("5000-0.guard".to_owned()),
        )];
        open.remember_reaped(&reaped).expect("remember");
        assert_eq!(pending_outcomes(open.pending_reaped()), (reaped, true));

        let corrupt = StoreError::Corrupt {
            path: open.dir().join("reaped"),
            reason: "a torn array".to_owned(),
        };
        assert_eq!(pending_outcomes(Err(corrupt)), (Vec::new(), false));
    }

    /// An `Unverified` record is kept by the executor and reported again on every
    /// resume, so one record is one outcome and this resume's reason is the one
    /// that counts.
    #[test]
    fn a_verdict_that_is_both_pending_and_fresh_is_counted_once() {
        let mut merged: Vec<Pending> = vec![
            (
                Reaped::Unverified {
                    pid: 7,
                    reason: "still running".to_owned(),
                },
                None,
            ),
            (Reaped::Gone, None),
        ];
        merge_verdict(
            &mut merged,
            None,
            &Reaped::Unverified {
                pid: 7,
                reason: "ps could not be read".to_owned(),
            },
        );
        merge_verdict(&mut merged, None, &Reaped::Stopped { pid: 8 });
        assert_eq!(
            merged,
            [
                (Reaped::Gone, None),
                (
                    Reaped::Unverified {
                        pid: 7,
                        reason: "ps could not be read".to_owned(),
                    },
                    None,
                ),
                (Reaped::Stopped { pid: 8 }, None),
            ]
        );
    }

    /// Two records are two outcomes: only the same number is the same record,
    /// whatever the verdicts on it are.
    #[test]
    fn a_different_record_is_kept_apart() {
        let mut merged: Vec<Pending> = vec![(
            Reaped::Unverified {
                pid: 7,
                reason: "still running".to_owned(),
            },
            None,
        )];
        merge_verdict(
            &mut merged,
            None,
            &Reaped::Unverified {
                pid: 9,
                reason: "still running".to_owned(),
            },
        );
        merge_verdict(&mut merged, None, &Reaped::Stopped { pid: 8 });
        assert_eq!(merged.len(), 3, "{merged:?}");
    }

    /// A resume can save `Unverified` for a group and die before committing it,
    /// and a later resume can stop that same group. Both name one record, so the
    /// fresh verdict replaces the pending one: recovery reads one outcome, and it
    /// is the one this resume actually reached.
    #[test]
    fn a_settled_verdict_replaces_a_pending_one_for_the_same_group() {
        let mut merged: Vec<Pending> = vec![(
            Reaped::Unverified {
                pid: 42,
                reason: "the group started 3600s away from the record".to_owned(),
            },
            None,
        )];
        merge_verdict(&mut merged, None, &Reaped::Stopped { pid: 42 });
        assert_eq!(merged, [(Reaped::Stopped { pid: 42 }, None)]);
    }

    /// The reviewer's case: a pending `Unverified` names a process, and the fresh
    /// verdict that settles its record is `Gone`, which names none. Comparing pids
    /// alone kept the stale "may still be running" and discarded the fact that
    /// settled it; the record's name is what makes the two one record.
    #[test]
    fn a_fresh_verdict_replaces_a_pending_one_for_the_record_it_settled() {
        let mut merged: Vec<Pending> = vec![(
            Reaped::Unverified {
                pid: 7,
                reason: "still running".to_owned(),
            },
            Some("4242-0.guard".to_owned()),
        )];

        // A verdict on another record is another fact, even though it is also
        // `Gone` and this run has already settled its one record.
        merge_verdict(&mut merged, Some("4242-1.guard"), &Reaped::Gone);
        assert_eq!(merged.len(), 2, "{merged:?}");

        merge_verdict(&mut merged, Some("4242-0.guard"), &Reaped::Gone);
        assert_eq!(
            merged,
            [
                (Reaped::Gone, Some("4242-1.guard".to_owned())),
                (Reaped::Gone, Some("4242-0.guard".to_owned())),
            ],
            "the pending uncertainty is gone, not kept beside the verdict that settled it"
        );
    }

    /// A session whose log cannot be read still hands back the directory a
    /// resume reconciles before it reports the corruption.
    #[test]
    fn a_log_that_cannot_be_read_is_reported_after_reconciliation() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        let (id, session_dir) = indexed_session(&store);
        fs::write(
            session_dir.join(servo_core::EVENTS_FILE),
            b"{\"seq\":2,\"type\":\"not.an.event\"}\n",
        )
        .expect("corrupt the log");

        let locked = store.open_locked(&id).expect("the lock and the index");
        assert_eq!(locked.dir(), session_dir.as_path());
        // `run/` is reachable, which is all reconciliation needs.
        assert!(locked.run_dir().starts_with(&session_dir));
        assert!(locked.scan().is_err(), "the log is still unreadable");
    }

    /// An index that is missing as well as a corrupt log is the case the lock
    /// alone exists for: reading either would fail the resume before `run/` was
    /// settled, and the group a killed servo left running would go on writing to
    /// the workspace the resume is about to use.
    #[test]
    fn a_session_whose_index_and_log_are_both_unreadable_is_still_locked() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        let (id, session_dir) = indexed_session(&store);
        fs::write(
            session_dir.join(servo_core::EVENTS_FILE),
            b"{\"seq\":2,\"type\":\"not.an.event\"}\n",
        )
        .expect("corrupt the log");
        fs::remove_file(session_dir.join(servo_core::META_FILE)).expect("drop the index");

        let locked = store.lock_only(&id).expect("the lock alone");
        assert_eq!(locked.dir(), session_dir.as_path());
        assert_eq!(locked.run_dir(), session_dir.join(servo_core::RUN_DIR));
        // The reconciliation pass runs here, and only then does the read it
        // could not have done first report what is wrong.
        assert!(
            locked.into_session().is_err(),
            "the log is still unreadable, and the resume still says so"
        );
    }
}

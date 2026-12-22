//! `servo run`: one task, no frontend, exit codes as the spec defines them.

use std::io::Read;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use servo_agent_core::{
    Attachment, AttachmentError, MAX_ATTACHMENT_BYTES, PARTS_CAPABILITIES_HINT, ReasoningProfile,
};
use servo_agent_core::{ConfigOverride, TuiConfig};
use servo_agent_core::{LockedDir, NewSession, Session, SinkError, StoreError, wake_prompt};
use servo_agent_plugin_budgeting::{PLUGIN_ID, UNCHECKABLE_PREFIX, UNPRICED_COST_SUFFIX};
use servo_agent_sdk::Reaped;
use servo_agent_sdk::StoppedBy;
use servo_agent_sdk::signals::SignalWatcher;
use servo_agent_sdk::{BackgroundProcesses, CommandLevel};
use servo_agent_sdk::{EndReason, Error};
use servo_agent_sdk::{Message, TurnReason, WorktreeChoice};
use tokio_util::sync::CancellationToken;

use crate::app;
use crate::args::{Access, Fail, RunArgs, Task};
use crate::assemble::{self, Opening};

use crate::logging::LoggingCell;
use crate::sessions;
use crate::sink::{Mode, StreamSink};
use crate::style;
use crate::telemetry::TelemetryCell;

use crate::version::VERSION as SERVO_VERSION;
use crate::worktree::{Placement, Worktrees};

/// The level a run shows: the flag when it was given, and `tui.bash_verbosity` when it
/// was not.
///
/// The flag's own default is not a third answer. `--bash-verbosity description` and no
/// flag at all are different requests, and only the first of them outranks the
/// setting the terminal surface reads from the same file.
fn command_level(flag: Option<CommandLevel>, tui: &TuiConfig) -> CommandLevel {
    flag.unwrap_or(tui.bash_verbosity)
}

/// Run one task and return the exit code it earned.
pub(crate) async fn run(
    args: RunArgs,
    access: Access,
    overrides: Vec<ConfigOverride>,
) -> Result<u8, Fail> {
    let RunArgs {
        task,
        json,
        no_stream,
        quiet,
        commands,
        model,
        effort,
        resume,
        approve,
        worktree,
        attach,
    } = args;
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
    let Opening {
        store,
        cwd,
        locked,
        left_behind,
        rewrite,
        unsettled,
        recovery,
        skipped,
        descendants,
    } = assemble::opening_without_blocking(resume, None)
        .await
        .map_err(crate::assemble::OpenError::into_fail)?;
    // The newest session may be one the store could not read, and continuing an
    // older conversation without a word would look like the newest one resumed.
    for line in &skipped {
        eprintln!("{}", style::stderr(format_args!("warning: {line}")));
    }
    // What the reconciliation could not settle is a command that may still be
    // writing to this workspace. It is said here rather than inside the pass so a
    // frontend that draws its own screen can put it where it belongs.
    for line in &recovery {
        eprintln!("{}", style::stderr(format_args!("warning: {line}")));
    }
    let resuming = locked.is_some();
    let task = read_task(task)?;
    // Read and checked before a session is made for them, like the task: a file
    // that cannot be sent ends the run with nothing stored under its name.
    let attachments = read_attachments(&attach)?;

    // The index is read and the log repaired here, on the same lock the
    // reconciliation above held. This is where an unreadable log or a directory
    // that cannot be identified fails the resume, and it now fails it after the
    // command a killed servo left running has been settled. The index the log
    // rebuilds is what decides the endpoint below: where the log recorded a model
    // change that the index write dropped, a resume must not prepare the endpoint
    // the log says was left behind.
    let (stored, torn) = match locked {
        Some(locked) => {
            let (open, warning) =
                assemble::scan(locked).map_err(crate::assemble::OpenError::into_fail)?;
            (Some(open), warning)
        }
        None => (None, None),
    };

    // A torn final record is dropped rather than guessed at, but the run says so:
    // a session that quietly lost its last command is worse than a noisy one.
    if let Some(warning) = torn {
        eprintln!("{}", style::stderr(format_args!("warning: {warning}")));
    }

    let spec = assemble::spec(model.as_deref(), stored.as_ref());
    let stored_cwd = stored.as_ref().map(|open| open.meta().cwd);
    let prepared = assemble::prepare(spec.as_deref(), stored_cwd.as_deref(), &overrides)?;
    // A resumed session keeps its workspace. A fresh one is placed only now,
    // after its task was read, so a run that ends on an empty task leaves no
    // checkout behind. git runs on the blocking pool, off the runtime's thread.
    let prepared = if resuming {
        prepared
    } else {
        let spec = spec.clone();
        let (prepared, lines) = tokio::task::spawn_blocking(move || {
            placed(prepared, &worktree, access, |path| {
                assemble::prepare(spec.as_deref(), Some(path), &overrides)
            })
        })
        .await
        .map_err(|error| {
            Fail::new(
                format!("the run's worktree could not be settled: {error}"),
                "this is a servo bug; run it again with `--no-worktree`",
            )
        })??;
        if !quiet {
            for line in &lines {
                eprintln!("{}", style::stderr(line));
            }
        }
        prepared
    };
    let workspace = assemble::workspace(stored_cwd, &prepared, &cwd);
    check_declared_parts(
        &prepared.config.reasoning_profile(&prepared.config.model),
        &prepared.config.model.provider,
        &prepared.config.model.id,
        &attachments,
    )?;
    for warning in prepared.plugins.warnings() {
        eprintln!("{}", style::stderr(format_args!("warning: {warning}")));
    }

    let open = match stored {
        Some(open) => open,
        None => store
            .create(NewSession {
                cwd: workspace.clone(),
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

    let commands = command_level(commands, &prepared.config.tui);

    let sink = Arc::new(StreamSink::new(
        if json {
            Mode::Jsonl
        } else {
            Mode::Human { quiet, commands }
        },
        !no_stream,
        prepared.hint_context(),
        &prepared.config.tui.theme,
    ));
    let built = assemble::build(assemble::Request {
        store,
        open,
        prepared,
        workspace,
        resuming,
        left_behind,
        rewrite,
        unsettled,
        descendants,
        params,
        effort,
        asks: false,
        owner_questions: false,
        approve,
        forward: sink.clone(),
        telemetry: TelemetryCell::new(),
        logging: LoggingCell::new(),
        policy: servo_agent_core::ProjectConfigPolicy::RequireTrust,
    })
    .await?;
    for warning in &built.warnings {
        eprintln!("{}", style::stderr(format_args!("warning: {warning}")));
    }
    for warning in &built.shadowed {
        eprintln!("{}", style::stderr(format_args!("servo: {warning}")));
    }
    let mut session = built.session;
    let started_children = built.children;
    let refresh = built.refresh;

    let cancel = CancellationToken::new();
    watch_interrupt(cancel.clone());

    // A background job armed with `job wake` can wake this headless run into a
    // developer turn too. The listener is installed before the first turn so a job
    // that settles while it runs is already heard. The guard clears it on every
    // exit from this function, including a panic while a turn or teardown runs.
    let (wake_tx, mut wake_rx) = tokio::sync::mpsc::unbounded_channel();
    let background = session.background();
    let _wake_listener = background
        .as_ref()
        .map(|background| WakeListenerGuard(Arc::clone(background)));
    if let Some(background) = &background {
        background.set_wake_listener(Some(Arc::new(move |event| {
            let _ = wake_tx.send(event);
        })));
    }

    // The session is over either way, so `session.end` hooks run on both paths: a
    // plugin that wrote a file at `session.start` cleans it up here, and only the
    // reason tells it why. `run` drives one task to completion: its first turn may
    // arm jobs, and settled jobs may wake it for developer turns before it ends.
    let mut next_input = Some(task);
    let mut next_attachments = Some(attachments);
    let mut outcome = (0, EndReason::Completed, false);
    loop {
        let (input, turn_attachments, wake) = match next_input.take() {
            Some(input) => (input, next_attachments.take().unwrap_or_default(), None),
            None => match next_wake(
                &mut wake_rx,
                background.as_ref().is_some_and(|b| b.has_pending_wake()),
                &cancel,
            )
            .await
            {
                Wake::Event(event) => {
                    let trigger = event.trigger();
                    (wake_prompt(&event), Vec::new(), Some(trigger))
                }
                Wake::Cancelled => {
                    outcome = (3, EndReason::Interrupted, false);
                    break;
                }
                Wake::Closed => break,
            },
        };
        // Where this turn starts, so its answer is the one printed: a turn a hook
        // stopped before the input was committed adds nothing, and the newest
        // assistant message is then the previous turn's.
        let before = session.messages().len();
        let result = match wake {
            Some(trigger) => session.send_developer(&input, Some(trigger), &cancel).await,
            None => session.send_with(&input, turn_attachments, &cancel).await,
        };
        match result {
            Ok(turn) => {
                if !json {
                    print_answer(&session, before, &sink);
                }
                for line in stop_lines(turn.reason, turn.stopped_by.as_ref()) {
                    eprintln!("{line}");
                }
                let reason = end_reason(turn.reason);
                outcome = (
                    exit_code(turn.reason, turn.stopped_by.as_ref()),
                    reason,
                    false,
                );
                // Only a turn that finished of its own accord leaves the session
                // waiting for another wake. A stop, an interrupt and a failure all
                // leave the loop with the outcome that turn earned.
                if turn.reason != TurnReason::Completed || cancel.is_cancelled() {
                    break;
                }
            }
            Err(error) => {
                if sink.streamed() {
                    sink.break_line();
                }
                let failure = session.log_failure();
                for line in failure_lines(sink.told(), failure.as_ref(), &error) {
                    eprintln!("{line}");
                }
                // `failure_lines` names the log whenever it has a failure to name.
                outcome = (1, EndReason::Error, failure.is_some());
                break;
            }
        }
    }
    if let Some(background) = &background {
        background.set_wake_listener(None);
    }
    let (code, reason, named) = outcome;
    // Children first: a child is the parent's to clean up, and a driver that the
    // process exited before was a `session.end` hook that never ran. A child whose
    // own teardown could not be recorded is the run's record being short too.
    let child_failure = started_children.shutdown().await;
    // Ending the session stops the commands it hosts before it lets go of the
    // writer, so a command still running gets to record its `finished`; one that
    // would not stop is this run's record being short too.
    let stopping = session.end(reason).await.err().or(child_failure);
    // After the answer and the teardown, so the fetch never holds up a turn.
    assemble::settle_refresh(refresh).await;
    // `end` writes too — a hook that fails while tearing down appends
    // `plugin.error` — so a sink that took everything until now can fail here,
    // after the lines above were already decided. The exit code is the last
    // place a run can still say its record is short.
    let parent_failure = session.log_failure();
    // Only the parent's own failure can have been named above: a child's teardown
    // runs after the branch that reports the turn.
    Ok(report_teardown_failure(
        parent_failure.as_ref(),
        stopping.as_ref(),
        named && parent_failure.is_some(),
        code,
    ))
}

/// The session a fresh run works in, and what to tell the person about where.
///
/// The source directory's config decides, from the flag or `worktree.auto`;
/// when a worktree is made, `prepare_in` prepares the session again there, so its
/// project config is the worktree's. A worktree whose own config `prepare_in`
/// then refuses (an untrusted project, a model this run cannot resolve there) is
/// discarded rather than left on disk for the next run to find and leave a
/// second one beside: nothing about the worktree survives a step after it
/// failing, since `git worktree add` is the one step this can cleanly retry.
fn placed(
    prepared: app::Prepared,
    choice: &WorktreeChoice,
    access: Access,
    prepare_in: impl FnOnce(&str) -> Result<app::Prepared, Fail>,
) -> Result<(app::Prepared, Vec<String>), Fail> {
    let worktrees = Worktrees::of(&prepared)?;
    match worktrees.for_run(choice, access, &prepared.cwd)? {
        Placement::Kept(note) => Ok((prepared, note.into_iter().collect())),
        Placement::Made(made) => {
            let workspace = made.workspace()?.to_owned();
            match prepare_in(&workspace) {
                Ok(next) => Ok((next, made.lines())),
                Err(error) => {
                    worktrees.discard(&prepared.cwd, &made.created);
                    Err(error)
                }
            }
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
/// Returns the verdicts `Session::resume` has to report, whether this run may
/// rewrite the file an earlier one wrote them to, whether this pass left a record
/// it could not settle, and what could not be done about any of it.
pub(crate) fn reconcile(locked: &LockedDir) -> (Vec<Reaped>, bool, bool, Vec<String>) {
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
            recovery.push(format!(
                "what the resume found running could not be stored: {error}; \
                 the records not yet reached were left for the next resume"
            ));
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    });
    // A record that could not be reconciled names a command that may still be
    // running. The resume goes on, but the person is told rather than left with a
    // workspace something might still be writing to.
    recovery.extend(found.failed.iter().cloned());
    let service = Arc::new(servo_agent_core::Background::new(
        Arc::new(servo_agent_core::LocalExecutor::new()),
        Vec::new(),
        std::time::Duration::from_secs(2),
        locked.dir(),
    ));
    let background = service.reconcile();
    for outcome in &background.reaped {
        // Each background verdict is its own fact: `merge_verdict` collapses
        // unnamed `Gone` outcomes, so give every fresh one a distinct marker
        // that cannot collide with the last encoded pending list.
        let marker = format!("{BACKGROUND_RECORD_PREFIX}{}", background_pending.len());
        merge_verdict(&mut background_pending, Some(&marker), outcome);
    }
    for job in &background.unverified {
        recovery.push(format!(
            "background job {} may still be running: {}",
            job.id, job.reason
        ));
    }
    recovery.extend(background.failed.iter().cloned());
    if rewrite
        && !(background.reaped.is_empty() && background.failed.is_empty())
        && let Err(error) =
            locked.remember_reaped(&encode_pending(&left_behind, &background_pending))
    {
        // Background findings are not the foreground command's verdict, so a
        // sidecar write that only carries them cannot mark the foreground
        // command unsettled. The recovery line still says what could not be
        // kept for the next resume.
        recovery.push(format!(
            "what the resume found running in background jobs could not be stored: {error}"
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
    if !report.reaped.is_empty() || !report.unverified.is_empty() || !report.failed.is_empty() {
        // The live session adopts this service and reports this reconciliation:
        // reconciling again would lose the job ids and unverified statuses this
        // pass found, and reporting the verdicts here would attribute them to the
        // foreground command the tuple belongs to.
        Session::remember_background_handoff(locked.id().clone(), Arc::clone(&service), report);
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
    // file. Background outcomes travel through the handoff above instead, because
    // a background job is not the foreground command that was running.
    (
        left_behind.into_iter().map(|(reaped, _)| reaped).collect(),
        rewrite,
        unsettled,
        recovery,
    )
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
    recovery: &mut Vec<String>,
) -> (Vec<Pending>, bool) {
    match pending {
        Ok(outcomes) => (outcomes, true),
        Err(error) => {
            recovery.push(format!(
                "what an earlier resume found running could not be read: {error}"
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
fn failure_lines(told: bool, log_failure: Option<&SinkError>, error: &Error) -> Vec<String> {
    if let Some(failure) = log_failure {
        return log_failure_lines(failure);
    }
    if told {
        return Vec::new();
    }
    vec![
        style::error(error),
        style::hint("run it again with `--json` to see the log"),
    ]
}

/// What to say about a log whose last record did not parse.
///
/// A torn final record is dropped rather than guessed at, but the run says so: a
/// session that quietly lost its last command is worse than a noisy one.
pub(crate) fn torn_log_warning(dropped: u64) -> Option<String> {
    (dropped > 0)
        .then(|| format!("{dropped} bytes at the end of the log were incomplete and were dropped"))
}

/// The files `--attach` named, each read whole and checked.
fn read_attachments(paths: &[PathBuf]) -> Result<Vec<Attachment>, Fail> {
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
            format!("`{shown}` could not be read: {error}"),
            "check the path given to `--attach`",
        )
    };
    let name = path.file_name().map_or_else(
        || shown.to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let metadata = std::fs::metadata(path).map_err(unreadable)?;
    if !metadata.is_file() {
        return Err(Fail::new(
            format!("`{shown}` is not a file"),
            "`--attach` takes a file, not a directory or a device",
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
                format!(
                    "provider `{provider}` model `{model}` is declared not to accept {} input",
                    part.as_str()
                ),
                PARTS_CAPABILITIES_HINT,
            ));
        }
    }
    Ok(())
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
///
/// A reply the writer already drew as it arrived is not drawn a second time: the
/// text is on the stream, and the only thing the turn's end still owes it is the
/// end of its line. `--no-stream` is the run that never drew any of it, and that
/// one gets the whole answer here, once.
fn print_answer(session: &Session, before: usize, sink: &StreamSink) {
    if sink.streamed() {
        sink.break_line();
        return;
    }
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
/// The scan starts after the last user or developer message, not at the start
/// of the transcript: a resume restores the answers of every earlier turn, so
/// searching the whole thing would print the previous turn's answer when this
/// turn's request was cancelled before it replied. A developer wake opens a turn
/// of its own too. A turn can have several assistant messages — one per tool
/// round — and the newest is the one the model settled on. A turn with no user
/// or developer message at all is scanned whole, which is only what `start`
/// produces before the task is sent.
fn turn_answer(messages: &[Message]) -> Option<String> {
    let turn = messages
        .iter()
        .rposition(|message| matches!(message, Message::User { .. } | Message::Developer { .. }))
        .map_or(0, |last_asked| last_asked + 1);
    messages[turn..]
        .iter()
        .rev()
        .find_map(|message| match message {
            Message::Assistant { .. } => Some(message.text()),
            _ => None,
        })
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
            eprintln!("{line}");
        }
    }
    // A command that would not stop is the log missing a `command.finished`, and
    // it is said whether or not a write was already named: it is the other way a
    // run can end with a record that is short.
    if let Some(error) = stopping {
        eprintln!("{}", style::error(error));
    }
    // A failure outranks only a clean exit. `max` leaves the more specific codes
    // alone: an interrupt (3) or a budget stop (4) still says why the run ended,
    // and the failure above is already on stderr for whoever reads it.
    if log_failure.is_some_and(|_| !named) || stopping.is_some() {
        return code.max(1);
    }
    code
}

/// The exit code a turn that ended `reason` earns.
///
/// `servo run` and the headless frontend both answer through this, so a script
/// reads the same code from whichever surface a build has. A stop by the
/// budgeting plugin is its own outcome, `4`: it is the one stop a person fixes by
/// editing a limit and resuming, so a script has to tell it from a clean finish.
/// Any other plugin's stop ended the turn on purpose and exits `0`.
pub(crate) fn exit_code(reason: TurnReason, stopped_by: Option<&StoppedBy>) -> u8 {
    if budget_stop(reason, stopped_by).is_some() {
        return 4;
    }
    match reason {
        TurnReason::Completed | TurnReason::Stopped => 0,
        TurnReason::Interrupted => 3,
        TurnReason::Error => 1,
        _ => 1,
    }
}

/// What to say when the budget ended the turn: the plugin's own reason, and how to
/// go on.
///
/// These are lines in words, so `-q` and `--json` do not drop them, as they do not
/// drop a failed run's. The reason already says it is about the budget, so it is
/// the line itself rather than something prefixed to it.
pub(crate) fn stop_lines(reason: TurnReason, stopped_by: Option<&StoppedBy>) -> Vec<String> {
    let Some(stop) = budget_stop(reason, stopped_by) else {
        return Vec::new();
    };
    // A limit that was reached is raised. An uncheckable budget needs what the
    // reason names: a price for a cost cap, or a readable log.
    let hint = if stop.reason.ends_with(UNPRICED_COST_SUFFIX) {
        "set a price for the model under `providers.<id>.models.<model>.pricing` or \
         remove `budgeting.limits.cost`, then resume the session with `servo run -r`"
    } else if stop.reason.starts_with(UNCHECKABLE_PREFIX) {
        "check that the session log is readable, or remove the limits under \
         `budgeting.limits`, then resume the session with `servo run -r`"
    } else {
        "raise or remove the limit under `budgeting.limits` in your config, then resume \
         the session with `servo run -r`"
    };
    vec![style::error(&stop.reason), style::hint(hint)]
}

/// The stop the budgeting plugin made, when that is what ended the turn.
///
/// Keyed on the plugin's id and not on its prose, which is free to change. The id
/// only counts on a stopped turn: no other ending has a plugin behind it.
fn budget_stop(reason: TurnReason, stopped_by: Option<&StoppedBy>) -> Option<&StoppedBy> {
    stopped_by.filter(|stop| reason == TurnReason::Stopped && stop.plugin == PLUGIN_ID)
}

/// Clears the background wake listener when the headless run leaves, whether it
/// returns or unwinds.
struct WakeListenerGuard(Arc<servo_agent_core::Background>);

impl Drop for WakeListenerGuard {
    fn drop(&mut self) {
        self.0.set_wake_listener(None);
    }
}

enum Wake {
    Event(servo_agent_sdk::BackgroundWakeEvent),
    Cancelled,
    Closed,
}

/// Wait for the next settled background job, racing an interrupt against the
/// idle wait. A wake buffered before cancellation wins; a wait that would park
/// with nothing to deliver ends as cancelled instead of hanging Ctrl-C.
async fn next_wake(
    wake_rx: &mut tokio::sync::mpsc::UnboundedReceiver<servo_agent_sdk::BackgroundWakeEvent>,
    waiting: bool,
    cancel: &CancellationToken,
) -> Wake {
    match wake_rx.try_recv() {
        Ok(event) => Wake::Event(event),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty) if waiting => {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => Wake::Cancelled,
                event = wake_rx.recv() => event.map_or(Wake::Closed, Wake::Event),
            }
        }
        Err(_) => Wake::Closed,
    }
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

/// Turn the first termination signal into a cancel and the second into a hard
/// exit.
///
/// The loop unwinds on the token, which is what gives the tool's process group
/// its chance to be signalled; a person pressing Ctrl-C twice, or a supervisor
/// asking twice, does not want to wait for that.
fn watch_interrupt(cancel: CancellationToken) {
    let Some(mut signals) = SignalWatcher::install() else {
        return;
    };
    tokio::spawn(async move {
        let mut seen = false;
        while signals.recv().await.is_some() {
            if seen {
                std::process::exit(3);
            }
            seen = true;
            cancel.cancel();
        }
    });
}

#[cfg(test)]
mod tests;

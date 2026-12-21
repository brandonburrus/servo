//! `servo run`: one task, no frontend, exit codes as the spec defines them.

use std::io::Read;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use servo_agent_core::TuiConfig;
use servo_agent_core::{
    Attachment, AttachmentError, MAX_ATTACHMENT_BYTES, PARTS_CAPABILITIES_HINT, ReasoningProfile,
};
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
pub(crate) async fn run(args: RunArgs, access: Access) -> Result<u8, Fail> {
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
    let prepared = assemble::prepare(spec.as_deref(), stored_cwd.as_deref())?;
    // A resumed session keeps its workspace. A fresh one is placed only now,
    // after its task was read, so a run that ends on an empty task leaves no
    // checkout behind. git runs on the blocking pool, off the runtime's thread.
    let prepared = if resuming {
        prepared
    } else {
        let spec = spec.clone();
        let (prepared, lines) = tokio::task::spawn_blocking(move || {
            placed(prepared, &worktree, access, |path| {
                assemble::prepare(spec.as_deref(), Some(path))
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
fn check_declared_parts(
    profile: &ReasoningProfile,
    provider: &str,
    model: &str,
    attachments: &[Attachment],
) -> Result<(), Fail> {
    for attachment in attachments {
        let part = attachment.kind().map_err(refused)?.part();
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
            Message::Assistant { content, .. } => Some(content.clone()),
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
mod tests {
    use std::fs;
    use std::io;

    use servo_agent_core::{BLOBS_DIR, NewSession, SessionStore, SinkError, TuiConfig};
    use servo_agent_plugin_budgeting::PLUGIN_ID;
    use servo_agent_sdk::{CommandLevel, Error, Reaped, StoppedBy};

    use crate::args::Task;
    use crate::assemble::store_prompt;

    use super::{
        Pending, StoreError, Wake, answer_since, check_declared_parts, command_level,
        encode_pending, end_reason, exit_code, failure_lines, merge_verdict, next_wake,
        pending_outcomes, placed, read_attachment, read_attachments, read_task, reconcile,
        report_teardown_failure, same_pid, split_pending, stop_lines, torn_log_warning,
        turn_answer,
    };
    use servo_agent_sdk::{CallId, Message, TurnReason};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
    const PDF: &[u8] = b"%PDF-1.7\n%%EOF\n";

    /// A file in a directory of its own, named as a person would name it.
    fn file_in(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = dir.path().join(name);
        fs::write(&path, bytes).expect("the file is written");
        path
    }

    #[test]
    fn a_file_is_read_whole_and_named_by_its_file_name() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = file_in(&dir, "shot.png", PNG);

        let attachment = read_attachment(&path).expect("an image is taken");

        assert_eq!(attachment.name(), "shot.png");
        assert_eq!(attachment.bytes(), PNG);
    }

    #[test]
    fn files_are_taken_in_the_order_given_and_a_repeat_is_not_dropped() {
        let dir = tempfile::tempdir().expect("temp dir");
        let image = file_in(&dir, "shot.png", PNG);
        let pdf = file_in(&dir, "spec.pdf", PDF);

        let attachments =
            read_attachments(&[pdf.clone(), image.clone(), pdf]).expect("all are taken");

        let names: Vec<&str> = attachments.iter().map(|a| a.name()).collect();
        assert_eq!(names, ["spec.pdf", "shot.png", "spec.pdf"]);
        assert!(read_attachments(&[]).expect("none is fine").is_empty());
    }

    #[test]
    fn a_path_that_cannot_be_sent_is_refused_naming_it_and_what_to_do() {
        let dir = tempfile::tempdir().expect("temp dir");
        let missing = dir.path().join("nope.png");
        let empty = file_in(&dir, "blank.png", b"");
        let words = file_in(&dir, "notes.txt", b"just words");

        for (path, said) in [
            (missing.clone(), "could not be read"),
            (dir.path().to_path_buf(), "is not a file"),
            (empty, "is empty"),
            (words, "is not a PNG, JPEG, GIF, WebP, or PDF file"),
        ] {
            let fail = read_attachment(&path).expect_err("refused");
            assert!(fail.to_string().contains(said), "{path:?}: {fail}");
        }
        // The first bad file ends the run, so the ones after it are not read.
        let fail = read_attachments(&[missing, file_in(&dir, "shot.png", PNG)])
            .expect_err("the first is missing");
        assert!(fail.to_string().contains("nope.png"), "{fail}");
    }

    /// A path naming a huge file is refused from its size alone, so this sparse
    /// file costs nothing to make and nothing to turn away.
    #[test]
    fn a_file_over_the_limit_is_refused_before_it_is_read() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("huge.png");
        let file = fs::File::create(&path).expect("the file is made");
        file.set_len(servo_agent_core::MAX_ATTACHMENT_BYTES as u64 + 1)
            .expect("the file is extended");

        let fail = read_attachment(&path).expect_err("one byte over");

        assert!(fail.to_string().contains("32 MiB limit"), "{fail}");
    }

    #[test]
    fn a_kind_the_model_is_declared_not_to_take_is_refused_naming_the_model_and_the_key() {
        let dir = tempfile::tempdir().expect("temp dir");
        let image = read_attachment(&file_in(&dir, "shot.png", PNG)).expect("taken");
        let pdf = read_attachment(&file_in(&dir, "spec.pdf", PDF)).expect("taken");
        let text_and_images = servo_agent_core::ReasoningProfile {
            parts: Some(
                [servo_agent_core::Part::Text, servo_agent_core::Part::Image]
                    .into_iter()
                    .collect(),
            ),
            ..Default::default()
        };

        check_declared_parts(
            &text_and_images,
            "openai",
            "gpt-5",
            std::slice::from_ref(&image),
        )
        .expect("an image is declared");
        let fail = check_declared_parts(&text_and_images, "openai", "gpt-5", &[image, pdf.clone()])
            .expect_err("a pdf is not");
        let said = fail.message();
        assert!(said.contains("provider `openai` model `gpt-5`"), "{said}");
        assert!(said.contains("not to accept pdf input"), "{said}");
        assert!(said.contains("capabilities.parts"), "{said}");

        // Nothing declared takes everything, and nothing attached asks nothing.
        check_declared_parts(
            &servo_agent_core::ReasoningProfile::default(),
            "p",
            "m",
            &[pdf],
        )
        .expect("undeclared takes every kind");
        check_declared_parts(&text_and_images, "p", "m", &[]).expect("no file, no question");
    }

    /// A run with no `--bash-verbosity` shows what `tui.bash_verbosity` asked for, and a run
    /// that was given the flag shows that instead. The flag's default is not an
    /// answer of its own, so it cannot stand in for a setting nobody overrode.
    #[test]
    fn the_command_level_is_the_flag_or_the_setting_and_never_the_flag_default() {
        let configured = TuiConfig {
            bash_verbosity: CommandLevel::Output,
            ..TuiConfig::default()
        };
        assert_eq!(
            command_level(None, &configured),
            CommandLevel::Output,
            "the setting was read and then thrown away"
        );
        assert_eq!(
            command_level(Some(CommandLevel::Description), &configured),
            CommandLevel::Description
        );
    }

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
        assert_eq!(report_teardown_failure(Some(&failure), None, false, 0), 1);
        // A run that was interrupted for another reason keeps its own code: the
        // record being short does not turn a signal into an error.
        assert_eq!(report_teardown_failure(Some(&failure), None, false, 3), 3);
    }

    /// A command still running when the session ends is the log missing a
    /// `command.finished`, which is a short record whichever way the run ended.
    #[test]
    fn a_command_that_would_not_stop_fails_the_run() {
        let stopping = Error::Other("2 commands would not stop".to_owned());
        assert_eq!(report_teardown_failure(None, Some(&stopping), false, 0), 1);
        assert_eq!(
            report_teardown_failure(None, Some(&stopping), false, 3),
            3,
            "an interrupted run keeps its own code"
        );
        // Named either way: the write and the command are separate costs.
        let failure = SinkError::new(io::ErrorKind::StorageFull, "no space left on device");
        assert_eq!(
            report_teardown_failure(Some(&failure), Some(&stopping), true, 0),
            1
        );
    }

    #[test]
    fn a_log_failure_the_run_already_named_is_not_reported_twice() {
        let failure = SinkError::new(io::ErrorKind::StorageFull, "no space left on device");
        assert_eq!(report_teardown_failure(Some(&failure), None, true, 1), 1);
        assert_eq!(report_teardown_failure(None, None, false, 0), 0);
    }

    #[test]
    fn a_torn_tail_is_reported_with_what_it_cost() {
        let warning = torn_log_warning(17).expect("a warning");
        assert!(warning.starts_with("17 bytes"), "{warning}");
        assert!(warning.contains("dropped"), "{warning}");
    }

    /// A session whose blob directory a regular file occupies, so no prompt can
    /// be stored in it.
    fn open_with_a_blocked_blob_dir() -> (tempfile::TempDir, servo_agent_core::OpenSession) {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        let open = store
            .create(NewSession {
                cwd: dir.path().to_string_lossy().into_owned(),
                model: "gpt-5".to_owned(),
                provider: "openai".to_owned(),
                api: "chat_completions".to_owned(),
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
                api: "chat_completions".to_owned(),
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
            api: "chat_completions".to_owned(),
            servo_version: "0.1.0".to_owned(),
        }
    }

    /// A created session that has logged one event, which is also what writes the
    /// index a resume reads before its log.
    fn indexed_session(store: &SessionStore) -> (servo_agent_sdk::SessionId, std::path::PathBuf) {
        let open = std::sync::Arc::new(store.create(new_session("/work")).expect("a session"));
        let id = open.meta().id.clone();
        let session_dir = open.dir().to_path_buf();
        let events = open.sink(std::sync::Arc::new(servo_agent_core::DiscardEvents));
        events
            .write(servo_agent_sdk::Event::committed(
                1,
                "2026-12-09T10:00:00.000Z",
                servo_agent_sdk::EventPayload::UserMessage {
                    msg_id: servo_agent_sdk::MsgId::from("msg_1"),
                    content: vec![servo_agent_sdk::ContentPart::Text {
                        text: "hello".to_owned(),
                    }],
                    steered: false,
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
        let mut recovery = Vec::new();
        assert_eq!(
            pending_outcomes(open.pending_reaped(), &mut recovery),
            (reaped, true)
        );
        assert!(
            recovery.is_empty(),
            "a file that was read has nothing to report"
        );

        let corrupt = StoreError::Corrupt {
            path: open.dir().join("reaped"),
            reason: "a torn array".to_owned(),
        };
        // The message is the frontend's to print, not this pass's: a resume that
        // found a group it cannot read has to be able to say so on the screen it
        // owns, and a line already on stderr is one it cannot place.
        let unreadable = corrupt.to_string();
        let mut recovery = Vec::new();
        assert_eq!(
            pending_outcomes(Err(corrupt), &mut recovery),
            (Vec::new(), false)
        );
        assert_eq!(
            recovery,
            vec![format!(
                "what an earlier resume found running could not be read: {unreadable}"
            )]
        );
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
            session_dir.join(servo_agent_core::EVENTS_FILE),
            b"{\"seq\":2,\"type\":\"user.message\"}\n",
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
            session_dir.join(servo_agent_core::EVENTS_FILE),
            b"{\"seq\":2,\"type\":\"user.message\"}\n",
        )
        .expect("corrupt the log");
        fs::remove_file(session_dir.join(servo_agent_core::META_FILE)).expect("drop the index");

        let locked = store.lock_only(&id).expect("the lock alone");
        assert_eq!(locked.dir(), session_dir.as_path());
        assert_eq!(
            locked.run_dir(),
            session_dir.join(servo_agent_core::RUN_DIR)
        );
        // The reconciliation pass runs here, and only then does the read it
        // could not have done first report what is wrong.
        assert!(
            locked.into_session().is_err(),
            "the log is still unreadable, and the resume still says so"
        );
    }

    /// The budgeting plugin's stop, as it reads on a turn: the plugin id and a
    /// reason, which is what the plugin writes to the log.
    fn stopped_by(plugin: &str, reason: &str) -> StoppedBy {
        StoppedBy {
            plugin: plugin.to_owned(),
            reason: reason.to_owned(),
        }
    }

    /// A turn that finished did what was asked, and a plugin that stopped one on
    /// purpose is not a failure either: it ended the turn and said why, and the
    /// reason is on the turn in the log. Only the budget is a different outcome,
    /// because a script that wants to resume after raising a limit needs to tell
    /// it apart.
    #[test]
    fn a_turn_that_finished_or_was_stopped_by_another_plugin_exits_clean() {
        assert_eq!(exit_code(TurnReason::Completed, None), 0);
        assert_eq!(
            exit_code(
                TurnReason::Stopped,
                Some(&stopped_by("curfew", "quiet hours"))
            ),
            0
        );
    }

    /// A signal and a model error are different outcomes, and a script wrapping
    /// `servo run` tells them apart by the code rather than by its stderr.
    #[test]
    fn an_interrupted_turn_exits_three_and_a_failed_one_exits_one() {
        assert_eq!(exit_code(TurnReason::Interrupted, None), 3);
        assert_eq!(exit_code(TurnReason::Error, None), 1);
    }

    /// A budget that ran out is reserved exit 4, so a script can tell "raise the
    /// limit and resume" from a failure and from a clean finish.
    #[test]
    fn a_turn_the_budget_stopped_exits_four() {
        let reached = stopped_by(PLUGIN_ID, "budget reached: 2 of 2 requests");
        assert_eq!(exit_code(TurnReason::Stopped, Some(&reached)), 4);
    }

    /// A budget that could not be read at all stops the turn the same way, and it
    /// is the same outcome to a script: nothing ran, and a person has to act.
    #[test]
    fn a_turn_the_budget_could_not_check_exits_four_too() {
        let unreadable = stopped_by(
            PLUGIN_ID,
            "budget cannot be checked: could not read events.jsonl: denied",
        );
        assert_eq!(exit_code(TurnReason::Stopped, Some(&unreadable)), 4);
    }

    /// The plugin's name on a turn that ended another way is no stop: only a turn
    /// that ended `Stopped` is the plugin's doing.
    #[test]
    fn the_budgeting_name_only_means_something_on_a_stopped_turn() {
        let budget = stopped_by(PLUGIN_ID, "budget reached: 2 of 2 requests");
        assert_eq!(exit_code(TurnReason::Error, Some(&budget)), 1);
        assert_eq!(exit_code(TurnReason::Interrupted, Some(&budget)), 3);
        assert_eq!(exit_code(TurnReason::Completed, Some(&budget)), 0);
        assert_eq!(
            exit_code(TurnReason::Stopped, None),
            0,
            "a stop that names no plugin is nobody's budget"
        );
    }

    /// A budget stop says what was reached and how to go on, in the block a failed
    /// run ends with.
    #[test]
    fn a_budget_stop_says_what_was_reached_and_how_to_resume() {
        let reached = stopped_by(PLUGIN_ID, "budget reached: 2 of 2 requests");
        assert_eq!(
            stop_lines(TurnReason::Stopped, Some(&reached)),
            [
                "Error: budget reached: 2 of 2 requests",
                "Hint: raise or remove the limit under budgeting.limits in your config, then \
                 resume the session with servo run -r",
            ]
        );
    }

    /// The plugin's reason already says it is about the budget, so the line is the
    /// reason and not a second prefix on top of it.
    #[test]
    fn a_budget_that_could_not_be_checked_is_not_prefixed_twice() {
        let unreadable = stopped_by(
            PLUGIN_ID,
            "budget cannot be checked: could not read events.jsonl: denied",
        );
        let lines = stop_lines(TurnReason::Stopped, Some(&unreadable));
        assert_eq!(
            lines[0],
            "Error: budget cannot be checked: could not read events.jsonl: denied"
        );
        assert_eq!(lines.len(), 2, "{lines:?}");
    }

    /// Raising a limit does nothing for a budget that could not be read at all, so
    /// the hint says what does: the log, or taking the limits off.
    #[test]
    fn a_budget_that_could_not_be_checked_says_to_check_the_log_not_to_raise_a_limit() {
        let unreadable = stopped_by(
            PLUGIN_ID,
            "budget cannot be checked: could not read events.jsonl: denied",
        );
        let lines = stop_lines(TurnReason::Stopped, Some(&unreadable));
        assert_eq!(
            lines[1],
            "Hint: check that the session log is readable, or remove the limits under \
             budgeting.limits, then resume the session with servo run -r"
        );
        assert!(!lines[1].contains("raise"), "{}", lines[1]);
        assert_eq!(lines.len(), 2, "{lines:?}");
    }

    /// A cost cap with no known price is uncheckable too, but the way on is a
    /// price or removing the cap, not checking the log.
    #[test]
    fn an_unpriced_model_under_a_cost_limit_says_to_price_it_or_remove_the_cost_limit() {
        let unpriced = stopped_by(
            PLUGIN_ID,
            "budget cannot be checked: openai/mystery has no known price for budgeting.limits.cost",
        );
        let lines = stop_lines(TurnReason::Stopped, Some(&unpriced));
        assert_eq!(
            lines[1],
            "Hint: set a price for the model under providers.<id>.models.<model>.pricing or \
             remove budgeting.limits.cost, then resume the session with servo run -r"
        );
        assert!(!lines[1].contains("log"), "{}", lines[1]);
        assert!(!lines[1].contains("raise"), "{}", lines[1]);
    }

    /// A cost cap with no session model takes the same advice as a named one.
    #[test]
    fn an_unpriced_cost_cap_without_a_session_model_takes_the_same_hint() {
        let unpriced = stopped_by(
            PLUGIN_ID,
            "budget cannot be checked: no session model is known for budgeting.limits.cost",
        );
        let lines = stop_lines(TurnReason::Stopped, Some(&unpriced));
        assert_eq!(
            lines[1],
            "Hint: set a price for the model under providers.<id>.models.<model>.pricing or \
             remove budgeting.limits.cost, then resume the session with servo run -r"
        );
    }

    /// The hint follows what the plugin said and nothing else: a limit that was
    /// reached, whatever it was, is raised.
    #[test]
    fn every_budget_that_was_reached_keeps_the_raise_the_limit_hint() {
        for reason in [
            "budget reached: 2 of 2 turns",
            "budget reached: $2.04 of $2.00",
            "budget reached: the next request would bring tokens to about 2,018,000 of 2,000,000",
        ] {
            let lines = stop_lines(TurnReason::Stopped, Some(&stopped_by(PLUGIN_ID, reason)));
            assert!(
                lines[1].starts_with("Hint: raise or remove the limit"),
                "{lines:?}"
            );
        }
    }

    /// Another plugin's stop, a finish, and a failure add nothing here: each has
    /// its own account of itself, and a line about a budget would be a false one.
    #[test]
    fn nothing_but_a_budget_stop_adds_a_line() {
        let other = stopped_by("curfew", "quiet hours");
        assert!(stop_lines(TurnReason::Stopped, Some(&other)).is_empty());
        assert!(stop_lines(TurnReason::Stopped, None).is_empty());
        assert!(stop_lines(TurnReason::Completed, None).is_empty());
        let budget = stopped_by(PLUGIN_ID, "budget reached: 2 of 2 requests");
        assert!(stop_lines(TurnReason::Error, Some(&budget)).is_empty());
    }

    /// A log that could not be closed over a budget stop is still a budget stop:
    /// the failure only outranks a run that would have exited 0.
    #[test]
    fn a_failure_on_top_of_a_budget_stop_keeps_the_four() {
        let failure = SinkError::new(io::ErrorKind::StorageFull, "no space left on device");
        assert_eq!(report_teardown_failure(Some(&failure), None, false, 4), 4);
        let stopping = Error::Other("2 commands would not stop".to_owned());
        assert_eq!(report_teardown_failure(None, Some(&stopping), false, 4), 4);
    }

    /// `run` with nothing to do names both ways to give it a task, rather than
    /// sending the model an empty prompt and failing somewhere less clear.
    #[test]
    fn a_task_that_was_not_given_is_refused_with_both_ways_to_give_one() {
        let failure = read_task(Task::Missing).expect_err("nothing to run");
        assert!(
            failure.message().contains("`run` needs a task"),
            "{failure}"
        );
        assert!(
            failure.message().contains("`-`"),
            "the stdin form is the one a script needs: {failure}"
        );
    }

    /// Whitespace is not a task: the turn it would start is one the model has
    /// nothing to do with.
    #[test]
    fn a_task_that_is_only_space_is_refused() {
        let failure = read_task(Task::Text("  \n\t".to_owned())).expect_err("no task");
        assert!(failure.message().contains("the task is empty"), "{failure}");
    }

    /// The task reaches the model as it was written, leading space included: the
    /// text is the person's, and trimming it would be an edit they did not ask for.
    #[test]
    fn a_task_that_was_given_is_passed_through_untouched() {
        assert_eq!(
            read_task(Task::Text("  say hello".to_owned())).expect("a task"),
            "  say hello"
        );
    }

    /// Only `Gone` names no process, so two of those are one fact; a number on one
    /// side and none on the other is never a match.
    #[test]
    fn two_verdicts_that_name_no_process_are_one_fact() {
        assert!(same_pid(&Reaped::Gone, &Reaped::Gone));
        assert!(!same_pid(&Reaped::Gone, &Reaped::Stopped { pid: 1 }));
        assert!(!same_pid(&Reaped::Stopped { pid: 1 }, &Reaped::Gone));
    }

    /// A tool result left after the reply is not the model's answer: only an
    /// assistant message is, whatever else the turn put in the transcript.
    #[test]
    fn a_tool_result_left_after_the_reply_is_not_the_answer() {
        let transcript = [
            Message::user("the question"),
            Message::assistant("the answer"),
            Message::Tool {
                tool_call_id: CallId::from("call_1"),
                content: "the output".to_owned(),
            },
        ];
        assert_eq!(turn_answer(&transcript).as_deref(), Some("the answer"));
    }

    #[test]
    fn a_developer_wake_closes_the_answer_window_like_a_user_message() {
        let transcript = [
            Message::user("the question"),
            Message::assistant("the answer"),
            Message::developer("a background job settled"),
        ];
        assert_eq!(turn_answer(&transcript), None);
    }

    /// A record another executor wrote shares the process executor's format, so
    /// it is reaped here too; this group is already gone, so it settles as `Gone`.
    /// The verdict is stored before the session is read, because the file it came
    /// from is gone by now.
    #[test]
    fn a_record_from_another_executor_is_settled_and_remembered() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        let (id, session_dir) = indexed_session(&store);
        let locked = store.lock_only(&id).expect("the lock");
        let run = locked.run_dir();
        fs::create_dir_all(&run).expect("the run directory");
        fs::write(
            run.join("5000-0.guard"),
            b"another-executor\t999999999\t1000\n",
        )
        .expect("a record");

        let (left_behind, rewrite, unsettled, recovery) = reconcile(&locked);
        assert_eq!(
            left_behind,
            vec![Reaped::Gone],
            "a group another executor recorded and that is already gone settles as Gone"
        );
        assert!(
            rewrite,
            "the outcome file could be read, so it can be written"
        );
        assert!(recovery.is_empty(), "{recovery:?}");
        assert!(!unsettled, "{recovery:?}");
        assert!(
            !run.join("5000-0.guard").exists(),
            "a record the executor settled is deleted"
        );
        assert_eq!(
            locked.pending_reaped().expect("the outcomes"),
            vec![(Reaped::Gone, Some("5000-0.guard".to_owned()))],
            "a process dying before the commit still leaves the verdict for the next resume"
        );
        assert_eq!(locked.dir(), session_dir.as_path());
    }

    /// A background job's guard is settled by the same resume, including for a
    /// descendant session, so a job a killed servo started does not outlive it.
    #[test]
    fn a_background_guard_is_settled_and_remembered() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        let (id, session_dir) = indexed_session(&store);
        let locked = store.lock_only(&id).expect("the lock");
        let guards = session_dir.join("jobs").join("run");
        fs::create_dir_all(&guards).expect("the jobs directory");
        for name in ["1.guard", "2.guard"] {
            fs::write(guards.join(name), b"another-executor\t999999999\t1000\n").expect("a record");
        }

        let id = id.clone();
        let (left_behind, rewrite, unsettled, recovery) = reconcile(&locked);
        assert!(
            left_behind.is_empty(),
            "a background verdict is not the foreground command's: {left_behind:?}"
        );
        assert!(rewrite);
        assert!(!unsettled, "{recovery:?}");
        assert!(recovery.is_empty(), "{recovery:?}");
        assert!(!guards.join("1.guard").exists());
        assert!(!guards.join("2.guard").exists());
        assert_eq!(
            locked.pending_reaped().expect("the outcomes"),
            vec![
                (Reaped::Gone, Some("background/job:0".to_owned())),
                (Reaped::Gone, Some("background/job:1".to_owned())),
            ],
            "two gone background guards remain two outcomes in the sidecar"
        );
        let (_, reconciliation) = servo_agent_core::Session::take_background_handoff(&id)
            .expect("the live session takes the reconciled service and report");
        assert_eq!(reconciliation.reaped, vec![Reaped::Gone, Reaped::Gone]);
    }

    /// A record that does not parse names no group that can be signalled or shown
    /// to be gone, so it is dropped — and the resume says so instead of leaving a
    /// command that may still be running unmentioned.
    #[test]
    fn a_record_that_does_not_parse_is_dropped_and_named() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        let (id, _session_dir) = indexed_session(&store);
        let locked = store.lock_only(&id).expect("the lock");
        let run = locked.run_dir();
        fs::create_dir_all(&run).expect("the run directory");
        fs::write(run.join("5000-0.guard"), b"not a record\n").expect("a record");

        let (left_behind, _, unsettled, recovery) = reconcile(&locked);
        assert!(left_behind.is_empty(), "{left_behind:?}");
        assert!(
            unsettled,
            "a record that could not be settled leaves a command possibly running"
        );
        assert_eq!(recovery.len(), 1, "{recovery:?}");
        assert!(recovery[0].contains("could not be parsed"), "{recovery:?}");
        assert!(!run.join("5000-0.guard").exists(), "the record is dropped");
    }

    /// A store that cannot take one verdict cannot take the rest either, so the
    /// pass stops where it is: the records it never reached stay on disk for the
    /// next resume instead of being settled into nothing, and the person is told a
    /// command may still be running.
    #[test]
    fn a_verdict_that_cannot_be_stored_stops_the_pass_and_says_so() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        let (id, session_dir) = indexed_session(&store);
        let locked = store.lock_only(&id).expect("the lock");
        let run = locked.run_dir();
        fs::create_dir_all(&run).expect("the run directory");
        for ordinal in 0..2 {
            fs::write(
                run.join(format!("5000-{ordinal}.guard")),
                b"another-executor\t4242\t1000\n",
            )
            .expect("a record");
        }
        fs::set_permissions(
            &session_dir,
            std::os::unix::fs::PermissionsExt::from_mode(0o500),
        )
        .expect("a session directory that takes no new file");

        let (left_behind, _, unsettled, recovery) = reconcile(&locked);
        fs::set_permissions(
            &session_dir,
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .expect("restore the directory");

        assert_eq!(
            left_behind.len(),
            1,
            "the pass stops after the verdict it could not store"
        );
        assert!(unsettled, "{recovery:?}");
        assert_eq!(recovery.len(), 1, "{recovery:?}");
        assert!(recovery[0].contains("could not be stored"), "{recovery:?}");
        assert_eq!(
            fs::read_dir(&run).expect("the run directory").count(),
            1,
            "the record the pass never reached is left for the next resume"
        );
    }

    /// A source prepared from a test config, working in `repo`.
    fn source_in(config: &std::path::Path, repo: &std::path::Path) -> crate::app::Prepared {
        let mut prepared = crate::assemble::tests::prepared(config);
        prepared.cwd = repo.to_path_buf();
        prepared
    }

    /// `--worktree=NAME` makes the worktree from the directory the run started in
    /// and prepares the session there, so the run's workspace is the worktree.
    #[test]
    fn a_run_that_asks_for_a_worktree_is_prepared_in_it() {
        let temp = tempfile::tempdir().expect("temp");
        let base = fs::canonicalize(temp.path()).expect("canonical");
        let repo = base.join("proj");
        crate::worktree::testing::repository(&repo, false);
        let config = base.join("config");
        fs::create_dir_all(&config).expect("config dir");

        let (prepared, lines) = placed(
            source_in(&config, &repo),
            &servo_agent_sdk::WorktreeChoice::New(Some("fix".to_owned())),
            crate::args::Access::Human,
            |path| Ok(source_in(&config, std::path::Path::new(path))),
        )
        .expect("placed");
        let worktree = config.join("home/worktrees/proj/fix");
        assert_eq!(prepared.cwd, worktree);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("servo/fix"), "{lines:?}");
    }

    /// `--no-worktree` is the run as it always was: the session prepared where it
    /// started, nothing made, nothing said.
    #[test]
    fn a_run_that_stays_put_keeps_its_session_and_says_nothing() {
        let temp = tempfile::tempdir().expect("temp");
        let base = fs::canonicalize(temp.path()).expect("canonical");
        let repo = base.join("proj");
        crate::worktree::testing::repository(&repo, false);

        let (prepared, lines) = placed(
            source_in(&base, &repo),
            &servo_agent_sdk::WorktreeChoice::Off,
            crate::args::Access::Human,
            |_| panic!("nothing is prepared again"),
        )
        .expect("placed");
        assert_eq!(prepared.cwd, repo);
        assert!(lines.is_empty(), "{lines:?}");
    }

    /// A worktree that cannot be made fails the run as a usage error, before a
    /// session is prepared anywhere.
    #[test]
    fn a_run_whose_worktree_is_refused_fails_before_preparing() {
        let temp = tempfile::tempdir().expect("temp");
        let plain = fs::canonicalize(temp.path()).expect("canonical");

        let failure = placed(
            source_in(&plain, &plain),
            &servo_agent_sdk::WorktreeChoice::New(None),
            crate::args::Access::Human,
            |_| panic!("nothing is prepared again"),
        )
        .expect_err("not a checkout");
        assert!(
            failure.to_string().contains("is not in a git checkout"),
            "{failure}"
        );
    }
    #[tokio::test]
    async fn a_wake_wait_ends_on_interrupt_instead_of_hanging() {
        let (_tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let cancel = tokio_util::sync::CancellationToken::new();
        cancel.cancel();
        assert!(matches!(
            next_wake(&mut rx, true, &cancel).await,
            Wake::Cancelled
        ));
    }

    #[test]
    fn a_stopped_or_failed_turn_does_not_keep_waiting_for_wakes() {
        assert_eq!(
            end_reason(TurnReason::Completed),
            servo_agent_sdk::EndReason::Completed
        );
        assert_eq!(
            end_reason(TurnReason::Stopped),
            servo_agent_sdk::EndReason::Completed
        );
        assert_eq!(
            end_reason(TurnReason::Interrupted),
            servo_agent_sdk::EndReason::Interrupted
        );
        assert_eq!(
            end_reason(TurnReason::Error),
            servo_agent_sdk::EndReason::Error
        );
    }

    #[test]
    fn background_sidecar_verdicts_round_trip_as_background() {
        let foreground = vec![(Reaped::Stopped { pid: 1 }, Some("5000-0.guard".to_owned()))];
        let background = vec![(
            Reaped::Unverified {
                pid: 2,
                reason: "unreadable".to_owned(),
            },
            None,
        )];
        let encoded = encode_pending(&foreground, &background);
        assert_eq!(
            encoded[1].1.as_deref(),
            Some("background/job:0"),
            "background entries carry a private marker"
        );
        assert_eq!(split_pending(encoded), (foreground, background));
    }

    #[test]
    fn a_background_failure_does_not_mark_the_foreground_unsettled() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        let (_id, session_dir) = indexed_session(&store);
        let locked = store.lock_only(&_id).expect("the lock");
        let guards = session_dir.join("jobs").join("run");
        fs::create_dir_all(&guards).expect("the jobs directory");
        fs::write(guards.join("1.guard"), b"not a record\n").expect("a record");

        let (left_behind, _, unsettled, recovery) = reconcile(&locked);
        assert!(left_behind.is_empty(), "{left_behind:?}");
        assert!(
            !unsettled,
            "a background failure cannot claim the foreground command is unknown: {recovery:?}"
        );
        assert!(
            recovery.iter().any(|line| line.contains("background")),
            "{recovery:?}"
        );
    }
}

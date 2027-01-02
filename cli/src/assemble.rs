//! Everything a session is made of, for every frontend that runs one.
//!
//! `servo run` drives one turn and exits, and a surface keeps a session open
//! while a person types: both reach the session through this assembly, so the
//! order the log, the prompt, the commands and the model are settled in is
//! written once. What differs is only where the events go afterwards, which is
//! the `forward` sink the caller hands in: the headless surface prints them and
//! a surface renders what it subscribes to.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value};

use servo_agent_core::storage::Room;
use servo_agent_core::{
    ChangeSources, ChildHost, Children, Config, CurrentSession, Descendant, DiscardEvents, Emitter,
    Endpoint, FANOUT_CAPACITY, Fanout, HeldRun, Hold, Hosting, Inherited, KeySource, LockedDir,
    OpenSession, Permissions, PermissionsConfig, Place, ProviderConfig,
    REASONING_CAPABILITIES_HINT, RefreshedPermissions, ResumeFindings, Session, SessionRefresh,
    SessionRefresher, SessionSettings, SessionStore, SpendingSources, StoreError, StoredKey,
    StoredLog, TuiConfig, recorded_hold, recorded_only_command, recorded_purpose,
    recorded_read_only, turn_left_open,
};
use servo_agent_core::{EventSink, ProjectConfigPolicy, ProjectWalk};
use servo_agent_plugin_sdk::{
    ApprovalPolicy, ApprovalReport, AutomationRun, ChildSpec, Error, OnAsk, OpenOptions,
    PermissionMode, ReasoningEffort, RunTerms, SessionId, SessionSource, SpendCap, SpendLimit,
    SpendLimits, Warning,
};
use servo_agent_plugin_sdk::{
    CommandSpec, NameSource, OpeningText, Plugin, PromptAdornment, Provider, Registering,
    Result as PluginResult, SessionOps, SlashCommandEntry, SlashCommandSource, StatusContribution,
};

use crate::agent::{RunAs, RunSandbox, read_only_note};
use crate::app::{self, Given};
use crate::args::{Fail, Resume};
use crate::child::{self, ChildSessions, HeadlessPolicy, Resumed};
use crate::described::Offered;
use crate::hint;
use crate::logging::LoggingCell;
use crate::manager::NO_SESSION;
use crate::plan::SharedPermissions;
use crate::plan::{Handlers, RunHooks};
use crate::run::LeftRunning;
use crate::sessions;
use crate::telemetry::TelemetryCell;
use crate::verbs::Load;
use crate::waits::Waits;
use held::{RunApproval, Said};

pub(crate) mod held;

/// The store, and the session's lock with every command a killed servo left
/// running already settled.
pub(crate) struct Opening {
    pub(crate) store: SessionStore,
    /// The directory this process was started in, as the store spells it.
    pub(crate) cwd: String,
    /// The lock a resume holds, from here until its log is read.
    pub(crate) locked: Option<LockedDir>,
    /// What a killed servo left behind of the session. It counts as unsettled too when the
    /// sessions it started could not be listed, so what they left running was not looked
    /// for. Each session below says for itself whether it was settled.
    pub(crate) left: LeftRunning,
    /// What the reconciliation could not do, one bare message each.
    ///
    /// Returned for the same reason as `skipped`: a command that may still be
    /// running is something the person has to be told, and the frontend that
    /// asked owns the screen. The messages carry no `warning:` of their own, so
    /// whatever prints them adds the one label it always does.
    pub(crate) recovery: Vec<Warning>,
    /// Sessions a latest-lookup had to pass over, one line each.
    ///
    /// The newest session may be one the store cannot read, and resuming an older
    /// one without a word would look like the newest conversation simply
    /// continued. Returned rather than printed because a surface decides where a
    /// line like this can be seen without wrecking its layout.
    pub(crate) skipped: Vec<Warning>,
    /// The sessions below the one being resumed, with what they left running
    /// already stopped. Those whose log was read are held locked until the resume
    /// has written what was found; the rest are only reported.
    pub(crate) descendants: Vec<DescendantOpen>,
}

/// A session below the one being resumed: what it left running is stopped, and when
/// its log could be read it is locked until the resume has recorded it.
///
/// A session killed inside a command that started a child leaves the child's own
/// commands running and its turn open, and the child is a directory of its own with
/// its own `run/`, its own `reaped` file and its own lock. Resuming the session
/// that started it is what settles them, in two steps that are a crash apart: the
/// commands are stopped in [`opening`], before anything that can fail, and the logs
/// are closed in [`build`], after the session that is being resumed has said what
/// it found.
pub(crate) struct DescendantOpen {
    id: SessionId,
    /// The session, read and locked. `None` when it could not be: another process
    /// holds it, it could not be opened, or its log would not read (the lock goes
    /// back with the failed read). Either way there is nothing here to repair, and
    /// what was found is still reported.
    open: Option<Arc<OpenSession>>,
    /// What this session left running. That is unsettled when a record in its `run/` could
    /// not be settled, it could not be reached or its log read, or the sessions it started
    /// could not be listed.
    left: LeftRunning,
    /// Whether its last turn was open: it was running when the servo died.
    interrupted: bool,
    /// The sessions it started.
    children: Vec<DescendantOpen>,
}

impl DescendantOpen {
    /// A session that could not be taken: all that is known is that whatever it was
    /// running may still be.
    fn unreachable(id: SessionId) -> Self {
        Self {
            id,
            open: None,
            left: LeftRunning {
                rewrite: false,
                unsettled: true,
                ..LeftRunning::nothing()
            },
            interrupted: false,
            children: Vec::new(),
        }
    }

    /// Close this session's log, and give its lock back. The sessions below it are
    /// handed back to be settled next, unless its log could not take what was
    /// written.
    ///
    /// It is repaired, not resumed: it gets no `session.resumed`, and the sidecar
    /// that counts a torn tail it was read with waits for a real resume, which is
    /// the one thing that records it. Its events go to its own log and nowhere
    /// else, the way a child's always do.
    fn close(self) -> Option<Vec<DescendantOpen>> {
        if let Some(open) = &self.open {
            let emitter = Emitter::new(open.sink(Arc::new(DiscardEvents)));
            let background = self.left.background.as_ref();
            self.summary().settle(&open.log(), background, &emitter);
            if emitter.failure().is_some() {
                // The turn stays open and the verdicts stay where they are, which is
                // what makes the next resume of the session above do this again.
                return None;
            }
            if self.left.rewrite {
                open.forget_reaped();
            }
            let _ = open.save_usage();
        }
        Some(self.children)
    }

    /// What the resumed session is told about this one and everything below it.
    pub(crate) fn summary(&self) -> Descendant {
        Descendant {
            id: self.id.clone(),
            interrupted: self.interrupted,
            reaped: self.left.left_behind.clone(),
            unsettled: self.left.unsettled,
            children: self.children.iter().map(Self::summary).collect(),
        }
    }
}

/// What stopping and reading the sessions below one found.
struct Below {
    nodes: Vec<DescendantOpen>,
    /// The children could not be listed: the log that names them could not be
    /// read, or they would sit deeper than any session can start. Either way what
    /// they left running is not known.
    unlisted: bool,
}

/// How far down the walk goes. A session at depth 255 starts no child, so a log
/// that names one below it was edited, and an edit that makes the tree deeper than
/// the stack is the one case a recursion has to refuse.
const DEEPEST: usize = 255;

/// Stop what the sessions below `parent` left running and read them, depth first.
///
/// Each one is locked without waiting, its own `run/` is settled the way the
/// resumed session's was, and then its log is read for whether its turn was open.
/// A session whose log was read stays locked until [`settle_descendants`] has
/// closed it, or the resume has given up on closing it, so no other process can
/// open it between the stop and the repair. One whose log will not read, or that
/// was never started, gives its lock back as soon as that read fails: there is no
/// log to close.
///
/// Every refusal has a fixed answer. A session another process holds is that
/// process's to settle, and so is everything below it: it is not touched, and it
/// counts as something that may still be running. One whose directory is gone has
/// nothing to settle, and one that was never started ran nothing. Anything else
/// that stops a session from being opened is said and counted as unsettled, as is a
/// log that will not read: the commands it left are stopped and reported all the
/// same, and the file that remembers them stays.
fn settle_below(store: &SessionStore, parent: &SessionId, recovery: &mut Vec<Warning>) -> Below {
    // A session is visited once: a log that names an ancestor, or a session twice,
    // would otherwise be locked by a process that already holds it.
    let mut seen = BTreeSet::from([parent.clone()]);
    walk(store, parent, 1, &mut seen, recovery)
}

/// A line for the person, with nothing in it a terminal would act on: the ids and
/// paths in it come out of files a person can edit.
fn said(line: String) -> String {
    servo_agent_plugin_sdk::display_safe(&line).into_owned()
}

fn recovery_warning(message: String, hint: &str) -> Warning {
    Warning::new(said(message), said(hint.to_owned()))
}

fn walk(
    store: &SessionStore,
    parent: &SessionId,
    depth: usize,
    seen: &mut BTreeSet<SessionId>,
    recovery: &mut Vec<Warning>,
) -> Below {
    let children = match store.children_of(parent) {
        Ok(children) => children,
        Err(error) => {
            recovery.push(recovery_warning(
                format!(
                    "the sessions that session {parent} started could not be listed, so what they \
                     left running was not looked for: {error}"
                ),
                "check that the session store is readable, then resume again",
            ));
            return Below {
                nodes: Vec::new(),
                unlisted: true,
            };
        }
    };
    // Past the bound only a log that names a session is refused: the session at
    // the deepest level starts none, and is asked like any other.
    if depth > DEEPEST && !children.is_empty() {
        recovery.push(recovery_warning(
            format!(
                "session {parent} names sessions more than {DEEPEST} levels down, which no session \
                 can start; what they left running was not looked for"
            ),
            "start a new session instead of resuming this one, and inspect the session's log if \
             that history matters",
        ));
        return Below {
            nodes: Vec::new(),
            unlisted: true,
        };
    }
    let mut nodes = Vec::new();
    for id in children {
        if !seen.insert(id.clone()) {
            continue;
        }
        let locked = match store.lock_only(&id) {
            Ok(locked) => locked,
            Err(StoreError::NotFound(_)) => continue,
            Err(StoreError::SessionLocked { pid, .. }) => {
                let holder = pid.map_or_else(String::new, |pid| format!(" (pid {pid})"));
                recovery.push(recovery_warning(
                    format!("session {id} is held open{holder}; its own work is settled there"),
                    "wait for that process to finish, or close the session, then resume again",
                ));
                nodes.push(DescendantOpen::unreachable(id));
                continue;
            }
            Err(error) => {
                recovery.push(recovery_warning(
                    format!(
                        "session {id} could not be opened to settle what it left running: {error}"
                    ),
                    sessions::hint(&error),
                ));
                nodes.push(DescendantOpen::unreachable(id));
                continue;
            }
        };
        let (mut left, lines) = crate::run::reconcile(&locked);
        recovery.extend(lines.into_iter().map(|warning| {
            Warning::new(
                said(format!("session {id}: {}", warning.message)),
                said(warning.hint),
            )
        }));
        let (open, interrupted, unreadable) = match locked.into_session() {
            Ok(open) => {
                let interrupted = turn_left_open(open.events());
                (Some(Arc::new(open)), interrupted, false)
            }
            // Made and never started: nothing ran in it.
            Err(StoreError::NotInitialized(_)) => continue,
            Err(error) => {
                recovery.push(recovery_warning(
                    format!("session {id} could not be read, so its log was not closed: {error}"),
                    sessions::hint(&error),
                ));
                (None, false, true)
            }
        };
        // Below a session whose log would not read are still sessions: the file that
        // names them is read without being parsed whole.
        let below = walk(store, &id, depth + 1, seen, recovery);
        left.unsettled |= unreadable || below.unlisted;
        nodes.push(DescendantOpen {
            id,
            open,
            left,
            interrupted,
            children: below.nodes,
        });
    }
    Below {
        nodes,
        unlisted: false,
    }
}

/// Close the log of each session below the resumed one, ancestor first, and forget
/// what each had pending once its log says so.
///
/// The order is what makes a crash cost a repeated line and never a lost one: the
/// session above has already written what it found of this one, and a session's
/// verdicts are forgotten only after its own log has them, so a kill anywhere in
/// here leaves the next resume everything it needs to do it again. The same goes
/// for a level that could not be written: nothing below it is touched, because
/// what its notes would say depends on what is still there to read.
pub(crate) fn settle_descendants(nodes: Vec<DescendantOpen>) {
    for node in nodes {
        if let Some(children) = node.close() {
            settle_descendants(children);
        }
    }
}

/// Why the store would not open a session.
#[derive(Debug)]
pub(crate) enum OpenError {
    /// Another process holds it, and only that one may write its log.
    Locked(Fail),
    /// Nothing was there to open: an id that names no session, a directory the
    /// store never started, or a workspace with no session in it.
    Absent(Fail),
    /// Anything else, as a person reads it.
    Other(Fail),
}

impl OpenError {
    /// The failure as the command line prints it.
    pub(crate) fn into_fail(self) -> Fail {
        match self {
            Self::Locked(fail) | Self::Absent(fail) | Self::Other(fail) => fail,
        }
    }
}

/// What a frontend is told when the store refuses: a lock names its owner, and
/// anything else is a failure that is not about the log being busy.
impl From<OpenError> for servo_agent_plugin_sdk::Error {
    fn from(error: OpenError) -> Self {
        match error {
            OpenError::Locked(fail) => Self::Locked(fail.message().to_owned()),
            // The one absence is spelled so a frontend can tell it from a resume
            // that failed for a reason of its own, such as a lock or a config.
            OpenError::Absent(_) => Self::Invalid(NO_SESSION.to_owned()),
            OpenError::Other(fail) => fail.into_error(),
        }
    }
}

/// Open the store, and on a resume take the lock and settle what was left running,
/// in the session and in every session it started.
///
/// Nothing is read beyond `run/`, and the logs that say which sessions were
/// started: this is the part that has to happen before the
/// task is read, because a `-` task waits for stdin to close and the command a
/// killed servo left behind must not keep writing to the workspace for that whole
/// wait. The config, the prompt and the model all come later, so neither an
/// `meta.json` nor a log that cannot be read can fail the resume before the
/// command is settled.
pub(crate) fn opening(resume: Option<&Resume>, here: Option<&str>) -> Result<Opening, OpenError> {
    let (store, cwd) = sessions::store().map_err(OpenError::Other)?;
    let mut skipped = Vec::new();
    let locked = match resume {
        Some(request) => Some(lock(&store, request, here.unwrap_or(&cwd), &mut skipped)?),
        None => None,
    };
    let (left, recovery, descendants) = match locked.as_ref() {
        Some(locked) => {
            let (mut left, mut recovery) = crate::run::reconcile(locked);
            // The sessions below it are settled right after its own commands, for the
            // same reason: nothing that can fail has run yet.
            let below = settle_below(&store, locked.id(), &mut recovery);
            left.unsettled |= below.unlisted;
            (left, recovery, below.nodes)
        }
        None => (LeftRunning::nothing(), Vec::new(), Vec::new()),
    };
    Ok(Opening {
        store,
        cwd,
        locked,
        left,
        recovery,
        skipped,
        descendants,
    })
}

/// The same opening, for a caller that is driving sessions rather than waiting
/// on one.
///
/// Reconciling what a killed servo left running waits on processes, and those
/// waits block: done in place they hold the thread a runtime is driving this
/// session on, and a current-thread runtime has no other. Every session it is
/// driving would stall behind this resume, and so would the watcher that turns
/// Ctrl-C into a cancel. The work is handed to the blocking pool instead, with
/// the lock travelling there and back with it.
pub(crate) async fn opening_without_blocking(
    resume: Option<Resume>,
    here: Option<String>,
) -> Result<Opening, OpenError> {
    tokio::task::spawn_blocking(move || opening(resume.as_ref(), here.as_deref()))
        .await
        .map_err(|error| {
            OpenError::Other(Fail::new(
                format!("the resume could not be settled: {error}"),
                "this is a servo bug; nothing was opened and nothing was written",
            ))
        })?
}

/// The session `--resume` names, locked, with neither its index nor its log read.
///
/// The lock comes first and everything else second on purpose: the caller
/// reconciles what this session left running before it needs the index or the
/// history, so a log that cannot be read costs a warning instead of leaving a
/// process unsupervised. An unreadable `meta.json` is the same: a directory this
/// locked is a directory whose `run/` can still be settled.
///
/// [`LockedDir::into_session`] is the read that follows; nothing that reads the
/// index or the history is available until it has run.
fn lock(
    store: &SessionStore,
    request: &Resume,
    here: &str,
    skipped: &mut Vec<Warning>,
) -> Result<LockedDir, OpenError> {
    // A prefix is resolved to the one id it names before anything is locked,
    // so the lock and the reconciliation after it are the resume's own and
    // not a directory joined onto the store root.
    let id = resolve(store, request, here, skipped)?;
    store.lock_only(&id).map_err(|error| match error {
        StoreError::SessionLocked { .. } => OpenError::Locked(sessions::fail(error)),
        _ => OpenError::Other(sessions::fail(error)),
    })
}

/// The one session `request` names, and in `skipped` what was passed over to find it.
pub(crate) fn resolve(
    store: &SessionStore,
    request: &Resume,
    here: &str,
    skipped: &mut Vec<Warning>,
) -> Result<SessionId, OpenError> {
    match request {
        Resume::Id(id) => store.resolve(id).map_err(missing),
        Resume::Latest => {
            let (id, bypassed) = store.latest_in(here).map_err(missing)?;
            skipped.extend(sessions::skipped_warnings(&bypassed));
            Ok(id)
        }
    }
}

/// The store's refusal, keeping an absent session apart from a failed open.
///
/// A resume that found nothing has to say so, and the frontends phrase that in
/// their own words; every other refusal -- a lock another process holds, a log
/// that would not read -- is already the answer, and burying it under "no
/// session to resume" would point at the wrong problem. So is a directory that
/// holds only child sessions: the store's answer says they are there and that
/// an id resumes one, which "no session to resume" would not.
fn missing(error: StoreError) -> OpenError {
    let absent = matches!(
        &error,
        StoreError::NotFound(_)
            | StoreError::NotInitialized(_)
            | StoreError::NothingToResume {
                only_children: false,
                ..
            }
    );
    let locked = matches!(&error, StoreError::SessionLocked { .. });
    match (absent, locked) {
        (true, _) => OpenError::Absent(sessions::fail(error)),
        (false, true) => OpenError::Locked(sessions::fail(error)),
        (false, false) => OpenError::Other(sessions::fail(error)),
    }
}

/// Read the log a resume is picking back up, and drop a half-written last record.
///
/// A torn final record cannot be appended to, so it is dropped as part of the
/// read rather than guessed at. The warning is returned instead of printed: a
/// session that quietly lost its last command is worse than a noisy one, and the
/// frontend it belongs to decides where noisy goes.
///
/// The store's refusals keep the classification `opening` gives them.
pub(crate) fn scan(locked: LockedDir) -> Result<(OpenSession, Option<Warning>), OpenError> {
    // Classified here too: a directory the store never started is an absence, and
    // a frontend that was told "no session to resume" for the lock cannot be told
    // something else for the same absence a step later.
    let open = locked.into_session().map_err(missing)?;
    let warning = crate::run::torn_log_warning(open.dropped_bytes());
    Ok((open, warning))
}

/// Refuse to resume a session whose own folder, `cwd`, cannot be worked in.
///
/// Without this the session opens, a request is paid for, and only then does every
/// command fail to start in a folder that is not there.
pub(crate) fn has_its_folder(id: &SessionId, cwd: &str) -> Result<(), Fail> {
    let why = match std::fs::metadata(cwd) {
        Ok(found) if found.is_dir() => return Ok(()),
        Ok(_) => "is not a folder any more".to_owned(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => "no longer exists".to_owned(),
        Err(error) => format!("cannot be read: {error}"),
    };
    Err(Fail::new(
        format!("this session runs in {cwd}, which {why}"),
        format!("put the folder back at that path, or run servo session move {id} <dir>"),
    ))
}

/// The model a session should be prepared with.
///
/// A flag answers first, and otherwise the stored model does, spelled the way
/// config parses it: the index just rebuilt from the log is what says which
/// endpoint served the session, so a resume does not pick a different one.
pub(crate) fn spec(model: Option<&str>, stored: Option<&OpenSession>) -> Option<String> {
    match (model, stored) {
        (Some(flag), _) => Some(flag.to_owned()),
        (None, Some(open)) => {
            let meta = open.meta();
            Some(format!("{}/{}", meta.provider, meta.model))
        }
        (None, None) => None,
    }
}

/// The config, the plugins and the shell a session is about to run in, with
/// `policy` deciding what to do with an untrusted project's gated config.
///
/// The top of the tree: nothing spawned above it to inherit a model from. `cwd`
/// is the session's workspace, so the project layers are the session's and not
/// wherever the command was typed.
/// [`prepare_with_policy`] for a session being opened, which may be the one
/// startup already loaded for, or, in another process, only walked the project for.
pub(crate) fn prepare_opening(
    startup: Option<app::Startup>,
    walk: ProjectWalk,
    spec: Option<&str>,
    cwd: Option<&str>,
    policy: ProjectConfigPolicy,
    overrides: &Given,
) -> Result<app::Prepared, Fail> {
    let wanted = app::sources_at(cwd.map(Path::new), policy, overrides)?.with_walk(walk);
    app::prepare_opening(startup, spec, &wanted, overrides)
}

pub(crate) fn prepare_with_policy(
    spec: Option<&str>,
    cwd: Option<&str>,
    policy: ProjectConfigPolicy,
    overrides: &Given,
) -> Result<app::Prepared, Fail> {
    app::prepare_with_policy(spec, None, cwd.map(Path::new), policy, overrides)
}

/// The workspace a session runs in.
///
/// A resumed session keeps the directory it was started in, so its prompt
/// describes that workspace and not wherever the resume was typed. A resume's
/// string is the one its index was written with, and that is the string the
/// store accepted; a fresh session runs in the directory this process was
/// started in, which the store has just accepted. Neither is a lossy rendering.
pub(crate) fn workspace(stored: Option<String>, prepared: &app::Prepared, cwd: &str) -> String {
    stored.unwrap_or_else(|| {
        prepared
            .cwd
            .to_str()
            .map_or_else(|| cwd.to_owned(), str::to_owned)
    })
}

/// What a session needs besides its store and its log.
pub(crate) struct Request {
    pub(crate) store: SessionStore,
    pub(crate) open: Arc<OpenSession>,
    /// What `open` found in its log, taken from it: the resume reads it and the
    /// fanout then keeps it, so nothing holds a second copy of the history.
    pub(crate) log: StoredLog,
    pub(crate) prepared: app::Prepared,
    /// The directory the session runs in, as the store spells it.
    pub(crate) workspace: String,
    /// Whether `open` is a log this run is picking back up.
    pub(crate) resuming: bool,
    pub(crate) left: LeftRunning,
    /// The sessions below the one being resumed: those whose log was read are held
    /// locked until it has said what it found.
    pub(crate) descendants: Vec<DescendantOpen>,
    /// What the request carries besides the prompt, such as a streamed reply.
    pub(crate) params: Map<String, Value>,
    /// The JSON Schema this session's answers have to fit.
    pub(crate) output_schema: Option<Map<String, Value>>,
    /// What this run may spend, whatever the session had used before.
    pub(crate) limits: SpendLimits,
    /// The explicit effort override a flag or surface asked for.
    pub(crate) effort: Option<ReasoningEffort>,
    /// Where the committed events also go. The log is written either way.
    pub(crate) forward: Arc<dyn EventSink>,
    /// Whether a person is there to answer an approval request.
    pub(crate) asks: bool,
    /// Whether a person is attached to answer owner questions on this surface.
    pub(crate) owner_questions: bool,
    /// `--approve`, over `permissions.approval.headless`.
    pub(crate) approve: Option<ApprovalPolicy>,
    /// The process's one OTLP handle, resolved lazily from the first config.
    pub(crate) telemetry: TelemetryCell,
    /// The process's one local diagnostic log, resolved lazily from the first config.
    pub(crate) logging: LoggingCell,
    /// How this session's project config was gated at startup.
    pub(crate) policy: ProjectConfigPolicy,
    /// What the command line asked of this session.
    pub(crate) first: First,
}

/// What the command line asks of the first session it opens, over what every frontend
/// can ask for.
#[derive(Clone, Debug, Default)]
pub(crate) struct First {
    /// What it, and the session that started this process, say about permission.
    pub(crate) permissions: StartPermissions,
    /// `--read-only`.
    pub(crate) read_only: bool,
    /// `--name`.
    pub(crate) name: Option<String>,
    /// The run that begins with this session and that it is held to, whose terms are among
    /// what is asked for with it as well.
    pub(crate) run: Option<RunTerms>,
    /// The automation that starts it.
    pub(crate) automation: Option<AutomationRun>,
    /// What a plugin opens it for.
    pub(crate) purpose: Option<String>,
    /// Whether it only reads where something can hold it to that, and is as any other
    /// elsewhere.
    pub(crate) read_only_if_held: bool,
    /// The one command that its model can run.
    pub(crate) only_command: Option<String>,
    /// The session whose handoff its first message is.
    pub(crate) handed_off_from: Option<SessionId>,
    /// Where it is started. The sessions after it in this process are from there too.
    pub(crate) source: Option<SessionSource>,
    /// What the run before it of that automation answered.
    pub(crate) last_answer: Option<String>,
    /// What a check of that automation found.
    pub(crate) item: Option<String>,
    /// `--base`: where the branch of the worktree asked for starts.
    pub(crate) base: Option<String>,
    /// `--agent`, until [`define`](Self::define) has read the definition.
    pub(crate) agent: Option<String>,
    /// The definition the session follows.
    pub(crate) run_as: Option<Arc<ChildSpec>>,
}

impl First {
    /// Whether this alone keeps the session from writing to its project.
    pub(crate) fn read_only(&self) -> bool {
        self.read_only
            || self
                .permissions
                .parent
                .as_ref()
                .is_some_and(Inherited::read_only)
            || self.run_as.as_ref().is_some_and(|spec| spec.read_only)
    }

    /// Read the definition [`agent`](Self::agent) names, as `dir` has it, with the model
    /// and effort it sets where the command line set none.
    pub(crate) fn define(
        &mut self,
        dir: Option<&Path>,
        model: &mut Option<String>,
        open: &mut OpenOptions,
        policy: ProjectConfigPolicy,
        overrides: &Given,
    ) -> Result<(), Fail> {
        let Some(name) = self.agent.take() else {
            return Ok(());
        };
        let mut spec = crate::run::definition(&name, model.take(), dir, policy, overrides)?;
        *model = spec.model.take();
        open.effort = open.effort.take().or(spec.effort.take());
        // The person asked for it, and is warned where nothing holds the session to it.
        spec.allow_unenforced_read_only |= self.read_only;
        self.run_as = Some(Arc::new(spec));
        Ok(())
    }
}

/// The warning of a read-only session that nothing keeps from writing to its project.
fn unenforced_read_only(prepared: &app::Prepared) -> Warning {
    Warning::new(
        format!(
            "writes to the project are not blocked: sandbox.mode is {}, which cannot enforce \
             read-only, so the model is only told not to write",
            prepared.config.sandbox.mode
        ),
        "to have them blocked, turn the sandbox on; servo doctor says what it needs",
    )
}

/// The warning of a session whose commands nothing holds, though nobody chose that.
#[cfg(target_os = "linux")]
fn no_sandbox(prepared: &app::Prepared) -> Option<Warning> {
    let sandbox = &prepared.config.sandbox;
    if !sandbox.mode_is_default || !servo_agent_core::is_sandbox_missing() {
        return None;
    }
    let missing = servo_agent_plugin_sandbox::missing()?;
    Some(Warning::new(
        format!(
            "no sandbox: {}, so commands can change any of your files",
            missing.why
        ),
        "servo doctor has the fix; to run without one, set sandbox.mode to none",
    ))
}

/// Refuse a reload that would leave a session able to write to a project it was kept
/// from.
fn still_holds_read_only(prepared: &app::Prepared) -> Result<(), Fail> {
    if prepared.enforces_read_only() {
        return Ok(());
    }
    Err(Fail::new(
        format!(
            "sandbox.mode is {}, which cannot keep a read-only session from writing to the project",
            prepared.config.sandbox.mode
        ),
        "set sandbox.mode to one that can, such as the default",
    ))
}

/// What was said about permission before a session was opened, over its config.
#[derive(Clone, Debug, Default)]
pub(crate) struct StartPermissions {
    /// `--permissions`.
    pub(crate) mode: Option<PermissionMode>,
    /// `--on-ask`.
    pub(crate) on_ask: Option<OnAsk>,
    /// Whether a command of another session started this run, which may then
    /// loosen nothing, whether or not that session has permissions to hand on.
    pub(crate) nested: bool,
    /// What the calling session allows, when it has any.
    pub(crate) parent: Option<Inherited>,
}

impl StartPermissions {
    /// What decides the session's commands, before its log has been read.
    fn hold(&self, config: &PermissionsConfig, workspace: &Path) -> Result<Arc<Permissions>, Fail> {
        let permissions = match &self.parent {
            Some(parent) => {
                Permissions::under(parent.clone(), config, workspace).map_err(|error| {
                    Fail::new(
                        format!(
                            "the permissions of the calling session could not be read: {error}"
                        ),
                        "run the command again from the session, with the same servo",
                    )
                })?
            }
            None => Permissions::new(config),
        };
        if self.on_ask == Some(OnAsk::Fail) {
            permissions.end_run_on_ask();
        }
        Ok(Arc::new(permissions))
    }
}

/// The wiring an open session runs on, as of its build or its last reload.
///
/// An edit to the config moves nothing until a reload, so what `/plugin` refuses
/// to take away is read from here and not from the file.
pub(crate) struct Installed {
    config: Config,
    /// The endpoint, as a hint about a failed request names it.
    pub(crate) hint: hint::Context,
    env: BTreeMap<String, String>,
    pub(crate) context_policy: String,
    /// What a reload registers again.
    linked: Vec<Arc<dyn Plugin>>,
    slash_commands: Vec<Arc<SlashCommandEntry>>,
    slash_sources: Vec<Arc<dyn SlashCommandSource>>,
    pub(crate) name_sources: Vec<Arc<dyn NameSource>>,
    pub(crate) opening_texts: Vec<Arc<dyn OpeningText>>,
    pub(crate) prompt_adornments: Vec<Arc<dyn PromptAdornment>>,
    pub(crate) statuses: Vec<Arc<dyn StatusContribution>>,
    pub(crate) dictations: Vec<Arc<dyn servo_agent_plugin_sdk::Dictation>>,
    pub(crate) auto_merge: Option<Arc<dyn servo_agent_plugin_sdk::AutoMerge>>,
    pub(crate) jobs: Option<Arc<dyn servo_agent_plugin_sdk::SessionJobs>>,
    pub(crate) widgets: Option<Arc<dyn servo_agent_plugin_sdk::Widgets>>,
    pub(crate) canvases: Option<Arc<dyn servo_agent_plugin_sdk::SessionCanvases>>,
    pub(crate) mcp_views: Option<Arc<dyn servo_agent_plugin_sdk::SessionMcpViews>>,
    pub(crate) workflows: Option<Arc<dyn servo_agent_plugin_sdk::SessionWorkflows>>,
}

impl Installed {
    pub(crate) fn of(prepared: &app::Prepared, bare: bool) -> Self {
        let plugins = &prepared.plugins;
        let opening_texts = match bare {
            true => Vec::new(),
            false => crate::plugins::opening_texts(plugins),
        };
        // Whoever writes to the agent of a program knows nothing of names in a message.
        let name_sources = match bare || prepared.overrides.agent.is_some() {
            true => Vec::new(),
            false => crate::plugins::name_sources(plugins),
        };
        Self {
            config: prepared.config.clone(),
            hint: prepared.hint_context(),
            env: prepared.env.clone(),
            context_policy: prepared.plugins.context_policy().id().to_owned(),
            linked: prepared.plugins.linked().to_vec(),
            slash_commands: crate::plugins::commands(&prepared.plugins),
            slash_sources: crate::plugins::command_sources(&prepared.plugins),
            name_sources,
            opening_texts,
            prompt_adornments: crate::plugins::adornments(&prepared.plugins),
            statuses: crate::plugins::statuses(&prepared.plugins),
            dictations: crate::plugins::dictations(&prepared.plugins),
            auto_merge: prepared.plugins.contributed(),
            jobs: prepared.plugins.contributed(),
            widgets: prepared.plugins.contributed(),
            canvases: prepared.plugins.contributed(),
            mcp_views: prepared.plugins.contributed(),
            workflows: prepared.plugins.contributed(),
        }
    }

    /// The slash commands the session has now: those its plugins registered, then those
    /// that come and go.
    pub(crate) fn slash_commands(&self) -> Vec<Arc<SlashCommandEntry>> {
        let mut commands = self.slash_commands.clone();
        // A command of an Agent Plugin and a prompt of a server can be spelled alike.
        let registered = commands.iter().map(|command| command.name().to_owned());
        let mut named: BTreeSet<String> = registered.collect();
        let aliases = commands.iter().flat_map(|command| command.aliases());
        named.extend(aliases.map(|alias| (*alias).to_owned()));
        for source in &self.slash_sources {
            commands.extend(source.commands().into_iter().filter(|command| {
                let name = command.name();
                let is_plain = command.yields() && CommandSpec::is_valid_spelling(name);
                (is_plain || CommandSpec::is_valid_sourced_spelling(name))
                    && named.insert(name.to_owned())
            }));
        }
        commands
    }

    /// The terminal settings the session was built with.
    pub(crate) fn tui(&self) -> &TuiConfig {
        &self.config.tui
    }

    /// The provider api serving `model`, which is the one the session asks now.
    pub(crate) fn provider_api(&self, model: &str) -> String {
        self.endpoint(model).api
    }

    /// The secret the session read a key in use from: `model`'s own, or one a
    /// secondary role had resolved at startup.
    pub(crate) fn stored_key(&self, model: &str) -> Option<StoredKey> {
        let config = &self.config;
        let selected = config
            .resolve_again(model, &self.env, "the session's model")
            .map_or_else(
                |_| config.model.provider.clone(),
                |(model, _)| model.provider,
            );
        let roles = [&config.model_roles.summarizer, &config.model_roles.decision]
            .into_iter()
            .filter_map(|role| {
                let endpoint = if role.provider == config.model.provider {
                    config.endpoint.clone()
                } else {
                    config.endpoint_for_role(role, &self.env).ok()?
                };
                Some((role.provider.clone(), endpoint))
            });
        std::iter::once((selected, self.endpoint(model)))
            .chain(roles)
            .find_map(|(provider, endpoint)| match endpoint.key {
                KeySource::Secret(secret) => Some(StoredKey { provider, secret }),
                KeySource::Env(_) | KeySource::Unneeded => None,
            })
    }

    fn endpoint(&self, model: &str) -> Endpoint {
        // A session that cannot say what it asks is on the model it started on.
        self.config
            .resolve_again(model, &self.env, "the session's model")
            .map_or_else(|_| self.config.endpoint.clone(), |(_, endpoint)| endpoint)
    }
}

/// A session, built and ready to be driven by whichever frontend asked for it.
pub(crate) struct Built {
    pub(crate) session: Session,
    /// What the log writes to, and what a surface subscribes to.
    pub(crate) fanout: Arc<Fanout>,
    pub(crate) children: Children,
    /// The same session as a command running inside it sees it: it can start
    /// children, and it cannot drive.
    pub(crate) hosted: Arc<dyn SessionOps>,
    /// What the session is wired with, kept current across reloads.
    pub(crate) installed: Arc<Mutex<Installed>>,
    /// What the frontend should report about the session it just opened.
    pub(crate) warnings: Vec<Warning>,
    /// A command hidden behind another binary of the same name: worth knowing
    /// about, and not worth refusing.
    pub(crate) shadowed: Vec<Warning>,
    /// The models.dev refresh this session started, when it did. A surface that
    /// outlives the fetch lets it go; a run that ends first settles it.
    pub(crate) refresh: Option<tokio::task::JoinHandle<()>>,
}

/// What the model is told the answer of an automation's last run is from.
const LAST_RUN: &str = "last-run";
/// The same for what the run is for.
const ITEM: &str = "check";

/// The name the request gives the output schema. The wire format needs one, and it means
/// nothing to anything else.
const SCHEMA_NAME: &str = "answer";

/// How long a finished run waits for the catalog refresh it started: the fetch's
/// own bound, so a run never waits on it longer than the fetch itself may take.
const REFRESH_GRACE: Duration = Duration::from_secs(10);

/// Let a catalog refresh the session started finish before the process ends.
///
/// The attempt is recorded when the fetch starts, so one the runtime drops at exit
/// leaves nothing fetched and no retry for a day: a short `servo run` would then
/// never price a model from the catalog. This runs after the answer is out and the
/// session is closed, so no turn waits on it; only the process exit does, and only
/// on a run that outlives the fetch by less than [`REFRESH_GRACE`].
pub(crate) async fn settle_refresh(refresh: Option<tokio::task::JoinHandle<()>>) {
    settle_refresh_within(refresh, REFRESH_GRACE).await;
}

async fn settle_refresh_within(refresh: Option<tokio::task::JoinHandle<()>>, grace: Duration) {
    if let Some(refresh) = refresh {
        // A fetch that fails or panics only leaves the cache as it was.
        let _ = tokio::time::timeout(grace, refresh).await;
    }
}

/// Get the reviewer of the mode `auto` ready when the session is in it, so that a key
/// that is missing is found now and not at the first command. Where nobody chose the mode
/// and somebody is there to answer, it warns that Servo asks about commands instead.
async fn ready_to_review(
    permissions: &Arc<Permissions>,
    asks: bool,
) -> Result<Option<Warning>, Fail> {
    let held = Arc::clone(permissions);
    // It can wait for the keychain.
    let ready = tokio::task::spawn_blocking(move || held.ready())
        .await
        .map_err(|error| Error::Other(error.to_string()))
        .flatten();
    let problem = match ready {
        Ok(()) => return Ok(None),
        Err(Error::Invalid(problem)) => problem,
        Err(other) => other.to_string(),
    };
    if asks && permissions.asks_instead() {
        return Ok(Some(Warning::new(
            format!("no model can check commands, so Servo asks you about them: {problem}"),
            "fix it, or choose a mode with /permissions",
        )));
    }
    Err(Fail::new(
        problem,
        "fix it, or start with --permissions manual or --permissions all",
    ))
}

/// Where the session at the top of an agent's lineage works, when that is not where the
/// agent does: what a project there asks for holds for the agent too.
fn above(resumed: Option<&Resumed>, workspace: &str) -> Option<PathBuf> {
    resumed?
        .lineage
        .top_folder()
        .filter(|top| *top != Path::new(workspace))
        .map(Path::to_path_buf)
}

/// Build the session the request describes.
///
/// Every warning is returned rather than printed: the frontend that asked owns
/// the screen, and a surface that printed here would draw over itself.
pub(crate) async fn build(request: Request) -> Result<Built, Fail> {
    let Request {
        store,
        open,
        log,
        mut prepared,
        workspace,
        resuming,
        left,
        descendants,
        mut params,
        output_schema,
        limits,
        effort,
        forward,
        telemetry: telemetry_cell,
        logging: logging_cell,
        asks,
        owner_questions,
        approve,
        policy,
        first,
    } = request;
    let First {
        permissions: start,
        read_only: asked_read_only,
        name,
        run_as,
        run,
        automation,
        purpose,
        read_only_if_held,
        only_command,
        handed_off_from,
        source,
        last_answer,
        item,
        ..
    } = first;
    let purpose = match resuming {
        true => recorded_purpose(&log.events),
        false => purpose,
    };
    let recorded_read_only = recorded_read_only(&log.events);
    let recorded_only_command = recorded_only_command(&log.events);
    let only_command = match resuming {
        true => recorded_only_command.clone(),
        false => only_command,
    };
    let begins = run.is_some();
    let mut said = Said {
        limits,
        output_schema,
        approve,
        on_ask: start.on_ask,
    };
    let run = match run {
        // What else narrows what it may do is not in the log, so neither is that nobody
        // is asked.
        Some(terms) if run_as.is_some() || !prepared.overrides.entries.now().is_empty() => {
            Some(HeldRun::new(terms).approving_while_open())
        }
        Some(terms) => Some(HeldRun::new(terms)),
        None if resuming => said.over(&log.events, start.nested),
        None => None,
    };
    let Said {
        limits,
        output_schema,
        approve,
        ..
    } = said;
    // A resumed child keeps the filter it was spawned under: the session that
    // started it recorded the spec, so a resume reads that back instead of this
    // workspace's config, which would hand the child every command the config
    // hosts -- the commands its parent deliberately left out among them. A child
    // session is never owner-capable: even when a surface reopens it, its model
    // does not get to wait on a person through `ask-user`.
    let resumed = child::resumed_child(&store, &open.meta(), &prepared.plugins)?;
    if resumed.is_some() && run_as.is_some() {
        return Err(Fail::new(
            format!(
                "session {} was started by another session and keeps what that one gave it",
                open.meta().id
            ),
            "drop --agent to continue it",
        ));
    }
    let above = above(resumed.as_ref(), &workspace);
    app::narrow_from(
        above.as_deref(),
        &prepared.overrides,
        &mut prepared.config.permissions,
    )?;
    let permissions = start.hold(&prepared.config.permissions, Path::new(&workspace))?;
    let project_root = servo_agent_core::ProjectRoot::resolve(Path::new(&workspace))
        .ok()
        .map(|root| root.as_path().to_path_buf());
    permissions.configure_grants(prepared.home.as_deref(), project_root.as_deref());
    if let Some(resumed) = &resumed {
        permissions
            .hold_to(&resumed.lineage, Path::new(&workspace))
            .map_err(|error| {
                Fail::new(
                    format!(
                        "a permissions.files entry could not be kept where the session that \
                         started this one works: {error}"
                    ),
                    "change the entry, or the name of the folder that session works in",
                )
            })?;
    }
    let approval = effective_approval(asks, approve, &prepared.config.permissions);
    let headless: HeadlessPolicy = Arc::new(Mutex::new(approval.clone()));
    let sandbox: RunSandbox = Arc::new(Mutex::new(prepared.config.sandbox.clone()));
    let run_hooks = RunHooks::default();
    let mut warnings = Vec::new();
    let sensitive = prepared.sensitive_values();
    let (telemetry, telemetry_warning) = telemetry_cell.resolve_with_boundary(
        &prepared.config.telemetry,
        &sensitive,
        Some(&prepared.redaction),
    );
    warnings.extend(telemetry_warning);
    let (local_log, logging_warning) = logging_cell.resolve_with_boundary(
        prepared.home.as_deref(),
        &prepared.config.logging,
        &sensitive,
        Some(&prepared.redaction),
    );
    warnings.extend(logging_warning);

    let run_as_role = match &run_as {
        Some(spec) => Some(RunAs::of(spec, &prepared)?),
        None => None,
    };
    let missing = run_as_role.as_ref().map_or(&[][..], |it| &it.missing);
    if !missing.is_empty() {
        let it = if missing.len() == 1 { "it" } else { "them" };
        warnings.push(Warning::new(
            format!("{}, so the session works without {it}", missing.join("; ")),
            "fix the skills in the agent definition, or add the skill",
        ));
    }
    let described = prepared.overrides.agent.as_ref().map(Offered::of);
    // What a command of a read-only session starts has no write access either.
    let read_only = resumed.as_ref().is_some_and(|resumed| resumed.read_only)
        || run_as.as_ref().is_some_and(|spec| spec.read_only)
        || asked_read_only
        || (read_only_if_held && prepared.enforces_read_only())
        || recorded_read_only
        || start.parent.as_ref().is_some_and(Inherited::read_only)
        || described.as_ref().is_some_and(Offered::is_read_only);
    let enforced = read_only && prepared.enforces_read_only();
    #[cfg(target_os = "linux")]
    if resumed.is_none() && start.parent.is_none() {
        warnings.extend(no_sandbox(&prepared));
    }
    // A session another one started is told of where that one is.
    if read_only && !enforced && resumed.is_none() {
        warnings.push(unenforced_read_only(&prepared));
    }
    let role = match &resumed {
        Some(resumed) => crate::plan::Role::Child {
            base: resumed.base.clone(),
            scope: crate::plan::Scope::Names(resumed.allowed.clone()),
            no_tools: resumed.no_tools,
            agent: None,
        },
        None => crate::plan::Role::Top {
            owner: owner_questions,
            run_as: run_as_role,
            limited: !limits.is_empty(),
            read_only: read_only.then(|| read_only_note(!enforced)),
            automation: automation.is_some(),
            purpose: purpose.clone(),
            only_command: only_command.clone(),
            described: described.clone(),
        },
    };

    let mut place = Place::default();
    place.read_only = read_only;
    if let Some(held) = recorded_hold(&log.events) {
        place.hold.restore(held);
    }
    place.only_command = only_command.as_deref().map(Arc::from);
    place.reach = prepared.reach();
    let given = resumed.as_ref().map(|Resumed { limits, .. }| *limits);
    if let Some(given) = given.or(run_as.as_ref().map(|spec| spec.limits)) {
        child::check_limits_kept(&prepared.plugins, !given.is_empty())?;
        place.tree.join(&open.meta().id, None, given.into());
    }
    match &run {
        Some(run) if !run.terms().limits.is_empty() => {
            if prepared.plugins.spend_cap().is_none() {
                warnings.push(Warning::new(
                    "the budgeting plugin is disabled, so the limits of the run in this session \
                     do not hold",
                    "servo plugin enable budgeting turns it on for the next start",
                ));
            }
            run.limit(&place.tree, &open.meta().id);
        }
        _ => place.tree.limit_run(&open.meta().id, limits.into()),
    }
    place.tree.set_room(Room::new(
        store.clone(),
        crate::storage::kinds()?,
        prepared.config.session.storage.clone(),
        open.meta().id.clone(),
    ));
    let approve: RunApproval = Arc::new(Mutex::new(approve));

    // The log writes first and the broadcast second, so a surface that sees an
    // event is seeing one the log already has.
    let fanout = Fanout::new(open.append_only(), forward, FANOUT_CAPACITY, Vec::new());
    // So a surface that shows the session as it is stored can read the lines behind
    // the events it was sent.
    fanout.set_log(open.dir().join(servo_agent_core::EVENTS_FILE));
    let emitter = Emitter::new(fanout.clone());
    if let Some(telemetry) = &telemetry {
        emitter.attach_telemetry(telemetry, &open.meta().id);
    }
    if let Some(local_log) = &local_log {
        emitter.attach_logging(local_log, &open.meta().id);
    }

    // The children this session starts outlive the handles on them, so one
    // registry holds every driver: that is what lets them be ended before the
    // process is.
    let children = Children::new();
    // The knobs this run sends with its own prompt are the knobs its children send
    // with theirs: a child asks the same endpoint.
    let host: Arc<dyn ChildHost> = Arc::new(ChildSessions {
        store,
        children: children.clone(),
        params: params.clone(),
        telemetry: telemetry_cell.clone(),
        logging: logging_cell.clone(),
        policy: prepared.policy,
        overrides: prepared.overrides.clone(),
        headless: Arc::clone(&headless),
        permissions: Arc::clone(&permissions),
        sandbox: Arc::clone(&sandbox),
        hooks: run_hooks.clone(),
    });
    // After the children have theirs: only this session answers in the schema.
    if let Some(schema) = output_schema {
        params.insert("response_format".to_owned(), held::format(schema));
    }
    let plan = crate::plan::SessionPlan::build(crate::plan::PlanInput {
        open: Arc::clone(&open),
        prepared: &prepared,
        workspace: workspace.clone(),
        role,
        params,
        effort,
        parent_id: None,
        depth: 0,
        automation,
        purpose,
        handed_off_from,
        source,
        approval: Some(approval),
        parent_redaction: None,
        asks,
        approve: approve.clone(),
        socket: crate::plan::Socket::Start,
        emitter: emitter.clone(),
        host: Arc::clone(&host),
        children: children.clone(),
        policy,
        headless: Arc::clone(&headless),
        permissions: SharedPermissions {
            held: Arc::clone(&permissions),
            own: true,
            above: above.clone(),
            hooks: run_hooks,
        },
        sandbox,
        place,
    })?;
    warnings.extend(plan.warnings.iter().cloned());
    let hosting = plan.hosting.clone();
    permissions.review_with(prepared.review_source(&hosting.place().tree.limits(hosting.id())));
    // What a frontend does with it, it does for the owner.
    let hosted_handle = CurrentSession::surface(
        hosting.clone(),
        Arc::clone(&host),
        emitter.clone(),
        children.clone(),
    );
    let installed = Arc::clone(&plan.installed);
    let shadowed = plan.shadowed.clone();
    if begins {
        ready(&*plan.provider, &installed).await?;
    }
    let mut session = if resuming {
        plan.resume(
            &log,
            ResumeFindings {
                left_behind: left.left_behind,
                unsettled: left.unsettled,
                descendants: descendants.iter().map(DescendantOpen::summary).collect(),
                background: left.background,
            },
        )
    } else {
        plan.start()
    };
    // After the log has said what the session was in, because the flag is newer.
    if let Some(mode) = start.mode {
        let chosen = if start.nested {
            permissions.choose_stricter(mode)
        } else {
            permissions.choose(mode)
        };
        chosen.map_err(|error| {
            Fail::new(
                format!("--permissions {} was refused: {error}", mode.as_str()),
                "drop the flag, or check that the session directory is writable",
            )
        })?;
    }
    warnings.extend(ready_to_review(&permissions, asks).await?);
    // What the session was started with says it of an agent.
    if let Some(only) = only_command.filter(|_| recorded_only_command.is_none()) {
        session.record_only_command(&only);
    }
    // An agent of a program is described anew each time.
    if read_only && resumed.is_none() && !recorded_read_only && described.is_none() {
        session.record_read_only();
    }
    warnings.extend(session.release_without_plugin());
    if let Some(name) = &name {
        session
            .name(name)
            .map_err(|refusal| Fail::new(refusal.to_string(), "give --name a title of one line"))?;
    }
    if let Some(item) = item {
        session.read_beside_first(ITEM, item);
    }
    if let Some(answer) = last_answer {
        session.read_beside_first(LAST_RUN, answer);
    }
    session.answer_with(held::form(&installed));
    if let Some(run) = run {
        let entries = held::Entries {
            given: prepared.overrides.clone(),
            policy,
            workspace: PathBuf::from(&workspace),
            above,
            permissions: Arc::clone(&permissions),
        };
        let run = held::wired(run, asks, &approve, entries, &installed, &headless);
        session.hold_to(run).map_err(|error| {
            Fail::new(
                error.to_string(),
                "check that the session directory is writable and has free space",
            )
        })?;
    }
    // A failure leaves the cache as it was, and what it lacks unknown. The turn never
    // waits for it; a run that ends first does (see `settle_refresh`).
    let refresh = models_dev_refresh(&prepared, std::time::SystemTime::now()).map(|(url, path)| {
        tokio::spawn(async move {
            let _ = servo_agent_core::refresh_models_dev(&url, &path, std::time::SystemTime::now())
                .await;
        })
    });
    // `Session::resume` is where the interrupted results and `command.reaped`
    // are committed. A log failure there means the outcomes are still not
    // recorded, so the file stays for the next resume to apply; a commit that
    // landed despite one is replayed once, which repeats a line rather than
    // losing it. A file this run could not read is not its to remove. A new
    // session has none, and clearing it would only sync the log before the first
    // prompt.
    if resuming && left.rewrite && session.log_failure().is_none() {
        open.forget_reaped();
    }
    // The sessions below are closed after the one above them has written what it
    // found of them, and only if it did: what is in their files is the only other
    // account of it.
    if session.log_failure().is_none() {
        settle_descendants(descendants);
        // After those, because an agent's own log is where its answer is read from,
        // and it is closed there.
        CurrentSession::resume_agents(hosting, host, emitter, children.clone(), &log.events).await;
    }
    // Last, because what the log held is only read back in part from here on.
    fanout.restore_history_of(log.events, session.entries());

    logging_cell.acknowledge_warning();
    Ok(Built {
        session,
        fanout,
        children,
        hosted: hosted_handle,
        installed,
        warnings,
        shadowed,
        refresh,
    })
}

/// Have the provider ready before anything is recorded of a run that nobody will see fail:
/// its key can be missing, or behind a keychain that its owner has to unlock.
async fn ready(provider: &dyn Provider, installed: &Mutex<Installed>) -> Result<(), Fail> {
    let statuses = installed
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .statuses
        .clone();
    let _waits = Waits::say(statuses);
    let prepared = provider.prepare().await;
    // As a run whose first turn fails by it exits.
    prepared.map_err(|error| Fail::of(&error, "servo doctor checks the key").exiting(1))
}

/// Re-reads config and plugin registrations for one live session.
pub(crate) struct CliRefresher {
    pub(crate) installed: Arc<Mutex<Installed>>,
    pub(crate) changes: ChangeSources,
    pub(crate) accounts: SpendingSources,
    pub(crate) policy: ProjectConfigPolicy,
    /// The command line's `-c` overrides, which a reload reads config under too.
    pub(crate) overrides: Given,
    pub(crate) open: Arc<OpenSession>,
    pub(crate) workspace: String,
    pub(crate) host: Arc<dyn ChildHost>,
    pub(crate) children: Children,
    pub(crate) hosting: Hosting,
    pub(crate) emitter: Emitter,
    pub(crate) role: crate::plan::Role,
    /// What the run was started with, which a reload keeps: whether a person is
    /// asked, and the flag that outranks the config.
    pub(crate) asks: bool,
    pub(crate) approve: RunApproval,
    /// Read by the children this run starts.
    pub(crate) headless: HeadlessPolicy,
    pub(crate) permissions: SharedPermissions,
    /// Read by the agents this run starts.
    pub(crate) sandbox: RunSandbox,
    pub(crate) read_only: bool,
    /// Whether a run is at work whose commands get no network.
    pub(crate) offline: Arc<AtomicBool>,
    /// Whether a plugin holds the project.
    pub(crate) hold: Arc<Hold>,
    /// Whether the sandbox is what keeps it from writing, which a reload may not end.
    pub(crate) enforced: bool,
}

impl CliRefresher {
    /// Read config again for a session that asks `model`, and load the plugins it names.
    fn prepare(&self, model: &str) -> PluginResult<app::Prepared> {
        app::prepare_with_policy(
            Some(model),
            None,
            Some(Path::new(&self.workspace)),
            self.policy,
            &self.overrides,
        )
        .map_err(Fail::into_error)
        .map(|mut prepared| {
            // A session another one started stays in the run's sandbox.
            if !self.permissions.own {
                prepared.config.sandbox = self
                    .sandbox
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone();
            }
            prepared
        })
        .and_then(|prepared| self.narrowed(prepared))
    }

    /// `prepared`, with what holds above an agent's session that somebody opened.
    fn narrowed(&self, mut prepared: app::Prepared) -> PluginResult<app::Prepared> {
        app::narrow_from(
            self.permissions.above.as_deref(),
            &self.overrides,
            &mut prepared.config.permissions,
        )
        .map_err(Fail::into_error)?;
        Ok(prepared)
    }

    /// [`prepare`](Self::prepare) with the plugins the session has, registered again. What
    /// they hold for the session, such as running servers, is theirs to carry over.
    fn prepare_again(&self, model: &str, registering: Registering) -> PluginResult<app::Prepared> {
        let linked = self
            .installed
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .linked
            .clone();
        let prepare = || {
            let workspace = Some(Path::new(&self.workspace));
            let loaded = app::read_at(workspace, self.policy, &self.overrides)?;
            let config = loaded
                .config(Some((model, "--model")))
                .map_err(app::fail_from)?;
            let prices = config.price_table();
            let reading = crate::outside::Reading {
                sources: loaded.sources(),
                settings: &config.plugins,
                prices: &prices,
            };
            let plugins = crate::plugins::register_from(
                &self.overrides.plugins.again(linked, &reading),
                &config.plugins,
                &prices,
                loaded.sources(),
                Load::Again(registering),
            )
            .map_err(app::fail_plugin)?;
            app::prepare_from(&loaded, &self.overrides, Some(model), None, Some(plugins))
        };
        prepare()
            .map_err(Fail::into_error)
            .and_then(|prepared| self.narrowed(prepared))
    }

    /// Every limit on the session once its own configured one is `cap`.
    fn limits(&self, cap: SpendCap) -> Vec<SpendLimit> {
        let own = self.hosting.id();
        let mut limits = self.hosting.place().tree.limits(own);
        limits.push(SpendLimit::new(None, false, cap));
        limits
    }
}

/// Who answers an approval request: the person when there is one, otherwise the
/// flag, otherwise what the user's config says.
pub(crate) fn effective_approval(
    asks: bool,
    approve: Option<ApprovalPolicy>,
    configured: &PermissionsConfig,
) -> ApprovalReport {
    ApprovalReport::new(approve.unwrap_or(configured.headless))
        .with_asks(asks)
        .with_roots(configured.roots.clone())
        .with_hosts(configured.hosts.clone())
}

impl SessionRefresher for CliRefresher {
    fn permissions(&self, model: &str) -> PluginResult<Option<RefreshedPermissions>> {
        if !self.permissions.own {
            return Ok(None);
        }
        let prepared = self.prepare(model)?;
        let cap = prepared.plugins.spend_cap().unwrap_or_default();
        Ok(Some(RefreshedPermissions {
            review: prepared.review_source(&self.limits(cap)),
            rules: prepared.config.permissions,
        }))
    }

    fn plugin_settings(
        &self,
        plugin: &str,
    ) -> PluginResult<serde_json::Map<String, serde_json::Value>> {
        let workspace = Some(Path::new(&self.workspace));
        let loaded =
            app::read_at(workspace, self.policy, &self.overrides).map_err(Fail::into_error)?;
        // As the plugin gets them when it registers, without what is the host's.
        let plugins = loaded.prompt_setup().plugins;
        let config = servo_agent_core::plugin_config(
            &plugins,
            plugin,
            &servo_agent_plugin_sdk::HostContext::new(),
        );
        Ok(config.settings().clone())
    }

    fn save_plugin_settings(
        &self,
        plugin: &str,
        settings: &[(Vec<String>, serde_json::Value)],
    ) -> PluginResult<PathBuf> {
        let workspace = Some(Path::new(&self.workspace));
        app::sources_at(workspace, self.policy, &self.overrides)
            .and_then(|sources| {
                servo_agent_core::save_plugin_settings(&sources, plugin, settings)
                    .map_err(app::fail_from)
            })
            .map(|edit| edit.path)
            .map_err(Fail::into_error)
    }

    fn refresh(
        &self,
        settings: &SessionSettings,
        registering: Registering,
    ) -> PluginResult<SessionRefresh> {
        let model = format!("{}/{}", settings.provider, settings.model);
        let prepared = self.prepare_again(&model, registering)?;
        if self.enforced {
            still_holds_read_only(&prepared).map_err(Fail::into_error)?;
        }
        let handle: Arc<dyn SessionOps> = CurrentSession::handle(
            self.hosting.clone(),
            Arc::clone(&self.host),
            self.emitter.clone(),
            self.children.clone(),
        );
        let wired = crate::plan::wire(crate::plan::WireInput {
            prepared: &prepared,
            open: &self.open,
            workspace: &self.workspace,
            emitter: &self.emitter,
            role: &self.role,
            handle,
            existing: settings.dispatcher.clone(),
            asks: self.asks,
            approve: *self
                .approve
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()),
            headless: &self.headless,
            permissions: &self.permissions,
            read_only: self.read_only,
            offline: Arc::clone(&self.offline),
            hold: Arc::clone(&self.hold),
        })?;
        let refreshed = Installed::of(&prepared, self.role.only_command().is_some());
        let name_sources = refreshed.name_sources.clone();
        let opening_texts = refreshed.opening_texts.clone();
        let hosting = self.hosting.clone();
        let installed = Arc::clone(&self.installed);
        let headless = Arc::clone(&self.headless);
        let sandbox = Arc::clone(&self.sandbox);
        let refreshed_sandbox = prepared.config.sandbox.clone();
        let own = self.permissions.own;
        let refresh_redaction = wired.redaction.clone();
        let refreshed_posture = wired.shell.posture();
        let read_denied = prepared.attachment_read_denied();
        let lent_names = wired.lent.clone();
        let shared_approval = wired.approval.clone();
        let spend_cap = prepared.plugins.spend_cap();
        let prices = prepared.config.price_table();
        let mut hooks = self.role.hooks(&prepared, &wired.commands);
        let mut hook_timeouts =
            effective_hook_timeouts(&prepared.plugins, &prepared.config.plugins);
        let run_hooks = self.permissions.hooks.clone();
        if !own {
            run_hooks.hold(&mut hooks, &mut hook_timeouts);
        }
        let handlers = Handlers::of(&hooks, &hook_timeouts);
        let review = self
            .permissions
            .own
            .then(|| prepared.review_source(&self.limits(spend_cap.unwrap_or_default())));
        if let Some(review) = &review {
            self.permissions
                .held
                .check_review(&prepared.config.permissions, review)?;
        }
        let statuses = refreshed.statuses.clone();
        let changes = self.changes.clone();
        let change_sources = self.role.change_sources(&prepared).to_vec();
        let accounts = self.accounts.clone();
        let on_used = prepared.plugins.on_used().to_vec();
        let outside = self.overrides.plugins.clone();
        let spending_source = prepared.plugins.spending_source();
        let on_commit = Box::new(move || {
            for used in on_used {
                used.call();
            }
            outside.settle();
            changes.set(&change_sources);
            accounts.set(spending_source);
            *installed
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()) = refreshed;
            hosting.set_commands(lent_names);
            hosting.set_redaction(refresh_redaction);
            hosting.set_posture(refreshed_posture);
            hosting.set_read_denied(read_denied);
            // An agent is judged by this from its next request on.
            let tree = &hosting.place().tree;
            tree.configure(hosting.id(), spend_cap, prices);
            if own {
                run_hooks.set(handlers);
                tree.watch_statuses(statuses);
                *headless
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = shared_approval;
                *sandbox
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = refreshed_sandbox;
            }
        });
        Ok(SessionRefresh {
            prompt: wired.prompt,
            provider: wired.provider,
            reasoning: wired.reasoning,
            shell: wired.shell,
            hooks,
            hook_timeouts,
            plugins: prepared.plugins.refs(),
            context_policy: prepared.plugins.context_policy(),
            providers: Some(Arc::new(wired.providers)),
            redaction: wired.redaction,
            api: prepared.config.endpoint.api.clone(),
            executor: prepared.config.sandbox.mode.clone(),
            commands: wired.commands,
            run_commands: wired.run_commands,
            later_commands: wired.later_commands,
            dispatcher: wired.dispatcher,
            slash_commands: crate::plugins::commands(&prepared.plugins),
            name_sources,
            opening_texts,
            approval: Some(wired.approval),
            permissions: self
                .permissions
                .own
                .then(|| prepared.config.permissions.clone()),
            review,
            warnings: wired.warnings,
            ignored: config_warnings(&prepared.config),
            on_commit: Some(on_commit),
        })
    }
}

/// The setting of its own that a built-in API takes an effort in.
fn effort_setting(api: &str) -> Option<&'static str> {
    Some(match api {
        "messages" => "output_config.effort",
        "responses" => "reasoning.effort",
        "generate_content" => "generationConfig.thinkingConfig.thinkingLevel",
        "interactions" => "generation_config.thinking_level",
        _ => return None,
    })
}

/// What in a config that loads is not going to do what it says.
pub(crate) fn config_warnings(config: &Config) -> Vec<Warning> {
    let mut warnings = ignored_effort_warnings(&config.providers);
    warnings.extend(unpinned_reviewer_warning(config));
    warnings
}

/// An encoder sends an effort only from the session's level, so one a config
/// still sets in `extra_body` is named rather than silently dropped.
fn ignored_effort_warnings(providers: &BTreeMap<String, ProviderConfig>) -> Vec<Warning> {
    providers
        .iter()
        .flat_map(|(name, provider)| {
            let extra = &provider.extra_body;
            let everywhere = extra
                .contains_key("reasoning_effort")
                .then_some("reasoning_effort");
            let set = |setting: &&str| {
                let mut keys = setting.split('.');
                let outer = keys.next().and_then(|key| extra.get(key));
                keys.fold(outer, |value, key| value?.get(key))
                    .is_some_and(|effort| !effort.is_null())
            };
            let nested = provider
                .possible_apis()
                .into_iter()
                .filter_map(effort_setting)
                .filter(set);
            everywhere
                .into_iter()
                .chain(nested)
                .map(move |key| (name, key))
        })
        .map(|(name, key)| {
            Warning::new(
                format!(
                    "providers.{name}.extra_body.{key} is ignored: declare the levels \
                     in providers.{name}.capabilities.reasoning.efforts and the default in \
                     providers.{name}.models.<id>.default_reasoning_effort"
                ),
                format!(
                    "remove providers.{name}.extra_body.{key} and set session \
                     reasoning effort or declare it in the provider's capabilities"
                ),
            )
        })
        .collect()
}

/// A decision model is judged by a cutoff that fits one version of it, and an alias
/// can move to another without notice.
fn unpinned_reviewer_warning(config: &Config) -> Option<Warning> {
    let reviewer = &config.reviewer.as_ref()?.model;
    let provider = config.providers.get(&reviewer.provider)?;
    if provider.api_for(&reviewer.id) != servo_agent_core::SYSTEMONE_API
        || !reviewer.id.ends_with("latest")
    {
        return None;
    }
    let model = format!("{}/{}", reviewer.provider, reviewer.id);
    Some(Warning::new(
        format!(
            "commands are reviewed by {model}, an alias that can move to a version its \
             cutoff does not fit"
        ),
        "name a version of the model in model.permissions, such as jev-1.16.0",
    ))
}

/// Refuse an explicit effort the prepared model does not declare.
pub(crate) fn validate_reasoning(
    prepared: &app::Prepared,
    reasoning: &servo_agent_core::ReasoningProfile,
    effort: &ReasoningEffort,
) -> Result<(), Fail> {
    if reasoning.supports(effort) {
        return Ok(());
    }
    let model = &prepared.config.model;
    let hint = if reasoning.supported.is_empty() {
        REASONING_CAPABILITIES_HINT.to_owned()
    } else {
        format!(
            "pass a supported level with --effort, or clear the override; to allow another, \
             {REASONING_CAPABILITIES_HINT}"
        )
    };
    Err(Fail::new(
        reasoning.refusal_problem(&model.provider, &model.id, effort),
        hint,
    ))
}

/// Store the prompt a session will send, or refuse to run it.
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

/// The per-plugin hook timeouts, from `<id>.hook_timeout_s`.
///
/// Seconds, and at least one: a zero would turn every hook into an instant
/// timeout, which is a plugin quietly switched off. A plugin that should not run
/// hooks at all is one whose settings say `disabled`.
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

/// The catalog to fetch and the cache file to write, when this session should ask
/// models.dev for a fresher list of context windows, prices, and capability facts.
///
/// A model needs it unless the config states everything the catalog would supply
/// for it: its `context_window`, its `pricing`, and the capabilities the catalog
/// has facts about (the reasoning echo, the input parts, and any request knob a
/// fact could refuse). What is stated wins and settles that part; the rest is
/// still the catalog's to supply. Cache rates alone do not price a model. What it
/// fetches is read by the next session: this one never waits for it.
pub(crate) fn models_dev_refresh(
    prepared: &app::Prepared,
    now: std::time::SystemTime,
) -> Option<(String, PathBuf)> {
    // Only what the config states is settled: a window, a price, or a fact the
    // cache supplies is the very thing a refresh keeps current.
    let model = &prepared.config.model;
    let configured = prepared.config.configured_context_window(model).is_some()
        && prepared.config.configured_pricing(model)
        && prepared.config.configured_capabilities(model);
    if configured {
        return None;
    }
    due_catalog(prepared, now)
}

/// The catalog to fetch and the cache file to write, when the cache is due for it.
///
/// The fetch is skipped while the cache is fresh and has prices and facts (one an
/// older build wrote lacks them), within a day of the last attempt (a failed one
/// included), when `SERVO_MODELS_DEV_URL` is empty, and, outside a release
/// build's tests, when it is unset.
pub(crate) fn due_catalog(
    prepared: &app::Prepared,
    now: std::time::SystemTime,
) -> Option<(String, PathBuf)> {
    due(
        &prepared.env,
        prepared.home.as_deref(),
        &prepared.config.catalog,
        now,
    )
}

/// [`due_catalog`] for what is known before a session is prepared: `catalog` is what
/// `home` holds.
pub(crate) fn due(
    env: &BTreeMap<String, String>,
    home: Option<&Path>,
    catalog: &servo_agent_core::ModelCatalog,
    now: std::time::SystemTime,
) -> Option<(String, PathBuf)> {
    let url = match env.get(servo_agent_core::MODELS_DEV_URL_VARIABLE) {
        Some(url) if url.is_empty() => return None,
        Some(url) => url.clone(),
        None if cfg!(test) => return None,
        None => servo_agent_core::MODELS_DEV_URL.to_owned(),
    };
    let path = servo_agent_core::ModelCatalog::cache_path(home?);
    let due = catalog.refresh_due(now, servo_agent_core::MODELS_DEV_MAX_AGE);
    due.then_some((url, path))
}

/// Each plugin's hook timeout: what its manifest declares, then what the config
/// sets for it, so `<id>.hook_timeout_s` overrides a plugin's own default.
pub(crate) fn effective_hook_timeouts(
    plugins: &servo_agent_core::PluginSet,
    settings: &BTreeMap<String, Map<String, Value>>,
) -> BTreeMap<String, Duration> {
    let mut timeouts = plugins.default_hook_timeouts();
    timeouts.extend(hook_timeouts(settings));
    timeouts
}

#[cfg(test)]
pub(crate) mod tests;

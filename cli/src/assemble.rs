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
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value};

use servo_agent_core::{
    BlobStore, ChildHost, Children, Config, CurrentSession, Descendant, DiscardEvents, Dispatcher,
    Emitter, Endpoint, FANOUT_CAPACITY, Fanout, Hosting, Identity, KeySource, LockedDir,
    ModelSelector, OpenSession, PermissionsConfig, ProviderConfig, REASONING_CAPABILITIES_HINT,
    ReasoningSelector, ResumeFindings, Session, SessionRefresh, SessionRefresher, SessionSettings,
    SessionStore, SharedContext, StoreError, StoredKey, turn_left_open,
};
use servo_agent_core::{EventSink, ProjectConfigPolicy};
use servo_agent_sdk::{
    ApprovalPolicy, ApprovalReport, Error, ReasoningEffort, ReasoningInfo, SessionId,
};
use servo_agent_sdk::{
    PromptAdornment, Reaped, RegisteredCommand, Result as PluginResult, SessionDriver,
    SessionHandle, SessionOps, SessionRef, SlashCommandEntry,
};

use crate::app;
use crate::args::{Fail, Resume};
use crate::child::{self, ChildSessions, HeadlessPolicy};
use crate::logging::LoggingCell;
use crate::manager::NO_SESSION;
use crate::sessions;
use crate::telemetry::TelemetryCell;

use crate::version::VERSION as SERVO_VERSION;

/// The store, and the session's lock with every command a killed servo left
/// running already settled.
pub(crate) struct Opening {
    pub(crate) store: SessionStore,
    /// The directory this process was started in, as the store spells it.
    pub(crate) cwd: String,
    /// The lock a resume holds, from here until its log is read.
    pub(crate) locked: Option<LockedDir>,
    /// The verdicts on the commands a killed servo left behind.
    pub(crate) left_behind: Vec<Reaped>,
    /// Whether this run may rewrite the file those verdicts were written to.
    pub(crate) rewrite: bool,
    /// Whether the pass left a record of its own that it could not settle, or could
    /// not list the sessions it started, so what they left running was not looked
    /// for. Each session below says for itself whether it was settled.
    pub(crate) unsettled: bool,
    /// What the reconciliation could not do, one bare message each.
    ///
    /// Returned for the same reason as `skipped`: a command that may still be
    /// running is something the person has to be told, and the frontend that
    /// asked owns the screen. The messages carry no `warning:` of their own, so
    /// whatever prints them adds the one label it always does.
    pub(crate) recovery: Vec<String>,
    /// Sessions a latest-lookup had to pass over, one line each.
    ///
    /// The newest session may be one the store cannot read, and resuming an older
    /// one without a word would look like the newest conversation simply
    /// continued. Returned rather than printed because a surface decides where a
    /// line like this can be seen without wrecking its layout.
    pub(crate) skipped: Vec<String>,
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
    /// What became of the process groups this session left running.
    reaped: Vec<Reaped>,
    /// Whether this run may rewrite the file those verdicts were read from.
    rewrite: bool,
    /// Whether work it left running may still be: a record in its `run/` could not
    /// be settled, it could not be reached or its log read, or the sessions it
    /// started could not be listed.
    unsettled: bool,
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
            reaped: Vec::new(),
            rewrite: false,
            unsettled: true,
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
            self.summary().settle(&open.log(), &emitter);
            if emitter.failure().is_some() {
                // The turn stays open and the verdicts stay where they are, which is
                // what makes the next resume of the session above do this again.
                return None;
            }
            if self.rewrite {
                open.forget_reaped();
            }
        }
        Some(self.children)
    }

    /// What the resumed session is told about this one and everything below it.
    pub(crate) fn summary(&self) -> Descendant {
        Descendant {
            id: self.id.clone(),
            interrupted: self.interrupted,
            reaped: self.reaped.clone(),
            unsettled: self.unsettled,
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
fn settle_below(store: &SessionStore, parent: &SessionId, recovery: &mut Vec<String>) -> Below {
    // A session is visited once: a log that names an ancestor, or a session twice,
    // would otherwise be locked by a process that already holds it.
    let mut seen = BTreeSet::from([parent.clone()]);
    walk(store, parent, 1, &mut seen, recovery)
}

/// A line for the person, with nothing in it a terminal would act on: the ids and
/// paths in it come out of files a person can edit.
fn said(line: String) -> String {
    servo_agent_sdk::display_safe(&line).into_owned()
}

fn walk(
    store: &SessionStore,
    parent: &SessionId,
    depth: usize,
    seen: &mut BTreeSet<SessionId>,
    recovery: &mut Vec<String>,
) -> Below {
    let children = match store.children_of(parent) {
        Ok(children) => children,
        Err(error) => {
            recovery.push(said(format!(
                "the sessions that session {parent} started could not be listed, so what they \
                 left running was not looked for: {error}"
            )));
            return Below {
                nodes: Vec::new(),
                unlisted: true,
            };
        }
    };
    // Past the bound only a log that names a session is refused: the session at
    // the deepest level starts none, and is asked like any other.
    if depth > DEEPEST && !children.is_empty() {
        recovery.push(said(format!(
            "session {parent} names sessions more than {DEEPEST} levels down, which no session can \
             start; what they left running was not looked for"
        )));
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
                recovery.push(said(format!(
                    "session {id} is held open{holder}; its own work is settled there"
                )));
                nodes.push(DescendantOpen::unreachable(id));
                continue;
            }
            Err(error) => {
                recovery.push(said(format!(
                    "session {id} could not be opened to settle what it left running: {error}"
                )));
                nodes.push(DescendantOpen::unreachable(id));
                continue;
            }
        };
        let (reaped, rewrite, unsettled, lines) = crate::run::reconcile(&locked);
        recovery.extend(
            lines
                .into_iter()
                .map(|line| said(format!("session {id}: {line}"))),
        );
        let (open, interrupted, unreadable) =
            match locked.into_session().and_then(OpenSession::scan) {
                Ok(open) => {
                    let interrupted = turn_left_open(open.events());
                    (Some(Arc::new(open)), interrupted, false)
                }
                // Made and never started: nothing ran in it.
                Err(StoreError::NotInitialized(_)) => continue,
                Err(error) => {
                    recovery.push(said(format!(
                        "session {id} could not be read, so its log was not closed: {error}"
                    )));
                    (None, false, true)
                }
            };
        // Below a session whose log would not read are still sessions: the file that
        // names them is read without being parsed whole.
        let below = walk(store, &id, depth + 1, seen, recovery);
        nodes.push(DescendantOpen {
            id,
            open,
            reaped,
            rewrite,
            unsettled: unsettled || unreadable || below.unlisted,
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
impl From<OpenError> for servo_agent_sdk::Error {
    fn from(error: OpenError) -> Self {
        match error {
            OpenError::Locked(fail) => Self::Locked(fail.message().to_owned()),
            // The one absence is spelled so a frontend can tell it from a resume
            // that failed for a reason of its own, such as a lock or a config.
            OpenError::Absent(_) => Self::Invalid(NO_SESSION.to_owned()),
            OpenError::Other(fail) => Self::Other(fail.message().to_owned()),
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
    let (left_behind, rewrite, unsettled, recovery, descendants) = match locked.as_ref() {
        Some(locked) => {
            let (left_behind, rewrite, unsettled, mut recovery) = crate::run::reconcile(locked);
            // The sessions below it are settled right after its own commands, for the
            // same reason: nothing that can fail has run yet.
            let below = settle_below(&store, locked.id(), &mut recovery);
            (
                left_behind,
                rewrite,
                unsettled || below.unlisted,
                recovery,
                below.nodes,
            )
        }
        None => (Vec::new(), true, false, Vec::new(), Vec::new()),
    };
    Ok(Opening {
        store,
        cwd,
        locked,
        left_behind,
        rewrite,
        unsettled,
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
    skipped: &mut Vec<String>,
) -> Result<LockedDir, OpenError> {
    let id = match request {
        // A prefix is resolved to the one id it names before anything is locked,
        // so the lock and the reconciliation after it are the resume's own and
        // not a directory joined onto the store root.
        Resume::Id(id) => store.resolve(id).map_err(missing)?,
        Resume::Latest => {
            let (id, bypassed) = store.latest_in(here).map_err(missing)?;
            skipped.extend(bypassed.iter().map(sessions::skipped_message));
            id
        }
    };
    store.lock_only(&id).map_err(|error| match error {
        StoreError::SessionLocked { .. } => OpenError::Locked(sessions::fail(error)),
        _ => OpenError::Other(sessions::fail(error)),
    })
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
pub(crate) fn scan(locked: LockedDir) -> Result<(OpenSession, Option<String>), OpenError> {
    // Classified here too: a directory the store never started is an absence, and
    // a frontend that was told "no session to resume" for the lock cannot be told
    // something else for the same absence a step later.
    let open = locked.into_session().map_err(missing)?;
    let open = open.scan().map_err(missing)?;
    let warning = crate::run::torn_log_warning(open.dropped_bytes());
    Ok((open, warning))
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

/// The config, the plugins and the shell a session is about to run in.
pub(crate) fn prepare(spec: Option<&str>, cwd: Option<&str>) -> Result<app::Prepared, Fail> {
    // A run and a surface are both the top of the tree: nothing spawned above
    // them to inherit a model from. The stored directory is the workspace's, so
    // the project layers are the session's and not wherever this was typed.
    prepare_with_policy(spec, cwd, ProjectConfigPolicy::RequireTrust)
}

/// [`prepare`], deciding what to do with an untrusted project's gated config.
pub(crate) fn prepare_with_policy(
    spec: Option<&str>,
    cwd: Option<&str>,
    policy: ProjectConfigPolicy,
) -> Result<app::Prepared, Fail> {
    app::prepare_with_policy(spec, None, cwd.map(Path::new), policy)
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
    pub(crate) prepared: app::Prepared,
    /// The directory the session runs in, as the store spells it.
    pub(crate) workspace: String,
    /// Whether `open` is a log this run is picking back up.
    pub(crate) resuming: bool,
    pub(crate) left_behind: Vec<Reaped>,
    pub(crate) rewrite: bool,
    pub(crate) unsettled: bool,
    /// The sessions below the one being resumed: those whose log was read are held
    /// locked until it has said what it found.
    pub(crate) descendants: Vec<DescendantOpen>,
    /// What the request carries besides the prompt, such as a streamed reply.
    pub(crate) params: Map<String, Value>,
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
}

/// The wiring an open session runs on, as of its build or its last reload.
///
/// An edit to the config moves nothing until a reload, so what `/plugin` refuses
/// to take away is read from here and not from the file.
pub(crate) struct Installed {
    config: Config,
    env: BTreeMap<String, String>,
    pub(crate) context_policy: String,
    pub(crate) slash_commands: Vec<Arc<SlashCommandEntry>>,
    pub(crate) prompt_adornments: Vec<Arc<dyn PromptAdornment>>,
}

impl Installed {
    fn of(prepared: &app::Prepared) -> Self {
        Self {
            config: prepared.config.clone(),
            env: prepared.env.clone(),
            context_policy: prepared.plugins.context_policy().id().to_owned(),
            slash_commands: crate::plugins::commands(&prepared.plugins),
            prompt_adornments: crate::plugins::adornments(&prepared.plugins),
        }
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
                KeySource::Env(_) => None,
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
    pub(crate) hosted: Arc<dyn SessionHandle>,
    /// What the session is wired with, kept current across reloads.
    pub(crate) installed: Arc<Mutex<Installed>>,
    /// What the frontend should report about the session it just opened.
    pub(crate) warnings: Vec<String>,
    /// A command hidden behind another binary of the same name: worth knowing
    /// about, and not worth refusing.
    pub(crate) shadowed: Vec<String>,
    /// The models.dev refresh this session started, when it did. A surface that
    /// outlives the fetch lets it go; a run that ends first settles it.
    pub(crate) refresh: Option<tokio::task::JoinHandle<()>>,
}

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

/// Build the session the request describes.
///
/// Every warning is returned rather than printed: the frontend that asked owns
/// the screen, and a surface that printed here would draw over itself.
pub(crate) async fn build(request: Request) -> Result<Built, Fail> {
    let Request {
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
        forward,
        telemetry: telemetry_cell,
        logging: logging_cell,
        asks,
        owner_questions,
        approve,
        policy,
    } = request;
    let approval = effective_approval(asks, approve, &prepared.config.permissions);
    let headless: HeadlessPolicy = Arc::new(Mutex::new(approval.clone()));
    let mut warnings = Vec::new();
    let sensitive = prepared.sensitive_values();
    let (telemetry, telemetry_warning) =
        telemetry_cell.resolve(&prepared.config.telemetry, &sensitive);
    warnings.extend(telemetry_warning);
    let (local_log, logging_warning) = logging_cell.resolve(
        prepared.home.as_deref(),
        &prepared.config.logging,
        &sensitive,
    );
    warnings.extend(logging_warning);

    // What this session hosts, and the prompt that says so. A resumed child keeps
    // the filter it was spawned under: the session that started it recorded the
    // spec, so a resume reads that back instead of this workspace's config, which
    // would hand the child every command the config hosts -- the commands its
    // parent deliberately left out among them.
    let resumed = child::resumed_child(&store, &open.meta(), &prepared.plugins)?;
    let prompt_mode = match &resumed {
        Some(resumed) => PromptMode::Child(resumed.base.clone()),
        None => PromptMode::Top,
    };
    // A child session is never owner-capable: even when a surface reopens it,
    // its model does not get to wait on a person through `ask-user`.
    let owner = owner_questions && resumed.is_none();
    let allowed = resumed.as_ref().map(|resumed| resumed.allowed.clone());
    let hosted: Vec<String> = prepared
        .command_names(owner)
        .into_iter()
        .filter(|name| {
            allowed
                .as_ref()
                .is_none_or(|allowed| allowed.contains(name))
        })
        .collect();
    // A spawned session describes the commands it hosts and not the ones it does
    // not, and keeps the base its spawn put in place: the index in its prompt is
    // what a model reads to decide what to try, and the base is the role it was
    // started with.
    let prompt = match &resumed {
        Some(resumed) => prepared.child_prompt(&workspace, &hosted, resumed.base.as_deref()),
        None => prepared.prompt_for(&workspace, owner),
    };
    // Redact before the prompt is stored and hashed, so the blob, its hash in
    // `session.created` / `session.resumed`, and the bytes sent to the model all
    // agree and no secret from a contribution reaches the session log.
    let redaction = prepared.redaction();
    let prompt = redaction.redact_prompt(&prompt);
    warnings.extend(app::budget_warning(&prompt));
    warnings.extend(ignored_effort_warnings(&prepared.config.providers));

    // The log writes first and the broadcast second, so a surface that sees an
    // event is seeing one the log already has.
    let fanout = Fanout::new(
        open.append_only(),
        forward,
        FANOUT_CAPACITY,
        open.events().to_vec(),
    );
    let emitter = Emitter::new(fanout.clone());
    if let Some(telemetry) = &telemetry {
        emitter.attach_telemetry(telemetry, &open.meta().id);
    }
    if let Some(local_log) = &local_log {
        emitter.attach_logging(local_log, &open.meta().id);
    }

    // The session's command socket, before the shell: what a shell needs to find
    // a plugin command by name is the `PATH` entry the dispatcher installs, and
    // what a `bash` call needs to have its invocations attributed is the same
    // handle. A session whose plugins host no command gets neither.
    // The children this session starts outlive the handles on them, so one
    // registry holds every driver: that is what lets them be ended before the
    // process is.
    let children = Children::new();
    // The knobs this run sends with its own prompt are the knobs its children send
    // with theirs: a child asks the same endpoint.
    let host: Arc<dyn ChildHost> = ChildSessions::new(
        store.clone(),
        children.clone(),
        params.clone(),
        telemetry_cell.clone(),
        logging_cell.clone(),
        prepared.policy,
        Arc::clone(&headless),
    );
    // Shared with the session below, so a `/model` switch reaches the children
    // started after it rather than being inherited from startup's answer.
    let selector = ModelSelector::new(prepared.config.model_selector());
    let reasoning = prepared.config.reasoning_profile(&prepared.config.model);
    if let Some(effort) = &effort {
        validate_reasoning(&prepared, &reasoning, effort)?;
    }
    let initial_reasoning = ReasoningInfo {
        effort: effort
            .as_ref()
            .or(reasoning.default.as_ref())
            .map(|effort| effort.as_str().to_owned()),
        supported: reasoning
            .supported
            .iter()
            .map(|effort| effort.as_str().to_owned())
            .collect(),
    };
    let reasoning_selector = ReasoningSelector::new(initial_reasoning);
    // Made before the session is, and installed on it below: a child spawned
    // before the session's first turn writes the session's identity through this
    // rather than committing a link that comes before the record it belongs to.
    let identity = Identity::pending();
    // What the session publishes about its context, which a command running in it
    // reads because the session cannot be asked while the command runs.
    let context = SharedContext::default();
    let posture = Arc::new(Mutex::new(None));
    let hosting = Hosting::new(open.meta().id.clone(), open.meta().depth, &workspace)
        .with_dir(open.dir())
        // What this session hosts and the model it asks: every child of it
        // inherits both, and the child's filter can only narrow the first.
        .with_commands(hosted)
        .with_model(selector.clone())
        .with_reasoning(reasoning_selector.clone())
        .with_identity(identity.clone())
        .with_context(context.clone())
        .with_redaction(redaction.clone())
        .with_posture(Arc::clone(&posture));
    let hosted_handle: Arc<dyn SessionHandle> = CurrentSession::handle(
        hosting.clone(),
        host.clone(),
        emitter.clone(),
        children.clone(),
    );
    // One executor serves the shell and every external command: they share its
    // process-group semantics and the session's guard directory, so a killed
    // servo finds both the same way.
    let executor = prepared.create_executor_with_redaction(
        Path::new(&workspace),
        Some(open.as_ref()),
        Some(&emitter),
        &redaction,
    )?;
    let commands: Vec<RegisteredCommand> = prepared
        .hosted_commands(executor.clone(), Some(&open.run_dir()), owner)
        .into_iter()
        .filter(|registered| {
            allowed
                .as_ref()
                .is_none_or(|allowed| allowed.contains(&registered.spec().name))
        })
        .collect();
    let dispatcher = start_dispatcher(
        Some(open.meta().id.clone()),
        Some(open.bin_dir()),
        &commands,
        emitter.clone(),
        Some(hosted_handle.clone()),
    )?;
    let shadowed = dispatcher
        .as_deref()
        .map_or_else(Vec::new, |dispatcher| dispatcher.warnings().to_vec());

    let extra_env = dispatcher
        .as_ref()
        .map_or_else(Vec::new, |dispatcher| dispatcher.shell_env());

    // The shell a session runs in, which is the one the config shapes: a timeout,
    // an output limit, and the session's own `outputs/` directory. What a killed
    // servo left running was already settled by `opening`.
    let shell = prepared.shell_over(
        executor,
        Path::new(&workspace),
        Some(open.as_ref()),
        &extra_env,
    );
    hosting.set_posture(shell.posture());
    if let Some(background) = shell.background() {
        hosting.set_background(background);
    }

    // The prompt is stored as well as hashed, so the one this session ran with
    // can be read back. A record pointing at a blob that was never written
    // cannot be rebuilt once the date or the directory changes, so this fails
    // before the first event is committed or any request is sent.
    store_prompt(&open, prompt.text())?;
    let provider = prepared.provider()?;
    if let Some(effort) = &effort {
        provider.accepts_reasoning_effort(effort).map_err(|error| {
            Fail::new(
                format!(
                    "provider `{}` cannot carry reasoning effort `{effort}`",
                    prepared.config.model.provider
                ),
                error.to_string(),
            )
        })?;
    }

    let blobs: Arc<dyn BlobStore> = open.clone();
    let workspace_for_reload = workspace.clone();
    let refresh_emitter = emitter.clone();
    let settings = SessionSettings {
        session_id: open.meta().id.clone(),
        // Only `spawn` reaches this path with a parent, and it does not come
        // through here: a session a frontend opened is at the top.
        parent_id: None,
        depth: 0,
        cwd: workspace,
        model: prepared.config.model.id.clone(),
        provider: prepared.config.model.provider.clone(),
        api: prepared.config.endpoint.api.clone(),
        executor: prepared.config.sandbox.mode.clone(),
        servo_version: SERVO_VERSION.to_owned(),
        plugins: prepared.plugins.refs(),
        params,
        reasoning: reasoning.clone(),
        reasoning_effort: effort,
        providers: Some(Arc::new(prepared.providers())),
        retry: servo_agent_core::RetryPolicy::default(),
        blobs: Some(blobs),
        dispatcher,
        hooks: prepared.plugins.hooks().to_vec(),
        hook_timeouts: effective_hook_timeouts(&prepared.plugins, &prepared.config.plugins),
        session_dir: Some(open.dir().to_path_buf()),
    };
    let mut session = if resuming {
        Session::resume(
            settings,
            prompt,
            provider,
            shell,
            emitter,
            &open.log(),
            ResumeFindings {
                left_behind,
                unsettled,
                descendants: descendants.iter().map(DescendantOpen::summary).collect(),
            },
        )
    } else {
        Session::start(settings, prompt, provider, shell, emitter)
    };
    // A failure leaves the cache as it was, and what it lacks unknown. The turn never
    // waits for it; a run that ends first does (see `settle_refresh`).
    let refresh = models_dev_refresh(&prepared, std::time::SystemTime::now()).map(|(url, path)| {
        tokio::spawn(async move {
            let _ = servo_agent_core::refresh_models_dev(&url, &path, std::time::SystemTime::now())
                .await;
        })
    });
    session.set_redaction(redaction);
    session.set_approvals(approval);
    if owner {
        session.enable_owner_questions();
    }
    session.share_model(&selector);
    session.share_reasoning(&reasoning_selector);
    session.share_context(&context);
    if resumed.as_ref().is_some_and(|resumed| resumed.no_tools) {
        session.disable_tools();
    }
    session.set_session_handle(hosted_handle.clone());
    session.share_faults(&hosting.faults());
    session.share_identity(&identity);
    session.set_auto_title(prepared.config.session.auto_title);
    session.set_context_policy(prepared.plugins.context_policy());
    let installed = Arc::new(Mutex::new(Installed::of(&prepared)));
    session.set_refresher(Arc::new(CliRefresher {
        installed: Arc::clone(&installed),
        policy,
        open: Arc::clone(&open),
        workspace: workspace_for_reload,
        owner_questions: owner,
        host,
        children: children.clone(),
        hosting,
        emitter: refresh_emitter,
        allowed,
        prompt_mode,
        asks,
        approve,
        headless,
    }));
    // `Session::resume` is where the interrupted results and `command.reaped`
    // are committed. A log failure there means the outcomes are still not
    // recorded, so the file stays for the next resume to apply; a commit that
    // landed despite one is replayed once, which repeats a line rather than
    // losing it. A file this run could not read is not its to remove.
    if session.log_failure().is_none() && rewrite {
        open.forget_reaped();
    }
    // The sessions below are closed after the one above them has written what it
    // found of them, and only if it did: what is in their files is the only other
    // account of it.
    if session.log_failure().is_none() {
        settle_descendants(descendants);
    }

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

/// Which prompt shape a session gets when its config is reloaded.
enum PromptMode {
    Top,
    Child(Option<String>),
}

/// Re-reads config and plugin registrations for one live session.
struct CliRefresher {
    installed: Arc<Mutex<Installed>>,
    policy: ProjectConfigPolicy,
    open: Arc<OpenSession>,
    workspace: String,
    host: Arc<dyn ChildHost>,
    children: Children,
    hosting: Hosting,
    emitter: Emitter,
    allowed: Option<Vec<String>>,
    prompt_mode: PromptMode,
    /// What the run was started with, which a reload keeps: whether a person is
    /// asked, and the flag that outranks the config.
    asks: bool,
    owner_questions: bool,
    approve: Option<ApprovalPolicy>,
    /// Read by the children this run starts.
    headless: HeadlessPolicy,
}

/// Who answers an approval request: the person when there is one, otherwise the
/// flag, otherwise what the user's config says.
fn effective_approval(
    asks: bool,
    approve: Option<ApprovalPolicy>,
    configured: &PermissionsConfig,
) -> ApprovalReport {
    ApprovalReport {
        asks,
        headless: approve.unwrap_or(configured.headless),
        roots: configured.roots.clone(),
        hosts: configured.hosts.clone(),
    }
}

impl SessionRefresher for CliRefresher {
    fn refresh(&self, settings: &SessionSettings) -> PluginResult<SessionRefresh> {
        let spec = format!("{}/{}", settings.provider, settings.model);
        let prepared = app::prepare_with_policy(
            Some(&spec),
            None,
            Some(Path::new(&self.workspace)),
            self.policy,
        )
        .map_err(|fail| Error::Other(fail.message()))?;
        let allows = |name: &str| {
            self.allowed
                .as_ref()
                .is_none_or(|allowed| allowed.contains(&name.to_owned()))
        };
        let hosted_names: Vec<String> = prepared
            .command_names(self.owner_questions)
            .into_iter()
            .filter(|name| allows(name))
            .collect();
        let prompt = match &self.prompt_mode {
            PromptMode::Top => prepared.prompt_for(&self.workspace, self.owner_questions),
            PromptMode::Child(base) => {
                prepared.child_prompt(&self.workspace, &hosted_names, base.as_deref())
            }
        };
        let redaction = prepared.redaction();
        let prompt = redaction.redact_prompt(&prompt);
        // Everything a start on this config would have said; the session adds
        // what only it can see.
        let mut warnings = prepared.plugins.warnings().to_vec();
        warnings.extend(app::budget_warning(&prompt));
        warnings.extend(ignored_effort_warnings(&prepared.config.providers));
        let provider = prepared
            .provider()
            .map_err(|fail| Error::Other(fail.message()))?;
        let executor = prepared
            .create_executor_with_redaction(
                Path::new(&self.workspace),
                Some(self.open.as_ref()),
                Some(&self.emitter),
                &redaction,
            )
            .map_err(|fail| Error::Other(fail.message()))?;
        let commands: Vec<RegisteredCommand> = prepared
            .hosted_commands(
                executor.clone(),
                Some(&self.open.run_dir()),
                self.owner_questions,
            )
            .into_iter()
            .filter(|registered| allows(&registered.spec().name))
            .collect();
        let dispatcher = if settings.dispatcher.is_none() && !commands.is_empty() {
            let handle: Arc<dyn SessionHandle> = CurrentSession::handle(
                self.hosting.clone(),
                Arc::clone(&self.host),
                self.emitter.clone(),
                self.children.clone(),
            );
            Dispatcher::prepare(
                Some(settings.session_id.clone()),
                Some(self.open.bin_dir()),
                &commands,
                self.emitter.clone(),
                Some(handle),
            )
            .map(|dispatcher| Some(Arc::new(dispatcher)))
            .map_err(|error| Error::Other(error.to_string()))?
        } else {
            None
        };
        let extra_env = settings
            .dispatcher
            .as_ref()
            .or(dispatcher.as_ref())
            .map_or_else(Vec::new, |dispatcher| dispatcher.shell_env());
        let shell = prepared.shell_over(
            executor,
            Path::new(&self.workspace),
            Some(self.open.as_ref()),
            &extra_env,
        );
        let refreshed_posture = shell.posture();
        let approval = effective_approval(self.asks, self.approve, &prepared.config.permissions);
        let headless = Arc::clone(&self.headless);
        let shared_approval = approval.clone();
        let refresh_redaction = redaction.clone();
        let hosting = self.hosting.clone();
        let installed = Arc::clone(&self.installed);
        let refreshed = Installed::of(&prepared);
        let on_commit = Box::new(move || {
            *installed
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()) = refreshed;
            hosting.set_commands(hosted_names);
            hosting.set_redaction(refresh_redaction);
            hosting.set_posture(refreshed_posture);
            *headless
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = shared_approval;
        });
        Ok(SessionRefresh {
            prompt,
            provider,
            reasoning: prepared.config.reasoning_profile(&prepared.config.model),
            shell,
            hooks: prepared.plugins.hooks().to_vec(),
            hook_timeouts: effective_hook_timeouts(&prepared.plugins, &prepared.config.plugins),
            plugins: prepared.plugins.refs(),
            context_policy: prepared.plugins.context_policy(),
            providers: Some(Arc::new(prepared.providers())),
            redaction,
            api: prepared.config.endpoint.api.clone(),
            executor: prepared.config.sandbox.mode.clone(),
            commands,
            dispatcher,
            slash_commands: crate::plugins::commands(&prepared.plugins),
            prompt_adornments: crate::plugins::adornments(&prepared.plugins),
            approval: Some(approval),
            warnings,
            on_commit: Some(on_commit),
        })
    }
}

/// The encoder sends `reasoning_effort` only from the session's level, so one a
/// config still sets in `extra_body` is named rather than silently dropped.
fn ignored_effort_warnings(providers: &BTreeMap<String, ProviderConfig>) -> Vec<String> {
    providers
        .iter()
        .filter(|(_, provider)| provider.extra_body.contains_key("reasoning_effort"))
        .map(|(name, _)| {
            format!(
                "providers.{name}.extra_body.reasoning_effort is ignored: declare the levels in \
                 providers.{name}.capabilities.reasoning.efforts and the default in \
                 providers.{name}.models.<id>.default_reasoning_effort"
            )
        })
        .collect()
}

/// Refuse an explicit effort the prepared model does not declare.
fn validate_reasoning(
    prepared: &app::Prepared,
    reasoning: &servo_agent_core::ReasoningProfile,
    effort: &ReasoningEffort,
) -> Result<(), Fail> {
    if reasoning.supports(effort) {
        return Ok(());
    }
    let provider = &prepared.config.model.provider;
    let model = &prepared.config.model.id;
    if reasoning.supported.is_empty() {
        return Err(Fail::new(
            format!(
                "provider `{provider}` model `{model}` declares no reasoning levels, so \
                 `{effort}` cannot be selected"
            ),
            REASONING_CAPABILITIES_HINT,
        ));
    }
    let supported: Vec<&str> = reasoning
        .supported
        .iter()
        .map(ReasoningEffort::as_str)
        .collect();
    Err(Fail::new(
        format!(
            "provider `{provider}` model `{model}` does not support reasoning effort \
             `{effort}`; supported: {}",
            supported.join(", ")
        ),
        "pass a supported level with `--effort`, or clear the override",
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
/// models.dev for a fresher list of context windows and prices.
///
/// A model needs it unless the config states both its `context_window` and its
/// `pricing`: a stated window or price wins over the catalog's and settles that
/// half, but the other half is still the catalog's to supply. Cache rates alone do
/// not price a model. The fetch is skipped while the cache is fresh and has prices
/// (one an older build wrote has none), within a day of the last attempt (a failed
/// one included), when `SERVO_MODELS_DEV_URL` is empty, and, outside a release
/// build's tests, when it is unset. What it fetches is read by the next session:
/// this one never waits for it.
pub(crate) fn models_dev_refresh(
    prepared: &app::Prepared,
    now: std::time::SystemTime,
) -> Option<(String, PathBuf)> {
    let url = match prepared.env.get(servo_agent_core::MODELS_DEV_URL_VARIABLE) {
        Some(url) if url.is_empty() => return None,
        Some(url) => url.clone(),
        None if cfg!(test) => return None,
        None => servo_agent_core::MODELS_DEV_URL.to_owned(),
    };
    // Only what the config states is settled: a window or a price the cache
    // supplies is the very thing a refresh keeps current.
    let model = &prepared.config.model;
    let configured = prepared.config.configured_context_window(model).is_some()
        && prepared.config.configured_pricing(model);
    let path = servo_agent_core::ModelCatalog::cache_path(prepared.home.as_deref()?);
    let due = prepared
        .config
        .catalog
        .refresh_due(now, servo_agent_core::MODELS_DEV_MAX_AGE);
    (!configured && due).then_some((url, path))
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

/// Start the socket a session's plugin commands answer on, when it hosts any.
///
/// A session with no commands gets no socket and no `PATH` entry: there would be
/// nothing to find and nothing to talk to, and an empty directory on `PATH` is
/// one more thing for a shell to search.
pub(crate) fn start_dispatcher(
    session: Option<SessionId>,
    bin: Option<std::path::PathBuf>,
    commands: &[RegisteredCommand],
    emitter: Emitter,
    handle: Option<Arc<dyn SessionHandle>>,
) -> Result<Option<Arc<Dispatcher>>, Fail> {
    if commands.is_empty() {
        return Ok(None);
    }
    Dispatcher::start(session, bin, commands, emitter, handle)
        .map(|dispatcher| Some(Arc::new(dispatcher)))
        .map_err(|error| Fail::new(error.problem(), error.hint()))
}

#[cfg(test)]
pub(crate) mod tests;

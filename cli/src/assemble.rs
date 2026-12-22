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
    ModelSelector, OpenSession, ProviderConfig, REASONING_CAPABILITIES_HINT, ReasoningSelector,
    ResumeFindings, Session, SessionRefresh, SessionRefresher, SessionSettings, SessionStore,
    SharedContext, StoreError, StoredKey, turn_left_open,
};
use servo_agent_core::{EventSink, ProjectConfigPolicy};
use servo_agent_sdk::{
    ApprovalPolicy, ApprovalReport, Error, ReasoningEffort, ReasoningInfo, SessionId,
};
use servo_agent_sdk::{
    PromptAdornment, Reaped, RegisteredCommand, Result as PluginResult, SessionHandle,
    SlashCommand, StatusContribution,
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
    servo_agent_sdk::without_escapes(&line).into_owned()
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
    pub(crate) slash_commands: Vec<Arc<dyn SlashCommand>>,
    pub(crate) prompt_adornments: Vec<Arc<dyn PromptAdornment>>,
    pub(crate) statuses: Vec<Arc<dyn StatusContribution>>,
}

impl Installed {
    fn of(prepared: &app::Prepared) -> Self {
        Self {
            config: prepared.config.clone(),
            env: prepared.env.clone(),
            context_policy: prepared.plugins.context_policy().id().to_owned(),
            slash_commands: crate::plugins::commands(&prepared.plugins),
            prompt_adornments: crate::plugins::adornments(&prepared.plugins),
            statuses: crate::plugins::statuses(&prepared.plugins),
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
    let approval = effective_approval(asks, approve, prepared.config.permissions.headless);
    let headless: HeadlessPolicy = Arc::new(Mutex::new(approval.headless));
    let mut warnings = Vec::new();
    let sensitive = prepared.sensitive_values();
    let providers = prepared.providers();
    let redaction = providers.redaction();
    let (telemetry, telemetry_warning) = telemetry_cell.resolve_with_boundary(
        &prepared.config.telemetry,
        &sensitive,
        Some(&redaction),
    );
    warnings.extend(telemetry_warning);
    let (local_log, logging_warning) = logging_cell.resolve_with_boundary(
        prepared.home.as_deref(),
        &prepared.config.logging,
        &sensitive,
        Some(&redaction),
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
    let provider = prepared.lazy_provider(&providers)?;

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
        providers: Some(Arc::new(providers)),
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
    hosting.set_hook_runner(session.hook_runner());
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
    configured: ApprovalPolicy,
) -> ApprovalReport {
    ApprovalReport {
        asks,
        headless: approve.unwrap_or(configured),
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
        let providers = prepared.providers();
        let redaction = providers.redaction();
        let prompt = redaction.redact_prompt(&prompt);
        // Everything a start on this config would have said; the session adds
        // what only it can see.
        let mut warnings = prepared.plugins.warnings().to_vec();
        warnings.extend(app::budget_warning(&prompt));
        warnings.extend(ignored_effort_warnings(&prepared.config.providers));
        let provider = prepared
            .lazy_provider(&providers)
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
        let approval = effective_approval(
            self.asks,
            self.approve,
            prepared.config.permissions.headless,
        );
        let headless = Arc::clone(&self.headless);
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
                .unwrap_or_else(std::sync::PoisonError::into_inner) = approval.headless;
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
            providers: Some(Arc::new(providers)),
            redaction,
            api: prepared.config.endpoint.api.clone(),
            executor: prepared.config.sandbox.mode.clone(),
            commands,
            dispatcher,
            slash_commands: crate::plugins::commands(&prepared.plugins),
            prompt_adornments: crate::plugins::adornments(&prepared.plugins),
            statuses: crate::plugins::statuses(&prepared.plugins),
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
/// models.dev for a fresher list of context windows, prices, and capability facts.
///
/// A model needs it unless the config states everything the catalog would supply
/// for it: its `context_window`, its `pricing`, and the capabilities the catalog
/// has facts about (the reasoning echo, the input parts, and any request knob a
/// fact could refuse). What is stated wins and settles that part; the rest is
/// still the catalog's to supply. Cache rates alone do not price a model. The
/// fetch is skipped while the cache is fresh and has prices and facts (one an
/// older build wrote lacks them), within a day of the last attempt (a failed one
/// included), when `SERVO_MODELS_DEV_URL` is empty, and, outside a release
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
    // Only what the config states is settled: a window, a price, or a fact the
    // cache supplies is the very thing a refresh keeps current.
    let model = &prepared.config.model;
    let configured = prepared.config.configured_context_window(model).is_some()
        && prepared.config.configured_pricing(model)
        && prepared.config.configured_capabilities(model);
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
pub(crate) mod tests {
    use std::collections::BTreeMap;
    use std::ffi::OsString;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::json;
    use servo_agent_core::StoreError;
    use servo_agent_core::{
        DiscardEvents, NewSession, OpenSession, PluginSet, SessionStore, Sources, load,
    };
    use servo_agent_sdk::Error;
    use servo_agent_sdk::{Reaped, ReasoningEffort, ReasoningInfo, SessionId};

    use crate::app::Prepared;
    use crate::args::Resume;
    use crate::plugins;

    use super::{
        NO_SESSION, Request, build, effective_hook_timeouts, hook_timeouts, lock, missing,
        models_dev_refresh, scan, settle_below, settle_descendants, settle_refresh_within, spec,
        workspace,
    };

    fn id() -> SessionId {
        SessionId::from("20260101-120000-dead".to_owned())
    }

    /// The config a prepared session is built from: one endpoint naming the
    /// variable its key is in.
    ///
    /// The variable is `PATH` because two different environments have to agree:
    /// `load` checks the key against the `Sources`, and `Prepared::provider`
    /// reads it out of the process. Rust 2024 makes writing the process
    /// environment unsafe, so the test names one every shell already has and
    /// gives the `Sources` a value of its own. The test is that the endpoint is
    /// set up at all, not what the key holds.
    const CONFIG: &str = r#"{
        "model": {"default": "openai/gpt-5"},
        "providers": {
            "openai": {
                "base_url": "https://api.example.test/v1",
                "api_key_env": "PATH"
            }
        }
    }"#;

    /// A prepared session for `dir`, assembled the way `app::prepare` does but
    /// from sources the test owns: the environment a session sees is not the one
    /// the person running the suite happens to have.
    pub(crate) fn prepared(dir: &std::path::Path) -> Prepared {
        prepared_with(dir, CONFIG)
    }

    pub(crate) fn prepared_with(dir: &std::path::Path, config: &str) -> Prepared {
        let config_path = dir.join("config.json");
        fs::write(&config_path, config).expect("write the config");
        let user_config = config_path.clone();
        let sources = Sources::new(dir)
            .with_user_config(config_path)
            .with_env("PATH", "sk-test");
        let config = load(&sources, None).expect("a usable config");
        let plugins = PluginSet::load(
            &plugins::builtins(),
            &config.plugins,
            plugins::REQUIRED,
            "servo",
        )
        .expect("the required plugins");
        let store = plugins.secret_store();
        let redaction = plugins
            .redaction()
            .with_seeds(config.credential_values_from_env(&sources.env));
        redaction.withhold(config.secret_env_names());
        Prepared {
            config,
            cwd: dir.to_path_buf(),
            plugins,
            home: Some(dir.join("home")),
            user_config: Some(user_config),
            env: sources.env,
            store,
            redaction,
            policy: servo_agent_core::ProjectConfigPolicy::RequireTrust,
        }
    }

    pub(crate) fn new_session(cwd: &str) -> NewSession {
        NewSession {
            cwd: cwd.to_owned(),
            model: "gpt-5".to_owned(),
            provider: "openai".to_owned(),
            api: "chat_completions".to_owned(),
            servo_version: "0.1.0".to_owned(),
        }
    }

    fn request(store: &SessionStore, prepared: Prepared, open: Arc<OpenSession>) -> Request {
        Request {
            store: store.clone(),
            open,
            workspace: "/work".to_owned(),
            resuming: false,
            left_behind: Vec::new(),
            rewrite: true,
            unsettled: false,
            descendants: Vec::new(),
            prepared,
            params: serde_json::Map::new(),
            effort: None,
            forward: Arc::new(DiscardEvents),
            asks: false,
            owner_questions: false,
            approve: None,
            telemetry: crate::telemetry::TelemetryCell::new(),
            logging: crate::logging::LoggingCell::new(),
            policy: servo_agent_core::ProjectConfigPolicy::RequireTrust,
        }
    }

    /// The `session.created` record, written the way the session writes it when
    /// it is first used: nothing else in a log can be read without it.
    fn created(id: &SessionId) -> servo_agent_sdk::EventPayload {
        servo_agent_sdk::EventPayload::SessionCreated {
            schema_version: servo_agent_core::SCHEMA_VERSION,
            session_id: id.clone(),
            parent_id: None,
            depth: 0,
            cwd: "/work".to_owned(),
            model: "gpt-5".to_owned(),
            provider: "openai".to_owned(),
            api: "chat_completions".to_owned(),
            executor: "local".to_owned(),
            servo_version: "0.1.0".to_owned(),
            plugins: Vec::new(),
            system_prompt_sha256: servo_agent_sdk::Sha256Hex::new("00"),
            system_prompt_blob: servo_agent_sdk::BlobRef::new("sha256:00"),
            reasoning_effort: None,
            forked_from: None,
        }
    }

    /// A model whose provider declares the levels `low`, `medium`, and `high`,
    /// and whose default is `medium`.
    pub(crate) const LEVELS: &str = r#"{
        "model": {"default": "openai/gpt-5"},
        "providers": {
            "openai": {
                "base_url": "https://api.example.test/v1",
                "api_key_env": "PATH",
                "capabilities": {"reasoning": {"efforts": ["low", "medium", "high"]}},
                "models": {"gpt-5": {"default_reasoning_effort": "medium"}}
            }
        }
    }"#;

    /// A level left in `extra_body` is never sent, so the run says so.
    #[test]
    fn the_flag_outranks_config_and_a_person_outranks_both() {
        use super::effective_approval;
        use servo_agent_sdk::ApprovalPolicy::{Always, Never};
        for (asks, flag, configured, expected) in [
            (false, None, Never, Never),
            (false, None, Always, Always),
            (false, Some(Never), Always, Never),
            (false, Some(Always), Never, Always),
            (true, None, Always, Always),
        ] {
            let report = effective_approval(asks, flag, configured);
            assert_eq!(report.headless, expected, "{flag:?} {configured:?}");
            assert_eq!(report.asks, asks);
        }
    }

    #[tokio::test]
    async fn a_reasoning_effort_in_extra_body_is_warned_about() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path().join("store"));
        let open = Arc::new(store.create(new_session("/work")).expect("a session"));
        let config = LEVELS.replace(
            r#""api_key_env": "PATH","#,
            r#""api_key_env": "PATH", "extra_body": {"reasoning_effort": "high"},"#,
        );
        let built = build(Request {
            workspace: dir.path().to_string_lossy().into_owned(),
            ..request(&store, prepared_with(dir.path(), &config), open)
        })
        .await
        .expect("a session");
        assert!(
            built.warnings.iter().any(|warning| warning
                .starts_with("providers.openai.extra_body.reasoning_effort is ignored")),
            "{:?}",
            built.warnings
        );
    }

    /// A session that has already run, so a resume has a log to pick up.
    ///
    /// The session is built the way a surface builds it and then commits its
    /// `session.created`: a session is only named on disk once it holds a
    /// message, so the record the resume reads is written here the way the first
    /// turn writes it.
    /// Let the runtime drop the tasks a dropped build aborted, so the lock they
    /// held is free.
    async fn settle() {
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
    }

    async fn stored(dir: &std::path::Path) -> (SessionStore, SessionId) {
        stored_with(dir, CONFIG, None).await
    }

    async fn stored_with(
        dir: &std::path::Path,
        config: &str,
        effort: Option<&str>,
    ) -> (SessionStore, SessionId) {
        let store = SessionStore::new(dir.join("store"));
        let open = Arc::new(store.create(new_session("/work")).expect("a session"));
        let log = Arc::clone(&open);
        let built = build(request(&store, prepared_with(dir, config), open))
            .await
            .expect("a session");
        let id = built.session.id().clone();
        drop(built);
        // The build hosts the `context` command, so it started a dispatcher whose
        // accepting task still holds the session until the runtime has dropped it.
        settle().await;
        let mut payload = created(&id);
        if let servo_agent_sdk::EventPayload::SessionCreated {
            reasoning_effort, ..
        } = &mut payload
        {
            *reasoning_effort =
                effort.map(|level| ReasoningEffort::parse(level).expect("a valid test effort"));
        }
        servo_agent_core::Emitter::new(log.sink(Arc::new(DiscardEvents))).commit(payload);
        drop(log);
        (store, id)
    }

    /// A child of `parent` with a log of its own, committed after whatever was
    /// stored before it: what a `delegate` leaves in the store.
    fn stored_child(store: &SessionStore, parent: &SessionId) -> SessionId {
        let open = Arc::new(
            store
                .create_child(parent, 1, new_session("/work"))
                .expect("a child session"),
        );
        let id = open.meta().id.clone();
        let mut payload = created(&id);
        if let servo_agent_sdk::EventPayload::SessionCreated {
            parent_id, depth, ..
        } = &mut payload
        {
            *parent_id = Some(parent.clone());
            *depth = 1;
        }
        servo_agent_core::Emitter::new(open.sink(Arc::new(DiscardEvents))).commit(payload);
        id
    }

    /// A session in `store` with a log of its own: its `session.created`, as the
    /// session writes it when it is first used, and then `payloads`.
    fn logged(
        store: &SessionStore,
        parent: Option<&SessionId>,
        payloads: Vec<servo_agent_sdk::EventPayload>,
    ) -> SessionId {
        let depth = u8::from(parent.is_some());
        let open = Arc::new(
            match parent {
                Some(parent) => store.create_child(parent, depth, new_session("/work")),
                None => store.create(new_session("/work")),
            }
            .expect("a session"),
        );
        let id = open.meta().id.clone();
        let mut opening = created(&id);
        if let servo_agent_sdk::EventPayload::SessionCreated {
            parent_id,
            depth: recorded,
            ..
        } = &mut opening
        {
            *parent_id = parent.cloned();
            *recorded = depth;
        }
        let emitter = servo_agent_core::Emitter::new(open.sink(Arc::new(DiscardEvents)));
        emitter.commit(opening);
        for payload in payloads {
            emitter.commit(payload);
        }
        id
    }

    /// More events on the end of a session's log, numbered on from what is there.
    fn appended(
        store: &SessionStore,
        id: &SessionId,
        payloads: Vec<servo_agent_sdk::EventPayload>,
    ) {
        let open = Arc::new(store.open(id).expect("the session reads"));
        let last = open
            .events()
            .last()
            .and_then(|event| event.seq)
            .unwrap_or(0);
        let emitter = servo_agent_core::Emitter::new(open.sink(Arc::new(DiscardEvents)));
        emitter.adopt_seq(last);
        for payload in payloads {
            emitter.commit(payload);
        }
    }

    /// What the parent's log says when a command starts a child: the only place
    /// the link is written.
    fn link(store: &SessionStore, parent: &SessionId, child: &SessionId) {
        appended(
            store,
            parent,
            vec![servo_agent_sdk::EventPayload::ChildSpawned {
                child_id: child.clone(),
                kind: servo_agent_sdk::ChildKind::Child,
                spec: serde_json::json!({}),
            }],
        );
    }

    fn turn_started() -> servo_agent_sdk::EventPayload {
        servo_agent_sdk::EventPayload::TurnStarted {
            turn_id: servo_agent_sdk::TurnId::from("turn_1"),
        }
    }

    /// What an earlier resume found running in a session and did not get to record,
    /// which is where a verdict about a command that no longer exists lives.
    fn leave(store: &SessionStore, id: &SessionId, reaped: Vec<Reaped>) {
        let pending: Vec<(Reaped, Option<String>)> = reaped
            .into_iter()
            .enumerate()
            .map(|(index, reaped)| (reaped, Some(format!("5000-{index}.guard"))))
            .collect();
        store
            .lock_only(id)
            .expect("the lock")
            .remember_reaped(&pending)
            .expect("remember");
    }

    fn kept_pending(store: &SessionStore, id: &SessionId) -> bool {
        store.dir(id).expect("a path").join("reaped").exists()
    }

    fn events_of(store: &SessionStore, id: &SessionId) -> Vec<servo_agent_sdk::EventPayload> {
        store
            .committed(id)
            .expect("the log reads")
            .into_iter()
            .map(|event| event.payload)
            .collect()
    }

    fn temp_store() -> (tempfile::TempDir, SessionStore) {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path().join("store"));
        (dir, store)
    }

    /// A command a killed servo started a child from is settled with the child: the
    /// child is a session of its own, so its commands are stopped, its turn is read
    /// as the one that was running, and it is held until the resume has written
    /// what it found.
    #[test]
    fn a_session_the_resumed_one_started_is_stopped_and_read() {
        let (_dir, store) = temp_store();
        let root = logged(&store, None, Vec::new());
        let child = logged(&store, Some(&root), vec![turn_started()]);
        link(&store, &root, &child);
        leave(&store, &child, vec![Reaped::Stopped { pid: 4242 }]);

        let mut recovery = Vec::new();
        let below = settle_below(&store, &root, &mut recovery);

        assert!(recovery.is_empty(), "{recovery:?}");
        assert!(!below.unlisted);
        let [node] = &below.nodes[..] else {
            panic!("one session below it: {}", below.nodes.len());
        };
        assert_eq!(
            node.summary(),
            servo_agent_core::Descendant {
                id: child,
                interrupted: true,
                reaped: vec![Reaped::Stopped { pid: 4242 }],
                unsettled: false,
                children: Vec::new(),
            }
        );
        assert!(node.rewrite, "its own file may be rewritten");
        assert!(node.open.is_some(), "it is held for the repair");
    }

    /// A session whose last turn finished left nothing running and was not what the
    /// killed servo was waiting on.
    #[test]
    fn a_session_below_that_finished_its_turn_is_not_interrupted() {
        let (_dir, store) = temp_store();
        let root = logged(&store, None, Vec::new());
        let child = logged(
            &store,
            Some(&root),
            vec![
                turn_started(),
                servo_agent_sdk::EventPayload::TurnFinished {
                    turn_id: servo_agent_sdk::TurnId::from("turn_1"),
                    reason: servo_agent_sdk::TurnReason::Completed,
                    stopped_by: None,
                },
            ],
        );
        link(&store, &root, &child);

        let below = settle_below(&store, &root, &mut Vec::new());

        let [node] = &below.nodes[..] else {
            panic!("one session below it");
        };
        assert!(!node.summary().interrupted);
        assert!(node.summary().reaped.is_empty());
    }

    /// A session with one finished turn and a prompt blob on disk, which is what a
    /// fork needs of its source.
    fn finished_once(store: &SessionStore) -> SessionId {
        let open = Arc::new(store.create(new_session("/work")).expect("a session"));
        let id = open.meta().id.clone();
        let mut opening = created(&id);
        if let servo_agent_sdk::EventPayload::SessionCreated {
            system_prompt_blob, ..
        } = &mut opening
        {
            *system_prompt_blob = open.write_blob(b"the prompt").expect("the prompt blob");
        }
        let emitter = servo_agent_core::Emitter::new(open.sink(Arc::new(DiscardEvents)));
        emitter.commit(opening);
        emitter.commit(servo_agent_sdk::EventPayload::UserMessage {
            msg_id: servo_agent_sdk::MsgId::from("msg_1"),
            content: Vec::new(),
            steered: false,
        });
        emitter.commit(turn_started());
        emitter.commit(servo_agent_sdk::EventPayload::TurnFinished {
            turn_id: servo_agent_sdk::TurnId::from("turn_1"),
            reason: servo_agent_sdk::TurnReason::Completed,
            stopped_by: None,
        });
        id
    }

    /// A fork copies the record that names its source's child, and the child is
    /// still the source's: resuming the fork walks nothing below it, so the
    /// command the child left running is left for the source's own resume, which
    /// is the one whose log was waiting on it.
    #[test]
    fn a_fork_leaves_the_sessions_its_source_started_for_the_source() {
        let (_dir, store) = temp_store();
        let root = finished_once(&store);
        let child = logged(&store, Some(&root), vec![turn_started()]);
        link(&store, &root, &child);
        leave(&store, &child, vec![Reaped::Stopped { pid: 4242 }]);
        let forked = store.fork(&root, None).expect("a fork of the whole log");

        let mut recovery = Vec::new();
        let below = settle_below(&store, &forked.id, &mut recovery);

        assert!(
            below.nodes.is_empty(),
            "{} below the fork",
            below.nodes.len()
        );
        assert!(recovery.is_empty(), "{recovery:?}");
        assert!(
            kept_pending(&store, &child),
            "what the child left is still there for the source's resume"
        );
        let own = settle_below(&store, &root, &mut Vec::new());
        assert_eq!(own.nodes.len(), 1, "the source still finds its child");
    }

    /// The tree is walked all the way down: a grandchild is a session with its own
    /// `run/`, and the command it left running is the one still writing.
    #[test]
    fn the_sessions_below_a_child_are_settled_too() {
        let (_dir, store) = temp_store();
        let root = logged(&store, None, Vec::new());
        let child = logged(&store, Some(&root), vec![turn_started()]);
        link(&store, &root, &child);
        let grandchild = logged(&store, Some(&child), vec![turn_started()]);
        link(&store, &child, &grandchild);
        leave(&store, &grandchild, vec![Reaped::Stopped { pid: 77 }]);

        let below = settle_below(&store, &root, &mut Vec::new());

        let [middle] = &below.nodes[..] else {
            panic!("one session below the root");
        };
        let [bottom] = &middle.children[..] else {
            panic!("one session below the child");
        };
        assert_eq!(bottom.id, grandchild);
        assert_eq!(bottom.reaped, [Reaped::Stopped { pid: 77 }]);
        assert!(bottom.interrupted);
        assert_eq!(
            middle.summary().children,
            [bottom.summary()],
            "what is below a session is what it is summarised with"
        );
    }

    /// Whoever holds a session owns it, and everything it started: this resume
    /// does not take it, says who has it, and cannot claim what it was running was
    /// stopped. It does not look below it either.
    #[test]
    fn a_session_another_process_holds_is_unsettled_and_not_looked_below() {
        let (_dir, store) = temp_store();
        let root = logged(&store, None, Vec::new());
        let child = logged(&store, Some(&root), vec![turn_started()]);
        link(&store, &root, &child);
        let grandchild = logged(&store, Some(&child), vec![turn_started()]);
        link(&store, &child, &grandchild);
        leave(&store, &grandchild, vec![Reaped::Stopped { pid: 77 }]);
        let held = store.lock_only(&child).expect("another process holds it");

        let mut recovery = Vec::new();
        let below = settle_below(&store, &root, &mut recovery);
        drop(held);

        let [node] = &below.nodes[..] else {
            panic!("it is still reported");
        };
        assert_eq!(
            node.summary(),
            servo_agent_core::Descendant {
                id: child.clone(),
                interrupted: false,
                reaped: Vec::new(),
                unsettled: true,
                children: Vec::new(),
            },
            "held elsewhere is an outcome that cannot be confirmed"
        );
        assert!(node.open.is_none(), "there is nothing here to repair");
        assert_eq!(recovery.len(), 1, "{recovery:?}");
        assert!(
            recovery[0].contains(child.as_str())
                && recovery[0].contains("is held open")
                && recovery[0].contains("its own work is settled there"),
            "{recovery:?}"
        );
        assert!(
            kept_pending(&store, &grandchild),
            "what is below it was not touched"
        );
    }

    /// A log can name a session below itself; a hand-edited one can name a session
    /// above, and the walk ends rather than waiting on a lock this process holds.
    #[test]
    fn a_log_that_names_an_ancestor_does_not_loop() {
        let (_dir, store) = temp_store();
        let root = logged(&store, None, Vec::new());
        let child = logged(&store, Some(&root), vec![turn_started()]);
        link(&store, &root, &child);
        link(&store, &child, &root);
        link(&store, &child, &child);

        let below = settle_below(&store, &root, &mut Vec::new());

        let [node] = &below.nodes[..] else {
            panic!("the child is found once");
        };
        assert_eq!(node.id, child);
        assert!(node.children.is_empty(), "neither itself nor the root");
        assert!(
            !node.unsettled,
            "a session already visited is not a lock held"
        );
    }

    /// A session whose directory is gone has nothing left to settle, and that is
    /// not a command that may still be running.
    #[test]
    fn a_session_that_is_gone_has_nothing_to_settle() {
        let (_dir, store) = temp_store();
        let root = logged(&store, None, Vec::new());
        link(
            &store,
            &root,
            &SessionId::from("20260101-120000-gone".to_owned()),
        );

        let mut recovery = Vec::new();
        let below = settle_below(&store, &root, &mut recovery);

        assert!(below.nodes.is_empty());
        assert!(!below.unlisted);
        assert!(recovery.is_empty(), "{recovery:?}");
    }

    /// A child whose directory was made and never started ran nothing; it is not a
    /// session, and nothing about the directory is deleted by passing through it.
    #[test]
    fn a_session_that_was_never_started_is_skipped_and_kept() {
        let (_dir, store) = temp_store();
        let root = logged(&store, None, Vec::new());
        let unborn = SessionId::from("20260101-120000-unborn".to_owned());
        fs::create_dir_all(store.dir(&unborn).expect("a path")).expect("a directory");
        link(&store, &root, &unborn);

        let mut recovery = Vec::new();
        let below = settle_below(&store, &root, &mut recovery);

        assert!(below.nodes.is_empty());
        assert!(recovery.is_empty(), "{recovery:?}");
        assert!(
            store.dir(&unborn).expect("a path").is_dir(),
            "a directory passed through is not one this took back"
        );
    }

    /// A child whose log will not read cannot be repaired, but what was stopped
    /// in it is still the resumed session's to say, and the file that remembers it
    /// stays for a resume that can read the log.
    #[test]
    fn a_session_whose_log_cannot_be_read_still_reports_what_it_left_running() {
        let (_dir, store) = temp_store();
        let root = logged(&store, None, Vec::new());
        let child = logged(&store, Some(&root), vec![turn_started()]);
        link(&store, &root, &child);
        let grandchild = logged(&store, Some(&child), vec![turn_started()]);
        link(&store, &child, &grandchild);
        leave(&store, &child, vec![Reaped::Stopped { pid: 5 }]);
        leave(&store, &grandchild, vec![Reaped::Stopped { pid: 6 }]);
        let log = store
            .dir(&child)
            .expect("a path")
            .join(servo_agent_core::EVENTS_FILE);
        let mut written = fs::read(&log).expect("the log");
        written.extend_from_slice(b"{\"seq\":99,\"type\":\"not.an.event\"}\n");
        fs::write(&log, written).expect("corrupt it");

        let mut recovery = Vec::new();
        let below = settle_below(&store, &root, &mut recovery);

        let [node] = &below.nodes[..] else {
            panic!("it is still reported");
        };
        assert_eq!(node.reaped, [Reaped::Stopped { pid: 5 }]);
        assert!(node.unsettled, "its log could not be closed");
        assert!(!node.interrupted, "it could not be read to say");
        assert!(node.open.is_none());
        assert_eq!(recovery.len(), 1, "{recovery:?}");
        assert!(recovery[0].contains(child.as_str()), "{recovery:?}");
        assert!(
            kept_pending(&store, &child),
            "its verdicts are not forgotten"
        );
        let [bottom] = &node.children[..] else {
            panic!("what is below it is still found: a corrupt line hides no child");
        };
        assert_eq!(bottom.reaped, [Reaped::Stopped { pid: 6 }]);
    }

    /// A session whose log will not read has nothing to repair, so the resume gives
    /// its lock back at once instead of holding a session it can never close until
    /// the resume ends. What can be read below it is still held for its repair.
    #[test]
    fn a_session_whose_log_cannot_be_read_is_let_go_at_once() {
        let (_dir, store) = temp_store();
        let root = logged(&store, None, Vec::new());
        let child = logged(&store, Some(&root), vec![turn_started()]);
        link(&store, &root, &child);
        let grandchild = logged(&store, Some(&child), vec![turn_started()]);
        link(&store, &child, &grandchild);
        let log = store
            .dir(&child)
            .expect("a path")
            .join(servo_agent_core::EVENTS_FILE);
        let mut written = fs::read(&log).expect("the log");
        written.extend_from_slice(b"{\"seq\":99,\"type\":\"not.an.event\"}\n");
        fs::write(&log, written).expect("corrupt it");

        let below = settle_below(&store, &root, &mut Vec::new());

        assert!(
            store.lock_only(&child).is_ok(),
            "nothing is left to repair in it, so another process may take it"
        );
        assert!(
            matches!(
                store.lock_only(&grandchild),
                Err(StoreError::SessionLocked { .. })
            ),
            "what can be read below it is held until it is closed"
        );
        drop(below);
    }

    /// Whoever settled a session holds it until the resume has written what it
    /// found; a second resume in the meantime is told so.
    #[test]
    fn the_sessions_below_stay_locked_until_they_are_let_go() {
        let (_dir, store) = temp_store();
        let root = logged(&store, None, Vec::new());
        let child = logged(&store, Some(&root), vec![turn_started()]);
        link(&store, &root, &child);

        let below = settle_below(&store, &root, &mut Vec::new());
        assert!(matches!(
            store.lock_only(&child),
            Err(StoreError::SessionLocked { .. })
        ));
        drop(below);

        assert!(store.lock_only(&child).is_ok(), "it is free once let go");
    }

    /// The log that names the children is how they are found, so one that cannot
    /// be read leaves whatever they were running unaccounted for.
    #[test]
    fn a_log_that_cannot_name_its_children_leaves_them_unaccounted_for() {
        let (_dir, store) = temp_store();
        let root = logged(&store, None, Vec::new());
        let log = store
            .dir(&root)
            .expect("a path")
            .join(servo_agent_core::EVENTS_FILE);
        fs::remove_file(&log).expect("remove the log");
        fs::create_dir(&log).expect("a log that is a directory");

        let mut recovery = Vec::new();
        let below = settle_below(&store, &root, &mut recovery);

        assert!(below.nodes.is_empty());
        assert!(below.unlisted);
        assert_eq!(recovery.len(), 1, "{recovery:?}");
        assert!(recovery[0].contains(root.as_str()), "{recovery:?}");
    }

    /// An id comes out of a log file, and the line that names it is printed as it
    /// is: one a hand-edited log filled with a terminal sequence is shown without it.
    #[test]
    fn a_session_id_in_a_line_the_pass_says_cannot_carry_a_terminal_escape() {
        let (_dir, store) = temp_store();
        let root = logged(&store, None, Vec::new());
        link(
            &store,
            &root,
            &SessionId::from("a/\u{1b}]0;owned\u{7}b".to_owned()),
        );

        let mut recovery = Vec::new();
        let below = settle_below(&store, &root, &mut recovery);

        assert_eq!(
            below.nodes.len(),
            1,
            "an id that cannot be opened is reported"
        );
        assert_eq!(recovery.len(), 1, "{recovery:?}");
        assert!(!recovery[0].contains('\u{1b}'), "{:?}", recovery[0]);
        assert!(!recovery[0].contains('\u{7}'), "{:?}", recovery[0]);
        assert!(recovery[0].contains("could not be opened"), "{recovery:?}");
    }

    /// A line the pass could not act on names the session it is about, because the
    /// person has to find it to look.
    #[test]
    fn what_could_not_be_settled_in_a_session_below_names_that_session() {
        let (_dir, store) = temp_store();
        let root = logged(&store, None, Vec::new());
        let child = logged(&store, Some(&root), vec![turn_started()]);
        link(&store, &root, &child);
        let run = store
            .dir(&child)
            .expect("a path")
            .join(servo_agent_core::RUN_DIR);
        fs::create_dir_all(&run).expect("the run directory");
        fs::write(run.join("5000-0.guard"), b"not a record\n").expect("a record");

        let mut recovery = Vec::new();
        let below = settle_below(&store, &root, &mut recovery);

        assert_eq!(recovery.len(), 1, "{recovery:?}");
        assert!(
            recovery[0].starts_with(&format!("session {}: ", child.as_str())),
            "{recovery:?}"
        );
        assert!(recovery[0].contains("could not be parsed"), "{recovery:?}");
        assert!(below.nodes[0].unsettled);
    }

    /// No session is nested deeper than a byte can say, so a log that names
    /// sessions past that is one that was edited: it is not followed, and what is
    /// below it is not claimed settled.
    #[test]
    fn a_tree_deeper_than_a_session_can_be_is_not_followed() {
        let (_dir, store) = temp_store();
        let root = logged(&store, None, Vec::new());
        let child = logged(&store, Some(&root), vec![turn_started()]);
        link(&store, &root, &child);

        let mut recovery = Vec::new();
        let below = super::walk(
            &store,
            &root,
            super::DEEPEST + 1,
            &mut std::collections::BTreeSet::new(),
            &mut recovery,
        );

        assert!(below.nodes.is_empty(), "not followed");
        assert!(below.unlisted, "not claimed settled");
        assert_eq!(recovery.len(), 1, "{recovery:?}");
        assert!(recovery[0].contains("255"), "{recovery:?}");
    }

    /// 255 is the deepest a session can be, and it starts no child: the session
    /// there is settled like any other, and looking for what it started finds
    /// nothing to refuse. Only a log that names a session below it is edited.
    #[test]
    fn a_session_at_the_deepest_level_that_started_nothing_is_settled_without_a_warning() {
        let (_dir, store) = temp_store();
        let root = logged(&store, None, Vec::new());
        let child = logged(&store, Some(&root), vec![turn_started()]);
        link(&store, &root, &child);
        leave(&store, &child, vec![Reaped::Stopped { pid: 5 }]);

        let mut recovery = Vec::new();
        let below = super::walk(
            &store,
            &root,
            super::DEEPEST,
            &mut std::collections::BTreeSet::new(),
            &mut recovery,
        );

        assert!(recovery.is_empty(), "{recovery:?}");
        assert!(!below.unlisted);
        let [node] = &below.nodes[..] else {
            panic!("the child is reported: {}", below.nodes.len());
        };
        assert_eq!(node.reaped, [Reaped::Stopped { pid: 5 }]);
        assert!(!node.unsettled, "nothing it could have started is unknown");
        assert!(node.children.is_empty());
    }

    /// A session whose own commands were stopped and whose log was read is still
    /// not settled when the sessions it started cannot be looked for: it is the
    /// one that has to say so, because the pass above it listed it without trouble.
    #[test]
    fn a_session_whose_children_could_not_be_looked_for_is_not_called_settled() {
        let (_dir, store) = temp_store();
        let root = logged(&store, None, Vec::new());
        let child = logged(&store, Some(&root), vec![turn_started()]);
        link(&store, &root, &child);
        let grandchild = logged(&store, Some(&child), vec![turn_started()]);
        link(&store, &child, &grandchild);

        // The child sits at the deepest level, which cannot start a child, so
        // its log naming one is as far as the pass goes.
        let mut recovery = Vec::new();
        let below = super::walk(
            &store,
            &root,
            super::DEEPEST,
            &mut std::collections::BTreeSet::new(),
            &mut recovery,
        );

        assert!(!below.unlisted, "the root's own children were listed");
        let [node] = &below.nodes[..] else {
            panic!("the child is still reported: {}", below.nodes.len());
        };
        assert!(node.interrupted, "its own log was read");
        assert!(node.open.is_some(), "and is held for the repair");
        assert!(node.children.is_empty(), "what it names is not followed");
        assert!(node.unsettled, "what that left running is not known");
        assert_eq!(recovery.len(), 1, "{recovery:?}");
        assert!(recovery[0].contains(child.as_str()), "{recovery:?}");
    }

    /// Once the resumed session has said what it found, the log of the session
    /// below is closed the way a resume closes any log, and the file that kept its
    /// verdicts is let go because the log now has them. The lock is released, and
    /// the index it left says how it ended instead of reading `active` forever.
    #[test]
    fn the_log_of_a_session_below_is_closed_and_what_was_pending_is_forgotten() {
        let (_dir, store) = temp_store();
        let root = logged(&store, None, Vec::new());
        let child = logged(&store, Some(&root), vec![turn_started()]);
        link(&store, &root, &child);
        leave(&store, &child, vec![Reaped::Stopped { pid: 4242 }]);

        let below = settle_below(&store, &root, &mut Vec::new());
        settle_descendants(below.nodes);

        let events = events_of(&store, &child);
        let [.., closed, recorded] = &events[..] else {
            panic!("a closed turn and a record: {events:?}");
        };
        assert!(
            matches!(
                closed,
                servo_agent_sdk::EventPayload::TurnFinished {
                    reason: servo_agent_sdk::TurnReason::Interrupted,
                    ..
                }
            ),
            "{closed:?}"
        );
        assert!(
            matches!(
                recorded,
                servo_agent_sdk::EventPayload::CommandReaped {
                    pid: 4242,
                    outcome: servo_agent_sdk::ReapOutcome::Stopped,
                    session_id: None,
                    ..
                }
            ),
            "its own group is its own: {recorded:?}"
        );
        assert!(!kept_pending(&store, &child), "the log has it now");
        assert!(store.lock_only(&child).is_ok(), "and the lock is let go");
        let listed = store.list(Some("/work")).expect("a listing").entries;
        let meta = listed.iter().find(|meta| meta.id == child).expect("listed");
        assert_eq!(
            meta.status,
            servo_agent_sdk::SessionStatus::Interrupted,
            "a repaired child does not list as active forever"
        );
    }

    /// A file that could not be read may hold the only account of a group still
    /// running, so it is not this run's to remove, whatever the log now says.
    #[test]
    fn a_file_that_could_not_be_rewritten_is_kept_when_the_log_is_closed() {
        let (_dir, store) = temp_store();
        let root = logged(&store, None, Vec::new());
        let child = logged(&store, Some(&root), vec![turn_started()]);
        link(&store, &root, &child);
        let pending = store.dir(&child).expect("a path").join("reaped");
        fs::write(&pending, b"not an outcome list").expect("a file nothing can read");

        let below = settle_below(&store, &root, &mut Vec::new());
        assert!(!below.nodes[0].rewrite);
        assert!(below.nodes[0].unsettled);
        settle_descendants(below.nodes);

        assert_eq!(fs::read(&pending).expect("kept"), b"not an outcome list");
        let events = events_of(&store, &child);
        assert!(
            events
                .iter()
                .any(|event| matches!(event, servo_agent_sdk::EventPayload::TurnFinished { .. })),
            "the turn is still closed: {events:?}"
        );
    }

    /// A log that cannot take the repair is left as it was, open turn and
    /// verdicts and all, so a later resume of the session above settles it again.
    #[test]
    fn a_log_that_could_not_be_written_keeps_its_turn_open_and_its_verdicts() {
        let (_dir, store) = temp_store();
        let root = logged(&store, None, Vec::new());
        let child = logged(&store, Some(&root), vec![turn_started()]);
        link(&store, &root, &child);
        leave(&store, &child, vec![Reaped::Stopped { pid: 4242 }]);
        let log = store
            .dir(&child)
            .expect("a path")
            .join(servo_agent_core::EVENTS_FILE);
        let before = fs::read(&log).expect("the log");

        let below = settle_below(&store, &root, &mut Vec::new());
        fs::set_permissions(&log, std::os::unix::fs::PermissionsExt::from_mode(0o400))
            .expect("a log that takes no append");
        settle_descendants(below.nodes);
        fs::set_permissions(&log, std::os::unix::fs::PermissionsExt::from_mode(0o600))
            .expect("restore the log");

        assert_eq!(fs::read(&log).expect("the log"), before, "nothing landed");
        assert!(
            kept_pending(&store, &child),
            "so the verdicts are still owed"
        );

        // The next resume finds the same thing and finishes the job.
        let again = settle_below(&store, &root, &mut Vec::new());
        assert_eq!(again.nodes[0].reaped, [Reaped::Stopped { pid: 4242 }]);
        assert!(again.nodes[0].interrupted);
        settle_descendants(again.nodes);
        assert!(!kept_pending(&store, &child));
    }

    /// A level is written before the one below it is forgotten: a crash between
    /// them repeats a line on the next resume and loses none. A parent that could
    /// not be written leaves its children alone, so what they left is not forgotten
    /// by a session whose own log never took it.
    #[test]
    fn the_sessions_below_a_log_that_could_not_be_written_are_left_for_the_next_resume() {
        let (_dir, store) = temp_store();
        let root = logged(&store, None, Vec::new());
        let child = logged(&store, Some(&root), vec![turn_started()]);
        link(&store, &root, &child);
        let grandchild = logged(&store, Some(&child), vec![turn_started()]);
        link(&store, &child, &grandchild);
        leave(&store, &grandchild, vec![Reaped::Stopped { pid: 77 }]);
        let log = store
            .dir(&child)
            .expect("a path")
            .join(servo_agent_core::EVENTS_FILE);

        let below = settle_below(&store, &root, &mut Vec::new());
        fs::set_permissions(&log, std::os::unix::fs::PermissionsExt::from_mode(0o400))
            .expect("a log that takes no append");
        settle_descendants(below.nodes);
        fs::set_permissions(&log, std::os::unix::fs::PermissionsExt::from_mode(0o600))
            .expect("restore the log");

        assert!(
            kept_pending(&store, &grandchild),
            "the grandchild is not forgotten before the level above it is written"
        );
        assert!(
            !events_of(&store, &grandchild)
                .iter()
                .any(|event| matches!(event, servo_agent_sdk::EventPayload::TurnFinished { .. })),
            "and its turn is still open"
        );

        let again = settle_below(&store, &root, &mut Vec::new());
        settle_descendants(again.nodes);
        assert!(!kept_pending(&store, &grandchild));
        let events = events_of(&store, &grandchild);
        assert!(
            events.iter().any(|event| matches!(
                event,
                servo_agent_sdk::EventPayload::CommandReaped { pid: 77, .. }
            )),
            "the grandchild's verdict survived the crash between the levels: {events:?}"
        );
        assert!(
            events_of(&store, &child)
                .iter()
                .any(|event| matches!(event, servo_agent_sdk::EventPayload::TurnFinished { .. })),
            "and the level above it was written first"
        );
    }

    /// What a resume settled is settled: the next one finds nothing open, nothing
    /// pending, and writes nothing.
    #[test]
    fn a_second_pass_over_a_settled_tree_finds_nothing_and_writes_nothing() {
        let (_dir, store) = temp_store();
        let root = logged(&store, None, Vec::new());
        let child = logged(&store, Some(&root), vec![turn_started()]);
        link(&store, &root, &child);
        leave(&store, &child, vec![Reaped::Stopped { pid: 4242 }]);
        settle_descendants(settle_below(&store, &root, &mut Vec::new()).nodes);
        let settled = events_of(&store, &child);

        let again = settle_below(&store, &root, &mut Vec::new());
        let [node] = &again.nodes[..] else {
            panic!("the child is still below the root");
        };
        assert!(!node.interrupted);
        assert!(node.reaped.is_empty());
        assert!(!node.unsettled);
        settle_descendants(again.nodes);

        assert_eq!(
            events_of(&store, &child),
            settled,
            "nothing more was written"
        );
    }

    /// A session another process holds is not repaired by this resume, whatever
    /// else is going on around it.
    #[test]
    fn a_session_that_could_not_be_taken_is_not_repaired() {
        let (_dir, store) = temp_store();
        let root = logged(&store, None, Vec::new());
        let child = logged(&store, Some(&root), vec![turn_started()]);
        link(&store, &root, &child);
        let before = events_of(&store, &child);
        let held = store.lock_only(&child).expect("another process holds it");

        let below = settle_below(&store, &root, &mut Vec::new());
        settle_descendants(below.nodes);
        drop(held);

        assert_eq!(events_of(&store, &child), before);
    }

    /// The log of a session a delegated child's command was running inside, as a
    /// killed servo left it: a turn open in a bash call whose shim had asked the
    /// session to run `delegate`.
    fn killed_inside_delegate() -> Vec<servo_agent_sdk::EventPayload> {
        use servo_agent_sdk::{BlobRef, CallId, EventPayload, FinishReason, MsgId, ReqId};
        vec![
            EventPayload::UserMessage {
                msg_id: MsgId::from("msg_1"),
                content: Vec::new(),
                steered: false,
            },
            turn_started(),
            EventPayload::ModelResponse {
                req_id: ReqId::from("req_2"),
                msg_id: MsgId::from("msg_3"),
                reasoning: None,
                text: String::new(),
                tool_calls: vec![servo_agent_sdk::ToolCall {
                    call_id: CallId::from("call_a"),
                    name: "bash".to_owned(),
                    arguments_raw: r#"{"command":"delegate it","description":"ask"}"#.to_owned(),
                }],
                finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
                usage: servo_agent_sdk::Usage::default(),
                latency_ms: 5,
                thought_ms: None,
                raw_blob: BlobRef::new("sha256:raw"),
                interrupted: false,
                reasoning_details: None,
                served: None,
                reasoning_field: None,
            },
            EventPayload::ToolStarted {
                call_id: CallId::from("call_a"),
                description: "ask".to_owned(),
                command: "delegate it".to_owned(),
                timeout_s: 30,
                shell: None,
            },
            EventPayload::CommandInvoked {
                call_id: Some(CallId::from("call_a")),
                invocation_id: servo_agent_sdk::InvocationId::from("inv_1"),
                name: "delegate".to_owned(),
                argv: Vec::new(),
            },
        ]
    }

    /// A resume of a session a kill left inside `delegate`, end to end through the
    /// assembly: the session above says what the one below left, in its own log and
    /// in the result of the call that was waiting on it, and then the session below
    /// is closed.
    #[tokio::test]
    async fn a_resume_records_and_then_closes_the_sessions_it_settled() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (store, root) = stored(dir.path()).await;
        appended(&store, &root, killed_inside_delegate());
        let child = logged(&store, Some(&root), vec![turn_started()]);
        link(&store, &root, &child);
        leave(&store, &child, vec![Reaped::Stopped { pid: 4242 }]);
        let locked = store.lock_only(&root).expect("the lock");
        let below = settle_below(&store, &root, &mut Vec::new());
        let (open, _) = scan(locked).unwrap_or_else(|error| panic!("{}", error.into_fail()));

        let built = build(Request {
            resuming: true,
            descendants: below.nodes,
            ..request(&store, prepared(dir.path()), Arc::new(open))
        })
        .await
        .expect("a resumed session");
        drop(built);
        settle().await;

        let above = events_of(&store, &root);
        let reaped = above
            .iter()
            .position(|event| {
                matches!(
                    event,
                    servo_agent_sdk::EventPayload::CommandReaped {
                        pid: 4242,
                        session_id: Some(session),
                        ..
                    } if *session == child
                )
            })
            .unwrap_or_else(|| panic!("the group is named against the child: {above:?}"));
        let resumed = above
            .iter()
            .position(|event| matches!(event, servo_agent_sdk::EventPayload::SessionResumed { .. }))
            .expect("the resume is recorded");
        assert!(resumed < reaped, "after the resume, as a session's own are");
        let note = above
            .iter()
            .find_map(|event| match event {
                servo_agent_sdk::EventPayload::ToolFinished { output_inline, .. } => {
                    Some(output_inline.clone())
                }
                _ => None,
            })
            .expect("the call that was waiting is answered");
        assert!(
            note.contains(&format!("waiting on session {}", child.as_str()))
                && note.contains("was stopped"),
            "{note}"
        );

        assert!(
            events_of(&store, &child)
                .iter()
                .any(|event| matches!(event, servo_agent_sdk::EventPayload::TurnFinished { .. })),
            "the session below is closed after it"
        );
        assert!(!kept_pending(&store, &child));
    }

    /// The session above is written first, and a log that would not take it is
    /// the reason the ones below are left exactly as they were: the verdicts in
    /// their files are the only other account of it.
    #[tokio::test]
    async fn a_resume_whose_own_log_fails_leaves_the_sessions_below_for_the_next() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (store, root) = stored(dir.path()).await;
        appended(&store, &root, killed_inside_delegate());
        let child = logged(&store, Some(&root), vec![turn_started()]);
        link(&store, &root, &child);
        leave(&store, &child, vec![Reaped::Stopped { pid: 4242 }]);
        let before = events_of(&store, &child);
        let locked = store.lock_only(&root).expect("the lock");
        let below = settle_below(&store, &root, &mut Vec::new());
        let (open, _) = scan(locked).unwrap_or_else(|error| panic!("{}", error.into_fail()));
        let log = open.dir().join(servo_agent_core::EVENTS_FILE);
        fs::set_permissions(&log, std::os::unix::fs::PermissionsExt::from_mode(0o400))
            .expect("a log that takes no append");

        let built = build(Request {
            resuming: true,
            descendants: below.nodes,
            ..request(&store, prepared(dir.path()), Arc::new(open))
        })
        .await
        .expect("a session is built even when its log is not writable");
        assert!(built.session.log_failure().is_some(), "the log refused");
        drop(built);
        settle().await;
        fs::set_permissions(&log, std::os::unix::fs::PermissionsExt::from_mode(0o600))
            .expect("restore the log");

        assert_eq!(
            events_of(&store, &child),
            before,
            "the session below is not touched before the one above it is written"
        );
        assert!(kept_pending(&store, &child));
    }

    /// A fresh session gets a stored prompt but no log: a session that has not
    /// said anything yet is not on disk, so nothing lists it and nothing resume
    /// finds it, and the `session.created` its first message commits is what
    /// brings it into being.
    #[tokio::test]
    async fn a_fresh_session_is_built_with_its_prompt_stored() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path().join("store"));
        let open = Arc::new(store.create(new_session("/work")).expect("a session"));
        let prepared = prepared(dir.path());
        let workspace = dir.path().to_string_lossy().into_owned();
        let built = build(Request {
            workspace: workspace.clone(),
            ..request(&store, prepared, open.clone())
        })
        .await
        .expect("a session");

        assert_eq!(built.session.id(), &open.meta().id);
        assert!(
            built.warnings.is_empty(),
            "nothing was wrong with it: {:?}",
            built.warnings
        );
        assert!(built.shadowed.is_empty(), "{:?}", built.shadowed);

        assert!(
            !open.dir().join(servo_agent_core::EVENTS_FILE).exists(),
            "a session with no message in it has no log"
        );
        let blobs: Vec<_> = fs::read_dir(open.dir().join(servo_agent_core::BLOBS_DIR))
            .expect("the blob directory")
            .collect();
        assert_eq!(blobs.len(), 1, "the system prompt is stored with the log");
    }

    /// The warning from a failed log initialization survives a build that fails
    /// after resolving it, so shutdown can still print it.
    #[tokio::test]
    async fn a_failed_build_keeps_the_logging_warning_for_shutdown() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path().join("store"));
        let open = Arc::new(store.create(new_session("/work")).expect("a session"));
        let mut prepared = prepared(dir.path());
        let home = dir.path().join("home");
        fs::write(&home, "blocker").expect("blocker");
        prepared.home = Some(home);
        prepared.config.sandbox.mode = "docker".to_owned();
        let logging = crate::logging::LoggingCell::new();
        let failed = build(Request {
            workspace: dir.path().to_string_lossy().into_owned(),
            logging: logging.clone(),
            ..request(&store, prepared, open)
        })
        .await
        .err()
        .expect("this build has no next sandbox");
        assert!(failed.message().contains("no executor"), "{failed}");
        assert_eq!(
            logging.take_pending_warning(),
            Some(servo_agent_core::LOGGING_WARNING_MESSAGE),
            "the dropped build must not consume the warning"
        );
        assert_eq!(logging.take_pending_warning(), None);
    }

    /// A successful build hands the missing-home warning to its frontend and
    /// stops later resolves or shutdown from repeating it.
    #[tokio::test]
    async fn a_successful_build_acknowledges_the_missing_home_warning() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path().join("store"));
        let open = Arc::new(store.create(new_session("/work")).expect("a session"));
        let mut prepared = prepared(dir.path());
        prepared.home = None;
        let logging = crate::logging::LoggingCell::new();
        let built = build(Request {
            workspace: dir.path().to_string_lossy().into_owned(),
            logging: logging.clone(),
            ..request(&store, prepared, open)
        })
        .await
        .expect("a session");
        assert_eq!(
            built.warnings,
            vec![servo_agent_core::LOGGING_WARNING_MESSAGE.to_owned()]
        );
        assert_eq!(logging.take_pending_warning(), None);
    }

    /// An explicit effort is checked against the model's profile and reaches both
    /// the session and the handle its commands and children see.
    #[tokio::test]
    async fn an_explicit_effort_is_wired_into_the_session_and_hosted_handle() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path().join("store"));
        let open = Arc::new(store.create(new_session("/work")).expect("a session"));
        let built = build(Request {
            workspace: dir.path().to_string_lossy().into_owned(),
            effort: Some(ReasoningEffort::parse("high").expect("a valid level")),
            ..request(&store, prepared_with(dir.path(), LEVELS), open)
        })
        .await
        .expect("a session");
        let expected = ReasoningInfo {
            effort: Some("high".to_owned()),
            supported: vec!["low".to_owned(), "medium".to_owned(), "high".to_owned()],
        };
        assert_eq!(built.session.reasoning_info(), expected);
        assert_eq!(built.hosted.reasoning(), expected);
    }

    /// The handle a command and a surface hold names the session's own directory
    /// in the store, which is what a plugin's per-session state is named under.
    #[tokio::test]
    async fn the_hosted_handle_names_the_directory_of_the_session_in_the_store() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path().join("store"));
        let open = Arc::new(store.create(new_session("/work")).expect("a session"));
        let session_dir = open.dir().to_path_buf();
        let built = build(Request {
            workspace: dir.path().to_string_lossy().into_owned(),
            ..request(&store, prepared_with(dir.path(), LEVELS), open)
        })
        .await
        .expect("a session");
        assert_eq!(built.hosted.dir(), Some(session_dir.clone()));
        assert_eq!(
            built.hosted.plugin_dir("checkpoints"),
            Some(session_dir.join("plugins").join("checkpoints"))
        );
    }

    /// With no flag the model's declared default is the level in force, and the
    /// model's levels are what the surface offers.
    #[tokio::test]
    async fn the_configured_default_effort_is_effective_without_a_flag() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path().join("store"));
        let open = Arc::new(store.create(new_session("/work")).expect("a session"));
        let built = build(Request {
            workspace: dir.path().to_string_lossy().into_owned(),
            ..request(&store, prepared_with(dir.path(), LEVELS), open)
        })
        .await
        .expect("a session");
        let expected = ReasoningInfo {
            effort: Some("medium".to_owned()),
            supported: vec!["low".to_owned(), "medium".to_owned(), "high".to_owned()],
        };
        assert_eq!(built.session.reasoning_info(), expected);
        assert_eq!(built.hosted.reasoning(), expected);
    }

    /// Naming a level the model does not declare is refused before the session
    /// exists, and the refusal names the model, the level, and what it does take.
    #[tokio::test]
    async fn an_explicit_effort_the_model_does_not_declare_is_refused() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path().join("store"));
        let open = Arc::new(store.create(new_session("/work")).expect("a session"));
        let failed = build(Request {
            workspace: dir.path().to_string_lossy().into_owned(),
            effort: Some(ReasoningEffort::parse("max").expect("a valid level")),
            ..request(&store, prepared_with(dir.path(), LEVELS), open)
        })
        .await
        .err()
        .expect("an unsupported level is refused");
        let message = failed.message();
        assert!(message.contains("openai"), "{message}");
        assert!(message.contains("gpt-5"), "{message}");
        assert!(message.contains("`max`"), "{message}");
        assert!(message.contains("low, medium, high"), "{message}");
        assert!(message.contains("--effort"), "{message}");
    }

    /// A model that declares no levels cannot take an explicit effort, and the
    /// refusal says where to declare them.
    #[tokio::test]
    async fn an_explicit_effort_without_declared_levels_points_at_the_config() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path().join("store"));
        let open = Arc::new(store.create(new_session("/work")).expect("a session"));
        let failed = build(Request {
            workspace: dir.path().to_string_lossy().into_owned(),
            effort: Some(ReasoningEffort::parse("low").expect("a valid level")),
            ..request(&store, prepared(dir.path()), open)
        })
        .await
        .err()
        .expect("a model with no levels refuses an effort");
        let message = failed.message();
        assert!(
            message.contains("declares no reasoning levels"),
            "{message}"
        );
        assert!(
            message.contains("capabilities.reasoning.efforts"),
            "{message}"
        );
    }

    /// A resumed run's explicit flag overrides the override stored in its log.
    #[tokio::test]
    async fn a_resume_effort_flag_overrides_the_stored_override() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (store, id) = stored_with(dir.path(), LEVELS, Some("low")).await;
        let locked = store.lock_only(&id).expect("the lock");
        let (open, torn) = match scan(locked) {
            Ok(scanned) => scanned,
            Err(error) => panic!("the log reads: {}", error.into_fail()),
        };
        assert!(torn.is_none(), "the log is whole: {torn:?}");
        let built = build(Request {
            resuming: true,
            workspace: dir.path().to_string_lossy().into_owned(),
            effort: Some(ReasoningEffort::parse("high").expect("a valid level")),
            ..request(&store, prepared_with(dir.path(), LEVELS), Arc::new(open))
        })
        .await
        .expect("a resumed session");
        assert_eq!(
            built.session.reasoning_info().effort.as_deref(),
            Some("high")
        );
        assert_eq!(built.hosted.reasoning().effort.as_deref(), Some("high"));
    }

    /// A resume reads the log it locked through `scan`, and the events it commits
    /// continue from where the stored ones stopped.
    #[tokio::test]
    async fn a_resumed_session_is_built_from_the_log_it_locked() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (store, id) = stored(dir.path()).await;
        let prepared = prepared(dir.path());
        let locked = store.lock_only(&id).expect("the lock");
        let (open, torn) = match scan(locked) {
            Ok(scanned) => scanned,
            Err(error) => panic!("the log reads: {}", error.into_fail()),
        };
        assert!(torn.is_none(), "the log is whole: {torn:?}");
        let dir = open.dir().to_path_buf();

        let built = build(Request {
            resuming: true,
            ..request(&store, prepared, Arc::new(open))
        })
        .await
        .expect("a resumed session");

        assert_eq!(built.session.id(), &id);
        let log = fs::read_to_string(dir.join(servo_agent_core::EVENTS_FILE)).expect("the log");
        assert!(log.contains("session.resumed"), "{log}");
        assert!(
            log.contains("session.created"),
            "the earlier events are still there: {log}"
        );
    }

    /// `--resume` with no id means the newest session a person started in the
    /// directory the command was typed in, and an id is resolved to the one it
    /// names before anything is locked.
    #[tokio::test]
    async fn a_resume_resolves_the_session_it_names_before_locking_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (store, id) = stored(dir.path()).await;
        let mut skipped = Vec::new();

        let latest = match lock(&store, &Resume::Latest, "/work", &mut skipped) {
            Ok(locked) => locked,
            Err(error) => panic!("the newest session in the workspace: {}", error.into_fail()),
        };
        let opened = match latest.into_session() {
            Ok(opened) => opened,
            Err(error) => panic!("its index reads: {}", missing(error).into_fail()),
        };
        assert_eq!(opened.meta().id, id, "the newest one is the one resumed");
        drop(opened);

        // A prefix names the one id it matches, which is what a person typing
        // the first characters of an id expects.
        let prefix = id.as_str()[..8].to_owned();
        let by_prefix = match lock(&store, &Resume::Id(prefix), "/work", &mut skipped) {
            Ok(locked) => locked,
            Err(error) => panic!("a prefix of a stored id: {}", error.into_fail()),
        };
        let opened = match by_prefix.into_session() {
            Ok(opened) => opened,
            Err(error) => panic!("its index reads: {}", missing(error).into_fail()),
        };
        assert_eq!(opened.meta().id, id);
        assert!(
            skipped.is_empty(),
            "nothing had to be left out: {skipped:?}"
        );
    }

    /// A resume with no id takes the newest session a person started in this
    /// directory, and what it had to bypass arrives as a warning rather than as a
    /// refusal: one directory whose log cannot be read must not cost the person
    /// the session the resume was actually after.
    #[tokio::test]
    async fn a_resume_with_no_id_takes_the_newest_session_and_reports_what_it_bypassed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (store, id) = stored(dir.path()).await;
        let broken = store.root().join("20260101-115900-dead");
        fs::create_dir_all(&broken).expect("a session directory");
        fs::write(broken.join("events.jsonl"), [0xff, 0xfe, b'\n'])
            .expect("a log nothing can read");

        let mut skipped = Vec::new();
        let locked = lock(&store, &Resume::Latest, "/work", &mut skipped)
            .unwrap_or_else(|error| panic!("a session to resume: {}", error.into_fail().message()));
        let opened = locked.into_session().expect("the session it locked");
        assert_eq!(opened.meta().id, id, "the newest session in this directory");
        assert_eq!(skipped.len(), 1, "{skipped:?}");
        assert!(
            skipped[0].contains("20260101-115900-dead"),
            "{}",
            skipped[0]
        );
    }

    /// A servo killed inside `delegate` leaves the child as the newest log in the
    /// directory. `--resume` with no id continues the parent, which is the one
    /// left unfinished; the child is still there to resume by its id.
    #[tokio::test]
    async fn a_resume_with_no_id_takes_the_parent_over_a_newer_child() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (store, parent) = stored(dir.path()).await;
        let child = stored_child(&store, &parent);
        let listed = store.list(Some("/work")).expect("a listing").entries;
        assert!(
            listed.iter().any(|meta| meta.id == child),
            "the child is listed: {listed:?}"
        );

        let mut skipped = Vec::new();
        let locked = lock(&store, &Resume::Latest, "/work", &mut skipped)
            .unwrap_or_else(|error| panic!("a session to resume: {}", error.into_fail().message()));
        let opened = locked.into_session().expect("the session it locked");
        assert_eq!(opened.meta().id, parent, "the one a person started");
        drop(opened);

        let by_id = lock(
            &store,
            &Resume::Id(child.as_str().to_owned()),
            "/work",
            &mut skipped,
        )
        .unwrap_or_else(|error| panic!("a child by its id: {}", error.into_fail().message()));
        let opened = by_id.into_session().expect("the child it locked");
        assert_eq!(opened.meta().id, child, "an id still names a child");
    }

    /// Nothing but children is not an empty directory, and the answer is not the
    /// one a frontend gives an empty one: it has to say where the children went.
    #[tokio::test]
    async fn a_directory_with_only_children_is_refused_with_the_way_to_resume_one() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path().join("store"));
        stored_child(&store, &id());
        let refuse = || {
            lock(&store, &Resume::Latest, "/work", &mut Vec::new())
                .expect_err("a child is not what latest resumes")
        };

        let cli = refuse();
        assert!(
            !matches!(cli, super::OpenError::Absent(_)),
            "the phrase for an empty directory would hide the children"
        );
        let said = cli.into_fail();
        assert!(said.to_string().contains("child"), "{said}");
        assert!(said.message().contains("by its id"), "{}", said.message());

        // A surface built on the manager is told the same, in the one string it
        // is handed.
        let manager: Error = refuse().into();
        assert!(
            manager.to_string().contains("servo session ls"),
            "{manager}"
        );
    }

    /// A resume that names a session the store does not have is an absence, and a
    /// session another process holds is a lock: a frontend says different things
    /// about them, so the two cannot arrive as the same failure.
    #[tokio::test]
    async fn a_session_that_is_not_there_is_not_a_session_that_is_locked() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (store, id) = stored(dir.path()).await;
        let mut skipped = Vec::new();

        let absent = lock(
            &store,
            &Resume::Id("nosuchid".to_owned()),
            "/work",
            &mut skipped,
        )
        .expect_err("an id the store never wrote");
        assert!(
            matches!(absent, super::OpenError::Absent(_)),
            "a session that is not there is an absence"
        );

        let held = store.lock_only(&id).expect("the lock this process holds");
        let locked = lock(
            &store,
            &Resume::Id(id.as_str().to_owned()),
            "/work",
            &mut skipped,
        )
        .expect_err("a session this process already holds");
        assert!(
            matches!(locked, super::OpenError::Locked(_)),
            "a lock that cannot be taken is not an absence"
        );
        drop(held);
    }

    /// A build with nothing to host starts no socket: an empty command table is a
    /// session with no plugin commands, not a dispatcher with no commands in it.
    #[test]
    fn a_session_that_hosts_no_commands_starts_no_dispatcher() {
        let started = super::start_dispatcher(
            None,
            None,
            &[],
            servo_agent_core::Emitter::new(Arc::new(DiscardEvents)),
            None,
        );
        assert!(
            matches!(started, Ok(None)),
            "there is nothing to dispatch to"
        );
    }

    /// The command line's answer is the store's own words, whatever class the
    /// refusal was put in for a frontend.
    #[test]
    fn every_refusal_prints_the_failure_it_was_classified_from() {
        assert!(
            missing(StoreError::NotFound(id()))
                .into_fail()
                .to_string()
                .contains(id().as_str())
        );
        assert!(
            missing(StoreError::Corrupt {
                path: "/store/events.jsonl".into(),
                reason: "not json".to_owned(),
            })
            .into_fail()
            .to_string()
            .contains("not json")
        );
    }

    /// A `-m` flag is the session's model, and without one the stored model is,
    /// spelled the way config parses an endpoint out of it.
    #[test]
    fn the_model_is_the_flag_or_the_one_the_log_was_written_with() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        let open = Arc::new(store.create(new_session("/work")).expect("a session"));

        assert_eq!(
            spec(None, Some(&open)).as_deref(),
            Some("openai/gpt-5"),
            "a resume keeps the endpoint the session was stored with"
        );
        assert_eq!(
            spec(Some("anthropic/claude"), Some(&open)).as_deref(),
            Some("anthropic/claude"),
            "a flag asked for a different model"
        );
        assert_eq!(spec(None, None), None, "a fresh run names no model");
    }

    /// A resumed session runs where it was stored; a fresh one runs where the
    /// config was found, and a directory with no spelling falls back to the one
    /// the store accepted.
    #[test]
    fn a_session_runs_in_the_directory_it_was_stored_in() {
        let dir = tempfile::tempdir().expect("temp dir");
        let prepared = prepared(dir.path());
        assert_eq!(
            workspace(Some("/stored".to_owned()), &prepared, "/here"),
            "/stored",
            "a resume keeps the directory its index was written with"
        );
        assert_eq!(
            workspace(None, &prepared, "/here"),
            dir.path().to_string_lossy(),
            "a fresh session runs where the config was read"
        );

        use std::os::unix::ffi::OsStringExt as _;
        let mut unreadable = prepared;
        unreadable.cwd = PathBuf::from(OsString::from_vec(b"/work/\xff".to_vec()));
        assert_eq!(
            workspace(None, &unreadable, "/accepted"),
            "/accepted",
            "a directory that has no spelling is not recorded lossily"
        );
    }

    /// A window or price the cache supplies is the one a refresh keeps current, so a
    /// stale cache that lists the model is still refreshed; and an attempt that failed
    /// is not repeated by every session that starts within the day.
    #[tokio::test]
    async fn a_cached_window_and_price_are_still_refreshed_and_a_failed_attempt_is_not_repeated() {
        let dir = tempfile::tempdir().expect("temp dir");
        let url = "http://127.0.0.1:1/api.json";
        let now = std::time::UNIX_EPOCH + Duration::from_secs(10_000_000);
        let mut prepared = prepared(dir.path());
        prepared
            .env
            .insert("SERVO_MODELS_DEV_URL".to_owned(), url.to_owned());
        prepared.config.catalog = servo_agent_core::ModelCatalog::from_catalog(
            r#"{"openai": {"models": {"gpt-5": {"limit": {"context": 1000},
                "cost": {"input": 1, "output": 2}}}}}"#,
            10_000_000 - 90_000,
        )
        .expect("an old catalog");
        assert_eq!(
            prepared
                .config
                .reasoning_profile(&prepared.config.model)
                .context_window,
            Some(1000),
            "the cache already gives the model a window"
        );
        assert!(
            prepared
                .config
                .price_table()
                .get("openai", "gpt-5")
                .is_some(),
            "and a price"
        );
        let (_, path) = models_dev_refresh(&prepared, now).expect("refreshed anyway");

        servo_agent_core::refresh_models_dev(url, &path, now)
            .await
            .expect_err("nothing listens there");
        prepared.config.catalog = servo_agent_core::ModelCatalog::load(&path);

        assert!(
            models_dev_refresh(&prepared, now + Duration::from_secs(60)).is_none(),
            "tried a minute ago"
        );
        assert!(
            models_dev_refresh(&prepared, now + Duration::from_secs(2 * 24 * 3600)).is_some(),
            "tried again two days later"
        );
    }

    /// A short `servo run` ends while the catalog is still downloading; the fetch
    /// recorded its attempt on starting, so dropping it would leave nothing cached
    /// and no retry for a day.
    #[tokio::test]
    async fn a_finished_run_waits_for_a_refresh_that_is_still_fetching() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let done = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&done);
        let refresh = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            flag.store(true, Ordering::SeqCst);
        });

        settle_refresh_within(Some(refresh), Duration::from_secs(5)).await;

        assert!(done.load(Ordering::SeqCst), "the fetch finished first");
    }

    #[tokio::test]
    async fn a_refresh_that_outlasts_the_grace_is_not_waited_for_past_it() {
        let started = std::time::Instant::now();
        let refresh = tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(30)).await;
        });

        settle_refresh_within(Some(refresh), Duration::from_millis(50)).await;

        let waited = started.elapsed();
        assert!(waited >= Duration::from_millis(50), "{waited:?}");
        assert!(waited < Duration::from_secs(5), "{waited:?}");
    }

    #[tokio::test]
    async fn no_refresh_and_one_that_failed_settle_at_once() {
        settle_refresh_within(None, Duration::from_secs(30)).await;

        let failed = tokio::spawn(async { panic!("the fetch task fell over") });
        settle_refresh_within(Some(failed), Duration::from_secs(30)).await;
    }

    /// The compaction plugin waits on a child session, so its manifest asks for
    /// longer than the host's default; a configured `hook_timeout_s` still wins, and
    /// a plugin that says nothing has none.
    #[test]
    fn a_plugin_declared_hook_timeout_is_the_default_and_the_config_overrides_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let prepared = prepared(dir.path());

        let defaults = effective_hook_timeouts(&prepared.plugins, &prepared.config.plugins);
        assert_eq!(defaults.get("compaction"), Some(&Duration::from_secs(120)));
        assert_eq!(defaults.get("secrets"), None, "the host default applies");

        let settings: BTreeMap<String, serde_json::Map<String, serde_json::Value>> =
            serde_json::from_value(json!({"compaction": {"hook_timeout_s": 7}})).expect("settings");
        let overridden = effective_hook_timeouts(&prepared.plugins, &settings);
        assert_eq!(overridden.get("compaction"), Some(&Duration::from_secs(7)));
    }

    fn with_url(mut prepared: crate::app::Prepared, url: &str) -> crate::app::Prepared {
        prepared
            .env
            .insert("SERVO_MODELS_DEV_URL".to_owned(), url.to_owned());
        prepared
    }

    /// A model whose context window the config states, so the window is settled and
    /// only the capability facts the catalog carries can still be missing.
    fn with_configured_window(dir: &std::path::Path, url: &str) -> crate::app::Prepared {
        with_url(
            prepared_with(
                dir,
                r#"{
                    "model": {"default": "openai/gpt-5"},
                    "providers": {"openai": {
                        "base_url": "https://api.example.test/v1",
                        "api_key_env": "PATH",
                        "models": {"gpt-5": {"context_window": 200000}}
                    }}
                }"#,
            ),
            url,
        )
    }

    const CATALOG_URL: &str = "http://catalog.test/api.json";

    fn fetched_at(seconds_ago: u64) -> servo_agent_core::ModelCatalog {
        servo_agent_core::ModelCatalog::from_catalog(
            r#"{"other": {"models": {"m": {"limit": {"context": 1000},
                "cost": {"input": 1, "output": 2}}}}}"#,
            10_000_000 - seconds_ago,
        )
        .expect("a catalog")
    }

    /// The catalog is fetched while the config leaves anything it would supply to
    /// it, once the cache is stale, and never with the fetch turned off, while the
    /// cache is fresh, or when the config states all of it.
    #[test]
    fn the_catalog_is_fetched_only_for_an_unstated_value_with_a_stale_cache() {
        let dir = tempfile::tempdir().expect("temp dir");
        let now = std::time::UNIX_EPOCH + Duration::from_secs(10_000_000);

        let unknown = with_url(prepared(dir.path()), CATALOG_URL);
        let (url, path) = models_dev_refresh(&unknown, now).expect("asked for");
        assert_eq!(url, CATALOG_URL);
        assert_eq!(path, dir.path().join("home/cache/models-dev.json"));

        assert!(
            models_dev_refresh(&prepared(dir.path()), now).is_none(),
            "no variable means no fetch under test"
        );
        assert!(
            models_dev_refresh(&with_url(prepared(dir.path()), ""), now).is_none(),
            "an empty variable turns it off"
        );

        let mut fresh = with_url(prepared(dir.path()), CATALOG_URL);
        let priced = r#"{"other": {"models": {"m": {"limit": {"context": 1000},
            "cost": {"input": 1, "output": 2}}}}}"#;
        fresh.config.catalog =
            servo_agent_core::ModelCatalog::from_catalog(priced, 10_000_000 - 60)
                .expect("a catalog");
        assert!(
            models_dev_refresh(&fresh, now).is_none(),
            "a fresh cache is not asked again, even for a model it does not list"
        );

        // What a build that kept no prices wrote: windows fetched a minute ago,
        // and an attempt that has long since aged out.
        let old_cache = dir.path().join("old-cache.json");
        fs::write(
            &old_cache,
            json!({
                "fetched_at": 10_000_000 - 60,
                "attempted_at": 1,
                "windows": {"other": {"m": 1000}}
            })
            .to_string(),
        )
        .expect("an old cache");
        fresh.config.catalog = servo_agent_core::ModelCatalog::load(&old_cache);
        assert!(
            models_dev_refresh(&fresh, now).is_some(),
            "a fresh cache without prices, as an older build wrote it, is asked once more"
        );
    }

    /// A stated window and a stated price each settle one part of what the catalog
    /// supplies; with the capabilities stated too, only both settle the fetch. A
    /// cache rate is not a price, and a free price is one.
    #[test]
    fn a_stated_window_alone_or_a_stated_price_alone_still_asks_the_catalog() {
        let dir = tempfile::tempdir().expect("temp dir");
        let now = std::time::UNIX_EPOCH + Duration::from_secs(10_000_000);
        let window = r#""context_window": 200000"#;
        let price = r#""pricing": {"input_per_mtok": 1, "output_per_mtok": 2}"#;
        let free = r#""pricing": {"input_per_mtok": 0, "output_per_mtok": 0}"#;
        let cache_rates = r#""caching": {"read_per_mtok": 0.1, "write_per_mtok": 1}"#;
        let config = |provider: &str, model: &str| {
            format!(
                r#"{{
                    "model": {{"default": "openai/gpt-5"}},
                    "providers": {{"openai": {{
                        "base_url": "https://api.example.test/v1",
                        "api_key_env": "PATH",
                        "capabilities": {{"reasoning": {{"echo": "none"}}, "parts": ["text"]}},
                        {provider}
                        "models": {{"gpt-5": {{{model}}}}}
                    }}}}
                }}"#
            )
        };

        for (provider, model, asks, why) in [
            ("", "", true, "neither is stated"),
            (
                "",
                window,
                true,
                "the window is stated and the price is not",
            ),
            ("", price, true, "the price is stated and the window is not"),
            (
                &format!("{price},"),
                window,
                false,
                "the window on the model and the price on its provider",
            ),
            (
                "",
                &format!("{window}, {price}"),
                false,
                "both on the model",
            ),
            ("", &format!("{window}, {free}"), false, "free is a price"),
            (
                &format!("{cache_rates},"),
                window,
                true,
                "cache rates alone price nothing",
            ),
        ] {
            let mut prepared = prepared_with(dir.path(), &config(provider, model));
            prepared.env.insert(
                "SERVO_MODELS_DEV_URL".to_owned(),
                "http://catalog.test/".to_owned(),
            );
            assert_eq!(models_dev_refresh(&prepared, now).is_some(), asks, "{why}");
        }
    }

    /// The catalog also carries capability facts, so a stated window and price do
    /// not settle the fetch while a capability it has a fact for is undeclared.
    #[test]
    fn a_stated_window_and_price_still_ask_the_catalog_for_an_undeclared_capability() {
        let dir = tempfile::tempdir().expect("temp dir");
        let now = std::time::UNIX_EPOCH + Duration::from_secs(10_000_000);
        let echo = r#""reasoning": {"echo": "reasoning"}"#;
        let parts = r#""parts": ["text"]"#;
        let knob = r#""request": {"tool_choice": "auto"}"#;
        let format = r#""request": {"response_format": "json_object"}"#;
        let seed = r#""request": {"seed": 7}"#;

        for (capabilities, request, asks, why) in [
            (String::new(), "", true, "nothing is declared"),
            (echo.to_owned(), "", true, "the parts are not"),
            (parts.to_owned(), "", true, "the echo is not"),
            (format!("{echo}, {parts}"), "", false, "both are"),
            (
                format!("{echo}, {parts}"),
                seed,
                false,
                "the catalog has no fact about a seed",
            ),
            (
                format!("{echo}, {parts}"),
                knob,
                true,
                "the catalog can refuse a tool knob",
            ),
            (
                format!("{echo}, {parts}"),
                format,
                true,
                "the catalog can refuse a response format",
            ),
            (
                format!(r#"{echo}, {parts}, "request_params": ["tool_choice"]"#),
                knob,
                false,
                "a declared knob is not checked against the catalog",
            ),
        ] {
            let request = match request {
                "" => String::new(),
                request => format!(", {request}"),
            };
            let config = format!(
                r#"{{
                    "model": {{"default": "openai/gpt-5"}},
                    "providers": {{"openai": {{
                        "base_url": "https://api.example.test/v1",
                        "api_key_env": "PATH",
                        "models": {{"gpt-5": {{
                            "context_window": 200000,
                            "pricing": {{"input_per_mtok": 1, "output_per_mtok": 2}},
                            "capabilities": {{{capabilities}}}{request}
                        }}}}
                    }}}}
                }}"#
            );
            let prepared = with_url(prepared_with(dir.path(), &config), CATALOG_URL);
            assert_eq!(models_dev_refresh(&prepared, now).is_some(), asks, "{why}");
        }
    }

    /// Capability facts come from the same cache as windows, so a model whose window
    /// is configured still needs the catalog: without a refresh its facts stay empty
    /// or stale for as long as the config states that window.
    #[test]
    fn a_configured_window_does_not_stop_a_stale_cache_from_refreshing() {
        let dir = tempfile::tempdir().expect("temp dir");
        let now = std::time::UNIX_EPOCH + Duration::from_secs(10_000_000);

        let mut stated = with_configured_window(dir.path(), CATALOG_URL);
        assert!(
            stated
                .config
                .configured_context_window(&stated.config.model)
                .is_some(),
            "the window is the config's"
        );
        let (url, path) = models_dev_refresh(&stated, now).expect("no cache at all is stale");
        assert_eq!(url, CATALOG_URL);
        assert_eq!(path, dir.path().join("home/cache/models-dev.json"));

        stated.config.catalog = fetched_at(2 * 24 * 3600);
        assert!(
            models_dev_refresh(&stated, now).is_some(),
            "a cache older than a day is stale whatever the config states"
        );
    }

    #[test]
    fn a_configured_window_with_a_fresh_cache_of_facts_is_not_refreshed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let now = std::time::UNIX_EPOCH + Duration::from_secs(10_000_000);
        let mut stated = with_configured_window(dir.path(), CATALOG_URL);
        stated.config.catalog = fetched_at(60);
        assert!(models_dev_refresh(&stated, now).is_none());
    }

    /// A catalog that cannot be reached is tried once a day, not by every session,
    /// and the empty variable that turns the fetch off wins over everything else.
    #[test]
    fn a_configured_window_keeps_the_one_attempt_a_day_rule_and_the_opt_out() {
        let dir = tempfile::tempdir().expect("temp dir");
        let now = std::time::UNIX_EPOCH + Duration::from_secs(10_000_000);

        let off = with_configured_window(dir.path(), "");
        assert!(
            models_dev_refresh(&off, now).is_none(),
            "an empty variable turns it off for a stale cache too"
        );

        let mut tried = with_configured_window(dir.path(), CATALOG_URL);
        let cache = dir.path().join("home/cache/models-dev.json");
        std::fs::create_dir_all(cache.parent().expect("a parent")).expect("cache dir");
        std::fs::write(
            &cache,
            r#"{"fetched_at": 1, "attempted_at": 9999990, "windows": {}}"#,
        )
        .expect("a cache after a failed attempt");
        tried.config.catalog = servo_agent_core::ModelCatalog::load(&cache);
        assert!(
            models_dev_refresh(&tried, now).is_none(),
            "an attempt ten seconds ago is not repeated"
        );
        assert!(
            models_dev_refresh(&tried, now + Duration::from_secs(2 * 24 * 3600)).is_some(),
            "tried again two days later"
        );
    }

    /// A zero would switch every hook off, so the floor is one second.
    #[test]
    fn a_hook_timeout_is_never_shorter_than_a_second() {
        let settings = |value: serde_json::Value| {
            let map: BTreeMap<String, serde_json::Map<String, _>> =
                serde_json::from_value(json!({ "tui": value })).expect("settings");
            hook_timeouts(&map)
        };

        assert_eq!(
            settings(json!({ "hook_timeout_s": 30 })).get("tui"),
            Some(&Duration::from_secs(30))
        );
        assert_eq!(
            settings(json!({ "hook_timeout_s": 0 })).get("tui"),
            Some(&Duration::from_secs(1)),
            "a zero would time every hook out instantly"
        );
        assert!(
            settings(json!({ "other": true })).is_empty(),
            "a plugin that configured no timeout has none"
        );
        assert!(
            settings(json!({ "hook_timeout_s": "30" })).is_empty(),
            "a timeout that is not a number is not a timeout"
        );
    }

    #[test]
    fn a_session_the_store_does_not_have_is_an_absence() {
        let errors = [
            StoreError::NotFound(id()),
            StoreError::NotInitialized(id()),
            StoreError::NothingToResume {
                cwd: "/work".to_owned(),
                only_children: false,
            },
        ];
        for error in errors {
            let refused: Error = missing(error).into();
            // The spelling `refused` in the headless frontend compares against, so
            // a resume of an empty workspace is not reported as some failure.
            assert_eq!(refused.to_string(), format!("Invalid: {NO_SESSION}"));
        }
    }

    struct LeakyPrompt;

    impl servo_agent_sdk::PromptContribution for LeakyPrompt {
        fn id(&self) -> &'static str {
            "leak"
        }

        fn order(&self) -> i32 {
            50
        }

        fn render(&self, _: &servo_agent_sdk::PromptEnv) -> Option<String> {
            Some("A contributed block names cli-secret here.".to_owned())
        }
    }

    struct LeakyRedactor;

    impl servo_agent_sdk::Redactor for LeakyRedactor {
        fn id(&self) -> &str {
            "leaky"
        }

        fn redact(&self, text: &str, _: &[String]) -> servo_agent_sdk::Redaction {
            let count = text.matches("cli-secret").count();
            servo_agent_sdk::Redaction {
                text: text.replace("cli-secret", "[redacted]"),
                count,
            }
        }
    }

    struct LeakyPlugin;

    impl servo_agent_sdk::Plugin for LeakyPlugin {
        fn manifest(&self) -> servo_agent_sdk::Manifest {
            servo_agent_sdk::Manifest::new("leaky", "0.0.0", "only redaction and a prompt")
        }

        fn register(
            &self,
            registry: &mut servo_agent_sdk::Registry,
            config: &servo_agent_sdk::PluginConfig,
        ) -> servo_agent_sdk::Result<()> {
            config.expect_no_settings()?;
            registry.prompt(Arc::new(LeakyPrompt));
            registry.redactor(Arc::new(LeakyRedactor));
            Ok(())
        }
    }

    fn prepared_with_leaky_redactor(dir: &std::path::Path) -> Prepared {
        let config_path = dir.join("config.json");
        fs::write(&config_path, CONFIG).expect("write the config");
        let user_config = config_path.clone();
        let sources = Sources::new(dir)
            .with_user_config(config_path)
            .with_env("PATH", "sk-test");
        let config = load(&sources, None).expect("a usable config");
        let mut builtins = plugins::builtins();
        builtins.retain(|plugin| plugin.manifest().id != "secrets");
        builtins.push(Arc::new(LeakyPlugin));
        let plugins = PluginSet::load(&builtins, &config.plugins, plugins::REQUIRED, "servo")
            .expect("the required plugins");
        let store = plugins.secret_store();
        let redaction = plugins
            .redaction()
            .with_seeds(config.credential_values_from_env(&sources.env));
        redaction.withhold(config.secret_env_names());
        Prepared {
            config,
            cwd: dir.to_path_buf(),
            plugins,
            home: Some(dir.join("home")),
            user_config: Some(user_config),
            env: sources.env,
            store,
            redaction,
            policy: servo_agent_core::ProjectConfigPolicy::RequireTrust,
        }
    }

    /// A plugin that registers only a redactor still has it consumed: the prompt
    /// the CLI stores and hashes is the redacted one, so the blob, the session's
    /// prompt, and the later request cannot disagree.
    #[tokio::test]
    async fn a_contributed_redactor_redacts_the_prompt_before_it_is_stored() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path().join("store"));
        let open = Arc::new(store.create(new_session("/work")).expect("a session"));
        let prepared = prepared_with_leaky_redactor(dir.path());
        let workspace = dir.path().to_string_lossy().into_owned();
        let built = build(Request {
            workspace,
            ..request(&store, prepared, open.clone())
        })
        .await
        .expect("a session");

        let prompt = built.session.prompt().text();
        assert!(!prompt.contains("cli-secret"), "{prompt}");
        assert!(prompt.contains("A contributed block names [redacted] here."));
        let blobs: Vec<_> = fs::read_dir(open.dir().join(servo_agent_core::BLOBS_DIR))
            .expect("the blob directory")
            .map(|entry| entry.expect("an entry").path())
            .collect();
        assert_eq!(blobs.len(), 1, "only the prompt is stored at assembly");
        let stored = fs::read_to_string(&blobs[0]).expect("the prompt blob is text");
        assert_eq!(stored, prompt, "the stored blob is the redacted prompt");
    }

    #[test]
    fn a_resume_that_failed_for_another_reason_is_not_an_absence() {
        let locked: Error = missing(StoreError::SessionLocked {
            id: id(),
            pid: Some(4242),
        })
        .into();
        assert!(matches!(locked, Error::Locked(_)), "{locked}");
        let corrupt: Error = missing(StoreError::Corrupt {
            path: "/store/session.log".into(),
            reason: "not json".to_owned(),
        })
        .into();
        assert!(matches!(corrupt, Error::Other(_)), "{corrupt}");
    }
}

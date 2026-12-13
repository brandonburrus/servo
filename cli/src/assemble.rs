//! Everything a session is made of, for every frontend that runs one.
//!
//! `servo run` drives one turn and exits, and a surface keeps a session open
//! while a person types: both reach the session through this assembly, so the
//! order the log, the prompt, the commands and the model are settled in is
//! written once. What differs is only where the events go afterwards, which is
//! the `forward` sink the caller hands in: the headless surface prints them and
//! a surface renders what it subscribes to.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value};

use servo_core::EventSink;
use servo_core::{
    BlobStore, ChildHost, Children, CurrentSession, Dispatcher, Emitter, FANOUT_CAPACITY, Fanout,
    Hosting, LockedDir, ModelSelector, OpenSession, Session, SessionSettings, SessionStore,
    StoreError,
};
use servo_plugin_api::{Reaped, RegisteredCommand, SessionHandle};
use servo_protocol::SessionId;

use crate::app;
use crate::args::{Fail, Resume};
use crate::child::{self, ChildSessions};
use crate::manager::NO_SESSION;
use crate::sessions;

const SERVO_VERSION: &str = env!("CARGO_PKG_VERSION");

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
    /// Whether the pass left a record it could not settle.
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
impl From<OpenError> for servo_plugin_api::Error {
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

/// Open the store, and on a resume take the lock and settle what was left running.
///
/// Nothing is read beyond `run/`: this is the part that has to happen before the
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
    let (left_behind, rewrite, unsettled, recovery) = match locked.as_ref() {
        Some(locked) => crate::run::reconcile(locked),
        None => (Vec::new(), true, false, Vec::new()),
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
            skipped.extend(bypassed.iter().map(sessions::skipped_line));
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
/// session to resume" would point at the wrong problem.
fn missing(error: StoreError) -> OpenError {
    let absent = matches!(
        &error,
        StoreError::NotFound(_) | StoreError::NotInitialized(_) | StoreError::NothingToResume(_)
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
    app::prepare(spec, None, cwd.map(Path::new))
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
    /// What the request carries besides the prompt, such as a streamed reply.
    pub(crate) params: Map<String, Value>,
    /// Where the committed events also go. The log is written either way.
    pub(crate) forward: Arc<dyn EventSink>,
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
    /// What the frontend should report about the session it just opened.
    pub(crate) warnings: Vec<String>,
    /// A command hidden behind another binary of the same name: worth knowing
    /// about, and not worth refusing.
    pub(crate) shadowed: Vec<String>,
}

/// Build the session the request describes.
///
/// Every warning is returned rather than printed: the frontend that asked owns
/// the screen, and a surface that printed here would draw over itself.
pub(crate) fn build(request: Request) -> Result<Built, Fail> {
    let Request {
        store,
        open,
        prepared,
        workspace,
        resuming,
        left_behind,
        rewrite,
        unsettled,
        params,
        forward,
    } = request;
    let mut warnings = Vec::new();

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
        Some(resumed) => prepared.child_prompt(&workspace, &hosted, resumed.base.as_deref()),
        None => prepared.prompt_for(&workspace),
    };
    warnings.extend(app::budget_warning(&prompt));

    // The log writes first and the broadcast second, so a surface that sees an
    // event is seeing one the log already has.
    let fanout = Fanout::new(
        open.append_only(),
        forward,
        FANOUT_CAPACITY,
        open.events().to_vec(),
    );
    let emitter = Emitter::new(fanout.clone());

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
    let host: Arc<dyn ChildHost> =
        ChildSessions::new(store.clone(), children.clone(), params.clone());
    // Shared with the session below, so a `/model` switch reaches the children
    // started after it rather than being inherited from startup's answer.
    let selector = ModelSelector::new(prepared.config.model_selector());
    let hosted_handle: Arc<dyn SessionHandle> = CurrentSession::handle(
        Hosting::new(open.meta().id.clone(), open.meta().depth, &workspace)
            // What this session hosts and the model it asks: every child of it
            // inherits both, and the child's filter can only narrow the first.
            .with_commands(hosted)
            .with_model(selector.clone()),
        host,
        emitter.clone(),
        children.clone(),
    );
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
    let shell = prepared.shell(Path::new(&workspace), Some(open.as_ref()), &extra_env)?;

    // The prompt is stored as well as hashed, so the one this session ran with
    // can be read back. A record pointing at a blob that was never written
    // cannot be rebuilt once the date or the directory changes, so this fails
    // before the first event is committed or any request is sent.
    store_prompt(&open, prompt.text())?;
    let provider = prepared.provider()?;

    let blobs: Arc<dyn BlobStore> = open.clone();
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

    Ok(Built {
        session,
        fanout,
        children,
        hosted: hosted_handle,
        warnings,
        shadowed,
    })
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

/// The per-plugin hook timeouts, from `plugin.<id>.hook_timeout_s`.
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
mod tests {
    use servo_core::StoreError;
    use servo_plugin_api::Error;
    use servo_protocol::SessionId;

    use super::{NO_SESSION, missing};

    fn id() -> SessionId {
        SessionId::from("20260101-120000-dead".to_owned())
    }

    #[test]
    fn a_session_the_store_does_not_have_is_an_absence() {
        let errors = [
            StoreError::NotFound(id()),
            StoreError::NotInitialized(id()),
            StoreError::NothingToResume("/work".to_owned()),
        ];
        for error in errors {
            let refused: Error = missing(error).into();
            // The spelling `refused` in the headless frontend compares against, so
            // a resume of an empty workspace is not reported as some failure.
            assert_eq!(refused.to_string(), format!("Invalid: {NO_SESSION}"));
        }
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

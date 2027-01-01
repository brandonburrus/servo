//! The policy a session and everything it started share, as the owner changes it.

use std::collections::VecDeque;
use std::fmt;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use tokio::time::Instant;

use servo_agent_plugin_sdk::{
    AutomationRun, CommittedPayload, Event, EventPayload, FileRule, GrantDecision, GrantId,
    GrantRequest, LocalPortGrants, PathGlob, PermissionMode, PermissionModeSource,
    PermissionPattern, PermissionReport, PermissionVerdict, ProjectMode, Result, ReviewedLine,
    ReviewerReport, RunTerms, SessionId, SessionLimits, SiteGrants, SiteRule,
};
use tokio::sync::watch;

use super::examine::remembered_as;
use super::harmful;
use super::history::History;
use super::inherit::{Inherited, InheritedEntry, anchored, is_relative};
use super::lineage::{Held, Lineage};
use super::policy::{Allowed, Policy};
use super::read_only;
use super::written::Written;
use crate::config::{CommandRule, PermissionsConfig};
use crate::events::Emitter;
use crate::grants::GrantsStore;
use crate::plugins::RedactionBoundary;
use crate::review::{InheritedReview, ReviewSource, Reviewing};
use crate::sealed::Sealed;
use crate::session::{Desk, Identity, Refusal, checkout_of};

/// What a review is told of a run that `automation` started.
fn started_by(automation: &AutomationRun) -> String {
    let trigger = automation.trigger.as_deref().unwrap_or("a set time");
    format!(
        "Nobody typed the task just now. An automation of the user's started this run because \
         of {trigger}, and the user approved the task when they turned the automation on."
    )
}

/// What the owner chose for a session. A log gives it back, and a session at work keeps its
/// own: both change it through the same methods, so that a resume finds what was in force.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Remembered {
    pub(super) mode: Option<PermissionMode>,
    pub(super) answers: Vec<Allowed>,
    pub(super) granted: Granted,
    /// The run that is at work and has terms for these.
    run: Option<RunHold>,
    /// What other sessions that wrote hold it to, until the owner writes.
    pub(super) written: Written,
}

/// What the owner granted the session outside its sandbox.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Granted {
    /// The ports that its jobs may listen on.
    pub(super) listen: Vec<u16>,
    /// The sites that a browser may open for it.
    pub(super) sites: Vec<String>,
}

impl Granted {
    pub(super) fn add(&mut self, request: &GrantRequest) {
        match request {
            GrantRequest::Listen { ports, .. } => {
                for port in ports {
                    add(&mut self.listen, port);
                }
            }
            GrantRequest::Site { site, .. } => add(&mut self.sites, site),
            _ => {}
        }
    }

    /// Take away one, or all without either, and add them to `gone`.
    fn forget(&mut self, port: Option<u16>, site: Option<&str>, gone: &mut Self) {
        let all = port.is_none() && site.is_none();
        for port in self
            .listen
            .extract_if(.., |each| all || Some(*each) == port)
        {
            add(&mut gone.listen, &port);
        }
        for site in self
            .sites
            .extract_if(.., |each| all || Some(each.as_str()) == site)
        {
            add(&mut gone.sites, &site);
        }
    }

    /// How many there are.
    fn count(&self) -> usize {
        self.listen.len() + self.sites.len()
    }

    /// Have `since` behind these.
    fn go_on_with(&mut self, since: Self) {
        since.listen.iter().for_each(|it| add(&mut self.listen, it));
        since.sites.iter().for_each(|it| add(&mut self.sites, it));
    }
}

fn add<T: Clone + PartialEq>(all: &mut Vec<T>, one: &T) {
    if !all.contains(one) {
        all.push(one.clone());
    }
}

/// What a run holds its session's permissions to, in a session that has its own.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RunHold {
    /// The mode it asked for, until the owner chooses one while it works.
    mode: Option<PermissionMode>,
    /// What the owner allowed before it, which counts again once it is over.
    answers: Vec<Allowed>,
    granted: Granted,
}

impl Remembered {
    /// The owner chooses a mode, which counts in the run at work too.
    fn choose(&mut self, mode: PermissionMode) {
        self.mode = Some(mode);
        if let Some(run) = &mut self.run {
            run.mode = None;
        }
    }

    /// A run begins, after any before it. One with a mode sets aside what the owner allowed.
    fn begin_run(&mut self, mode: Option<PermissionMode>) {
        self.end_run();
        self.run = mode.map(|mode| RunHold {
            mode: Some(mode),
            answers: std::mem::take(&mut self.answers),
            granted: std::mem::take(&mut self.granted),
        });
    }

    /// What was allowed before the run counts again, before what was allowed since.
    fn end_run(&mut self) {
        let Some(run) = self.run.take() else {
            return;
        };
        for answer in std::mem::replace(&mut self.answers, run.answers) {
            add(&mut self.answers, &answer);
        }
        let since = std::mem::replace(&mut self.granted, run.granted);
        self.granted.go_on_with(since);
    }

    /// The mode of the run at work, while the owner has chosen none in it.
    fn mode_of_run(&self) -> Option<PermissionMode> {
        self.run.as_ref()?.mode
    }

    /// Take away the answers whose glob `forgets` names, those given before the run at work
    /// included, so that they do not come back. Says which there were.
    fn forget(&mut self, forgets: impl Fn(&str) -> bool) -> Vec<PermissionPattern> {
        let before = self.run.as_mut().map(|run| &mut run.answers);
        let mut gone = Vec::new();
        for answers in before.into_iter().chain([&mut self.answers]) {
            for answer in answers.extract_if(.., |it| forgets(&it.pattern().pattern)) {
                add(&mut gone, &answer.pattern());
            }
        }
        gone
    }

    /// The same for what was granted: one of them, or all without either.
    fn forget_granted(&mut self, port: Option<u16>, site: Option<&str>) -> Granted {
        let mut gone = Granted::default();
        if let Some(run) = &mut self.run {
            run.granted.forget(port, site, &mut gone);
        }
        self.granted.forget(port, site, &mut gone);
        gone
    }

    /// Another session with `limits` wrote. What the owner allowed before that is gone: it was
    /// not about what a message brings.
    fn hold(&mut self, limits: SessionLimits) {
        self.forget(|_| true);
        self.forget_granted(None, None);
        self.written.add(limits);
    }

    /// Fold a log.
    ///
    /// Answers copied into a fork belong to the session they were given in, so
    /// they are left out. The mode is kept: forking a `manual` session must not
    /// loosen it.
    pub(crate) fn from_events(events: &[Event]) -> Self {
        let copied_through = crate::session::copied_through(events);
        let mut remembered = Self::default();
        let mut requests: std::collections::HashMap<GrantId, &GrantRequest> =
            std::collections::HashMap::new();
        for event in events {
            let own = event.seq().is_some_and(|seq| seq > copied_through);
            match &event.payload {
                EventPayload::PermissionModeChanged { mode } => {
                    remembered.choose(*mode);
                }
                EventPayload::RunStarted { terms } if own => {
                    remembered.begin_run(terms.permissions);
                }
                EventPayload::RunEnded { .. } if own => remembered.end_run(),
                // A fork has the message too, so it is held as well.
                EventPayload::SessionHeld { limits, .. } => remembered.hold(limits.clone()),
                EventPayload::SessionReleased { .. } => remembered.written = Written::default(),
                // They were given for other files. The mode stays.
                EventPayload::SessionMoved { .. } => {
                    remembered.forget(|_| true);
                    remembered.forget_granted(None, None);
                }
                EventPayload::GrantRequested {
                    grant_id, request, ..
                } => {
                    requests.insert(grant_id.clone(), request);
                }
                EventPayload::GrantResolved {
                    grant_id, decision, ..
                } if own && *decision == GrantDecision::Session => {
                    if let Some(request) = requests.get(grant_id) {
                        remembered.granted.add(request);
                    }
                }
                EventPayload::GrantForgotten { port, site } if own => {
                    remembered.forget_granted(*port, site.as_deref());
                }
                EventPayload::PermissionRemembered {
                    kind,
                    pattern,
                    access,
                } if own => {
                    let mut spelled = PermissionPattern::command(pattern.clone());
                    spelled.kind = *kind;
                    spelled.access = *access;
                    // One that cannot be read allows nothing.
                    if let Ok(allowed) = Allowed::read(&spelled) {
                        add(&mut remembered.answers, &allowed);
                    }
                }
                EventPayload::PermissionForgotten { pattern, .. } if own => {
                    let pattern = pattern.as_deref();
                    remembered.forget(|spelled| pattern.is_none_or(|it| it == spelled));
                }
                _ => {}
            }
        }
        remembered
    }

    pub(crate) fn mode(&self) -> Option<PermissionMode> {
        self.mode
    }
}

/// Where the owner's choices are recorded: the log of the session a surface has
/// open, whichever of its agents asked.
#[derive(Clone)]
pub(super) struct Journal {
    pub(super) emitter: Emitter,
    pub(super) identity: Identity,
    pub(super) redaction: RedactionBoundary,
}

pub(super) struct State {
    /// What the session that started this run allows it, for a nested run. It is
    /// a ceiling: nothing this run's own config, flags, or log say goes past it.
    pub(super) parent: Option<Inherited>,
    /// What the sessions above hold this one to, for an agent's session that
    /// somebody opened.
    pub(super) held: Option<Held>,
    /// The checkout of the session that the owner has open.
    here: Option<PathBuf>,
    /// When another session wrote last, in this process.
    written_at: Option<Instant>,
    /// What config asks for. A reload replaces it.
    pub(super) configured: Policy,
    /// Entries the owner added with "always", in force until the next reload
    /// reads them back from the file they were written to.
    pub(super) added: Vec<CommandRule>,
    /// What the owner chose for this session, and the run at work with terms for it.
    pub(super) chose: Remembered,
    /// A mode chosen before the session had a log to record it in.
    unrecorded: Option<PermissionMode>,
    /// What the config says of sites for a browser.
    pub(super) sites: Vec<SiteRule>,
    /// What a review is told of the run at work.
    started_by: Option<String>,
    /// Where project grants are read and written, and which project they belong to.
    pub(super) grants: Option<GrantsStore>,
    /// The servo home.
    home: Option<PathBuf>,
    pub(super) project: Option<PathBuf>,
    pub(super) journal: Option<Journal>,
    /// Where the owner answers what an agent asks.
    pub(super) desk: Option<Desk>,
    /// Whether that owner answers what a command asks, and not only what Servo does.
    takes_questions: bool,
    /// All of the above as one, once it was needed. [`Changing`] throws it away.
    policy: OnceLock<Arc<Policy>>,
    /// Where the reviewer of `auto` comes from.
    source: Option<Arc<ReviewSource>>,
    reviewer: TheReviewer,
    /// Nobody set a mode, and the reviewer that the default needs cannot be had, so the
    /// owner is asked until the config changes.
    asks_instead: bool,
}

/// How far the reviewer of `auto` has come.
#[derive(Clone, Debug, Default)]
enum TheReviewer {
    /// Nothing needed it yet.
    #[default]
    NotStarted,
    Ready(Arc<Reviewing>),
    /// Why it could not be had when `auto` last needed it.
    Failed(String),
}

/// A look at the state, through which nothing changes.
pub(super) struct Looking<'a>(MutexGuard<'a, State>);

impl Deref for Looking<'_> {
    type Target = State;

    fn deref(&self) -> &State {
        &self.0
    }
}

/// The state while something of it changes. The policy that was made of it goes with this.
pub(super) struct Changing<'a>(MutexGuard<'a, State>);

impl Deref for Changing<'_> {
    type Target = State;

    fn deref(&self) -> &State {
        &self.0
    }
}

impl DerefMut for Changing<'_> {
    fn deref_mut(&mut self) -> &mut State {
        &mut self.0
    }
}

impl Drop for Changing<'_> {
    fn drop(&mut self) {
        self.0.policy.take();
    }
}

/// What decides the commands of a session and of every session it started.
///
/// They hold the same one, so a mode the owner picks and an answer they give
/// apply to an agent that is already running from its next command.
pub struct Permissions {
    state: Sealed<Mutex<State>>,
    /// Whether a question nobody can answer ends the run.
    ends_run: AtomicBool,
    /// The first one that did, from a command inside a call that is still running.
    unanswered: Mutex<Option<Refusal>>,
    /// The checkout of the session the owner has open. An agent of it can work in
    /// another one, and its commands still reach this one.
    checkout: OnceLock<PathBuf>,
    /// Told each time the owner allows something that outlasts one line.
    allowed: watch::Sender<()>,
    /// What reviews are shown and what they flagged, for this session and its agents.
    /// An event is taken in while it is written, so nothing that writes one may hold
    /// this.
    history: Arc<Mutex<History>>,
    /// The last reviews, newest last, for the owner to look at.
    reviews: Arc<Mutex<VecDeque<ReviewedLine>>>,
}

impl fmt::Debug for Permissions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Permissions")
            .field("policy", &self.policy())
            .finish()
    }
}

impl Default for Permissions {
    fn default() -> Self {
        Self::new(&PermissionsConfig::default())
    }
}

impl Permissions {
    /// What `config` asks for, before the owner has chosen anything.
    #[must_use]
    pub fn new(config: &PermissionsConfig) -> Self {
        Self::starting(None, Policy::of(config), config.sites.clone())
    }

    /// What a nested run may do: what `parent` may, less whatever `config` asks
    /// about or refuses.
    pub fn under(parent: Inherited, config: &PermissionsConfig, workspace: &Path) -> Result<Self> {
        let parent = parent.read_from(&checkout_of(workspace, workspace));
        let configured = Policy::under(&parent, config)?;
        Ok(Self::starting(
            Some(parent),
            configured,
            config.sites.clone(),
        ))
    }

    fn starting(parent: Option<Inherited>, configured: Policy, sites: Vec<SiteRule>) -> Self {
        let mut history = History::default();
        if let Some(review) = parent.as_ref().and_then(|parent| parent.review.as_ref()) {
            history.inherit(review.said(), review.flags(), review.refused());
        }
        Self {
            history: Arc::new(Mutex::new(history)),
            reviews: Arc::default(),
            state: Sealed::new(Mutex::new(State {
                parent,
                held: None,
                here: None,
                written_at: None,
                policy: OnceLock::new(),
                configured,
                added: Vec::new(),
                chose: Remembered::default(),
                unrecorded: None,
                sites,
                started_by: None,
                grants: None,
                home: None,
                project: None,
                journal: None,
                desk: None,
                takes_questions: false,
                source: None,
                reviewer: TheReviewer::default(),
                asks_instead: false,
            })),
            ends_run: AtomicBool::new(false),
            unanswered: Mutex::new(None),
            checkout: OnceLock::new(),
            allowed: watch::Sender::new(()),
        }
    }

    /// End the run at the first question nobody can answer, in place of refusing
    /// the command and going on.
    pub fn end_run_on_ask(&self) {
        self.ends_run.store(true, Ordering::Relaxed);
    }

    /// Whether a run that asks for `mode` could have it here. What `auto` needs is got ready,
    /// which can wait for the keychain.
    pub(crate) fn check_run(&self, mode: Option<PermissionMode>) -> Result<()> {
        let now = self.policy().mode;
        if mode.is_some_and(|mode| mode.max(now) == PermissionMode::Auto) {
            self.reviewing()
                .map_err(|error| servo_agent_plugin_sdk::Error::Invalid(plain_error(&error)))?;
        }
        Ok(())
    }

    /// Hold the session to what `terms` say until [`release_run`](Self::release_run). Terms
    /// without a mode leave what the owner chose and allowed as it is.
    ///
    /// A run that does not begin here is one that the log has already, with what was allowed
    /// before it. It stays as it was.
    pub(crate) fn hold_run(&self, terms: &RunTerms, begins: bool) {
        let mut state = self.change();
        state.started_by = terms.automation.as_ref().map(started_by);
        if begins || terms.permissions.is_none() || state.chose.run.is_none() {
            state.chose.begin_run(terms.permissions);
        }
    }

    /// What a review is told of the run at work, when an automation started it.
    pub(crate) fn started_by(&self) -> Option<String> {
        self.look().started_by.clone()
    }

    /// Refuse such a question from here on, because the run is over. What the owner chose
    /// and allowed before it counts again.
    pub(crate) fn release_run(&self) {
        {
            let mut state = self.change();
            state.started_by = None;
            state.chose.end_run();
        }
        self.ends_run.store(false, Ordering::Relaxed);
        *self
            .unanswered
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    pub(crate) fn ends_run(&self) -> bool {
        self.ends_run.load(Ordering::Relaxed)
    }

    /// Hold a refusal that ends the run until the call it happened in returns.
    pub(crate) fn note_unanswered(&self, refusal: Refusal) {
        if refusal.unanswered && self.ends_run() {
            self.unanswered
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get_or_insert(refusal);
        }
    }

    /// The refusal that ends the run, if one was noted. It stays noted: a child's
    /// ends its parent's turn as well.
    pub(crate) fn unanswered(&self) -> Option<Refusal> {
        self.unanswered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(super) fn look(&self) -> Looking<'_> {
        Looking(self.state.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub(super) fn change(&self) -> Changing<'_> {
        Changing(self.state.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// The grants of the project and which it is, to read or write them. That can wait for
    /// another Servo, so nothing of the state may be held meanwhile.
    pub(super) fn project_grants(&self) -> Option<(GrantsStore, PathBuf)> {
        let state = self.look();
        state.grants.clone().zip(state.project.clone())
    }

    /// The sites that the owner allowed for the project.
    pub(super) fn project_sites(&self) -> Vec<String> {
        let grants = self.project_grants();
        grants.map_or_else(Vec::new, |(grants, root)| grants.sites(&root))
    }

    /// The ports that the owner allowed for the project.
    pub(super) fn project_ports(&self) -> Vec<u16> {
        let grants = self.project_grants();
        grants.map_or_else(Vec::new, |(grants, root)| grants.listen(&root))
    }

    /// Read and write this session's project grants in `servo_home/grants.json`,
    /// kept by the canonical `project` root.
    pub fn configure_grants(&self, servo_home: Option<&Path>, project: Option<&Path>) {
        let mut state = self.change();
        state.grants = servo_home.map(GrantsStore::at);
        state.home = servo_home.map(Path::to_path_buf);
        state.project = project.map(Path::to_path_buf);
    }

    /// The servo home, when the session has one.
    pub(crate) fn servo_home(&self) -> Option<PathBuf> {
        self.look().home.clone()
    }

    /// Whether they come from a session that a command of started this one.
    pub(crate) fn is_nested(&self) -> bool {
        self.look().parent.is_some()
    }

    /// The policy as it stands.
    pub(crate) fn policy(&self) -> Arc<Policy> {
        let state = self.look();
        Arc::clone(state.policy.get_or_init(|| Arc::new(state.as_policy())))
    }

    /// Say which checkout the session the owner has open works in.
    pub(crate) fn work_in(&self, checkout: PathBuf) {
        if self.checkout.set(checkout.clone()).is_ok() {
            self.change().here = Some(checkout);
        }
    }

    pub(crate) fn checkout(&self) -> Option<&Path> {
        self.checkout.get().map(PathBuf::as_path)
    }

    /// Record the owner's choices in this session's log from now on.
    pub(crate) fn record_in(
        &self,
        emitter: Emitter,
        identity: Identity,
        redaction: RedactionBoundary,
    ) {
        self.change().journal = Some(Journal {
            emitter,
            identity,
            redaction,
        });
    }

    /// Put the questions of the session's agents to its owner at `desk` from now on.
    pub(crate) fn ask_at(&self, desk: Desk) {
        self.change().desk = Some(desk);
    }

    /// Where the owner answers what an agent asks, when somebody is there to.
    pub(crate) fn desk(&self) -> Option<Desk> {
        self.look().desk.clone().filter(Desk::attended)
    }

    /// What writes the log of the session that the owner has open, and takes out its secrets.
    pub(crate) fn owners_log(&self) -> Option<(Emitter, RedactionBoundary)> {
        let desk = self.look().desk.clone()?;
        Some((desk.emitter, desk.redaction))
    }

    /// Have the owner at the desk answer what the commands of the session's agents ask too.
    pub(crate) fn take_questions(&self) {
        self.change().takes_questions = true;
    }

    /// Where the owner answers what a command of an agent asks, when they do.
    pub(crate) fn question_desk(&self) -> Option<Desk> {
        let state = self.look();
        state.desk.clone().filter(|_| state.takes_questions)
    }

    /// Hears of each thing the owner allows for longer than one line from now on.
    pub(crate) fn follow_answers(&self) -> watch::Receiver<()> {
        self.allowed.subscribe()
    }

    /// Whether limits of another session hold.
    pub(crate) fn is_held(&self) -> bool {
        !self.look().chose.written.is_empty()
    }

    /// Whether a session that wrote had no network, or had less of it than this one.
    pub(crate) fn is_held_offline(&self) -> bool {
        self.look().chose.written.is_offline()
    }

    /// Say in `offline` whether the commands go without a network: where a session that wrote
    /// keeps them from it, or `otherwise` does, which gets what it said before.
    ///
    /// Under the lock that the limits are taken in with, so ones that come meanwhile are not
    /// overwritten.
    pub(crate) fn settle_offline(
        &self,
        offline: &AtomicBool,
        otherwise: impl FnOnce(bool) -> bool,
    ) {
        let state = self.look();
        let otherwise = otherwise(offline.load(Ordering::SeqCst));
        let held = state.chose.written.is_offline();
        offline.store(held || otherwise, Ordering::SeqCst);
    }

    /// Whether the session can be held to `limits`. The reviewer that `auto` needs is got
    /// ready for it, which can wait for the keychain.
    pub(crate) fn check_limits(&self, limits: &SessionLimits) -> Result<()> {
        super::written::check(limits, self.checkout())?;
        self.check_run(Some(limits.mode))
    }

    /// Hold the session and its agents to the `limits` of the session `from` too, and record
    /// that.
    pub(crate) fn hold_to_sender(
        &self,
        from: SessionId,
        title: Option<String>,
        limits: SessionLimits,
    ) -> Result<()> {
        let mut state = self.change();
        let before = state.as_policy().mode;
        state.chose.hold(limits.clone());
        state.written_at = Some(Instant::now());
        state.commit(CommittedPayload::SessionHeld {
            from,
            title,
            instead_of: (limits.mode > before).then_some(before),
            limits,
        })
    }

    /// The owner wrote at `sent`, so nothing of a session that wrote before holds any more.
    /// Says whether it did.
    pub(crate) fn release_from_senders(&self, sent: Option<Instant>) -> bool {
        let mut state = self.change();
        let is_older = sent < state.written_at;
        if state.chose.written.is_empty() || is_older {
            return false;
        }
        state.chose.written = Written::default();
        let mode = state.as_policy().mode;
        // The caller stops on a log that cannot be written, whoever found out.
        let _ = state.commit(CommittedPayload::SessionReleased { mode });
        true
    }

    /// What another session is held to once this one writes to it, less what its sandbox adds.
    pub(crate) fn limits(&self, checkout: &Path) -> SessionLimits {
        let policy = self.policy();
        let checkout = self.checkout().unwrap_or(checkout);
        SessionLimits::new(policy.mode, checkout)
            .with_entries(super::written::narrowing(&policy))
            .with_read_only_commands(policy.read_only_commands)
    }

    /// Take up what the session's log says the owner chose.
    pub(crate) fn restore(&self, remembered: Remembered) {
        let mut state = self.change();
        if state.parent.is_some() {
            // Answers given in this session are not the caller's to use, and the
            // stricter mode of the two holds.
            let configured = state.configured.mode;
            state.chose.mode = remembered.mode.filter(|mode| *mode > configured);
        } else {
            state.chose = remembered;
        }
        state.unrecorded = None;
    }

    /// Hold a session that another one started, and that somebody opened, to what the
    /// sessions above it are held to: the strictest mode chosen in one of them, and the
    /// relative file entries in their checkouts. `workspace` is where this one works.
    pub fn hold_to(&self, lineage: &Lineage, workspace: &Path) -> Result<()> {
        let held = Held::of(lineage, &checkout_of(workspace, workspace));
        let mut state = self.change();
        held.check(&state.configured)?;
        state.held = Some(held);
        Ok(())
    }

    /// Take what a reloaded config asks for.
    pub fn configure(&self, config: &PermissionsConfig) {
        let mut state = self.change();
        let Ok(configured) = state.configured_by(config) else {
            return;
        };
        // An entry that cannot be kept in a checkout above leaves things as they are.
        if let Some(held) = &state.held
            && held.check(&configured).is_err()
        {
            return;
        }
        state.configured = configured;
        state.sites = config.sites.clone();
        state.added.clear();
    }

    /// The files a sandbox guards for this session, as `config` would leave them.
    #[must_use]
    pub fn file_rules(&self, config: &PermissionsConfig) -> Vec<FileRule> {
        let state = self.look();
        state
            .configured_by(config)
            .map(|policy| state.holding(policy).file_rules())
            .unwrap_or_default()
    }

    /// The files a sandbox guards for this session as it stands.
    #[must_use]
    pub fn current_file_rules(&self) -> Vec<FileRule> {
        self.policy().file_rules()
    }

    /// The files a sandbox guards for an agent that works in `workspace`. One in a
    /// checkout of its own is held to the relative entries there and in the
    /// owner's.
    pub fn agent_file_rules(&self, workspace: &Path) -> Result<Vec<FileRule>> {
        let here = checkout_of(workspace, workspace);
        let owners = self.checkout().filter(|owners| *owners != here);
        let mut rules = self.current_file_rules();
        rules.extend(self.rules_in(owners)?);
        Ok(rules)
    }

    /// The files a sandbox guards while git fills a new checkout from the one at
    /// `source`. The relative entries hold there and in the owner's, and not in the
    /// new one, whose files git has to write.
    pub fn file_rules_around_new_checkout(&self, source: &Path) -> Result<Vec<FileRule>> {
        let source = checkout_of(source, source);
        let owners = self.checkout().filter(|owners| *owners != source);
        let mut rules = self.current_file_rules();
        rules.retain(|rule| !is_relative(rule.pattern.as_str()));
        rules.extend(self.rules_in([source.as_path()].into_iter().chain(owners))?);
        Ok(rules)
    }

    /// The relative entries that ask or refuse, as entries about each of
    /// `checkouts` alone.
    fn rules_in<'a>(&self, checkouts: impl IntoIterator<Item = &'a Path>) -> Result<Vec<FileRule>> {
        let mut rules = self.current_file_rules();
        rules.retain(|rule| {
            rule.verdict != PermissionVerdict::Allow && is_relative(rule.pattern.as_str())
        });
        let mut there = Vec::new();
        for checkout in checkouts {
            for rule in &rules {
                let pattern = PathGlob::parse(&anchored(checkout, rule.pattern.as_str()))?;
                there.push(FileRule::new(pattern, rule.access, rule.verdict));
            }
        }
        Ok(there)
    }

    /// Whether anything could be refused or asked about.
    #[must_use]
    pub fn in_use(&self) -> bool {
        self.policy().in_use()
    }

    /// What a nested run is held to. Whether it may write to the project is the
    /// session's to say, not its permissions'.
    pub(crate) fn inherited(&self, checkout: &Path, caller: &SessionId) -> Inherited {
        let policy = self.policy();
        let owners = self.checkout().unwrap_or(checkout);
        let review = {
            let state = self.look();
            let parent = state.parent.as_ref();
            let parent = parent.and_then(|parent| parent.review.as_ref());
            state
                .source
                .as_ref()
                .and_then(|source| source.hand_on(parent))
        };
        let mut inherited = Inherited {
            review: review.map(|review| {
                let history = self.history();
                review.with_history(
                    &history.said(caller),
                    &history.all_flags(),
                    &history.refused(),
                )
            }),
            mode: policy.mode,
            entries: InheritedEntry::of(&policy),
            answers: policy.answers.iter().map(Allowed::pattern).collect(),
            read_only_commands: policy.read_only_commands,
            read_only: false,
            checkout: owners.to_path_buf(),
        }
        .read_from(checkout);
        inherited.checkout = checkout.to_path_buf();
        inherited
    }

    /// Take the reviewer of `auto` from `source` from now on. The next review gets it
    /// ready, or [`ready`](Self::ready) before that.
    pub fn review_with(&self, source: ReviewSource) {
        let mut state = self.change();
        state.source = Some(Arc::new(source));
        state.reviewer = TheReviewer::NotStarted;
        state.asks_instead = false;
    }

    /// Whether a session that takes `config` and the reviewer of `source` could review
    /// what it would have to. A reload asks before it changes anything.
    pub fn check_review(&self, config: &PermissionsConfig, source: &ReviewSource) -> Result<()> {
        let state = self.look();
        let mut policy = state.configured_by(config)?;
        if let Some(held) = &state.held {
            held.check(&policy)?;
        }
        policy.mode = state.chose.mode.unwrap_or(policy.mode);
        let by_default =
            state.chose.mode.is_none() && policy.mode_source == PermissionModeSource::Default;
        let mode = state.holding(policy).mode;
        // The default gives way to questions, which is no reason to refuse the config.
        if mode == PermissionMode::Auto && !by_default {
            source.start(state.parent_review())?;
        }
        Ok(())
    }

    /// Get the reviewer ready when the session is in `auto`, as one is that was resumed.
    /// After an error the session may [ask instead](Self::asks_instead).
    ///
    /// The default mode does not have a start wait for the keychain where the first message
    /// would, so the reviewer is then made ready for the first command.
    pub fn ready(&self) -> Result<()> {
        if self.policy().mode != PermissionMode::Auto {
            return Ok(());
        }
        let waits = {
            let state = self.look();
            let source = state.source.as_ref();
            state.is_in_auto_by_default()
                && source.is_some_and(|source| source.shares_a_stored_key())
        };
        if !waits {
            self.reviewing()?;
        }
        Ok(())
    }

    /// Whether the owner is asked because the reviewer of the default mode cannot be had.
    #[must_use]
    pub fn asks_instead(&self) -> bool {
        let state = self.look();
        state.asks_instead && state.is_in_auto_by_default()
    }

    /// The reviewer, or why there is none. The first call can wait for the keychain.
    pub(crate) fn reviewing(&self) -> Result<Arc<Reviewing>> {
        let (source, parent) = {
            let state = self.look();
            if let TheReviewer::Ready(reviewing) = &state.reviewer {
                return Ok(Arc::clone(reviewing));
            }
            let source = state.source.clone().ok_or_else(|| {
                servo_agent_plugin_sdk::Error::Invalid(
                    "this session has no reviewer, which the permission mode auto needs".to_owned(),
                )
            })?;
            (source, state.parent_review().cloned())
        };
        let reviewing = source.start(parent.as_ref()).map(Arc::new);
        let mut state = self.change();
        // A reload can have put another in its place.
        if state
            .source
            .as_ref()
            .is_some_and(|now| Arc::ptr_eq(now, &source))
        {
            state.reviewer = match &reviewing {
                Ok(reviewing) => TheReviewer::Ready(Arc::clone(reviewing)),
                Err(error) => TheReviewer::Failed(plain_error(error)),
            };
            if reviewing.is_err() && state.is_in_auto_by_default() {
                state.asks_instead = true;
            }
        }
        reviewing
    }

    /// Review with `reviewing`, which needs no config.
    #[cfg(test)]
    pub(crate) fn reviewed_by(&self, reviewing: Reviewing) {
        self.change().reviewer = TheReviewer::Ready(Arc::new(reviewing));
    }

    pub(crate) fn history(&self) -> MutexGuard<'_, History> {
        self.history.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Take in what `session` does from here on, after what `events` say it did. The
    /// messages of the session the owner has open are the `owners`.
    pub(crate) fn follow(
        &self,
        session: &SessionId,
        emitter: &Emitter,
        events: &[Event],
        owners: bool,
    ) {
        // Nobody types the task of a run that a command started.
        if owners && self.look().parent.is_none() {
            self.history().belongs_to(session.clone());
        }
        self.history().replay(session, events);
        if owners {
            for event in events {
                let at = event.stamp.as_ref();
                let at = at.and_then(|stamp| crate::clock::millis_of(&stamp.ts));
                keep_review(&self.reviews, &event.payload, at);
            }
        }
        let (history, reviews) = (Arc::clone(&self.history), Arc::clone(&self.reviews));
        let session = session.clone();
        emitter.follow(Arc::new(move |payload| {
            keep_review(&reviews, payload, Some(crate::clock::now_ms()));
            history
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .follow(&session, payload);
        }));
    }

    /// Choose the mode for this session, and record it. `Error::Invalid` says that the
    /// mode cannot be had, which for `auto` is why its reviewer cannot start.
    pub fn choose(&self, mode: PermissionMode) -> Result<()> {
        self.look().refuse_looser_than_held(mode)?;
        if mode == PermissionMode::Auto {
            self.reviewing()
                .map_err(|error| servo_agent_plugin_sdk::Error::Invalid(plain_error(&error)))?;
        }
        let mut state = self.change();
        if state.chose.mode == Some(mode) && state.chose.mode_of_run().is_none() {
            return Ok(());
        }
        if state.parent.is_some() {
            state.refuse_looser(mode)?;
        }
        state.chose.choose(mode);
        state.unrecorded = Some(mode);
        state.record_mode()
    }

    /// Choose a mode for a run a command started, which can only tighten what it is
    /// in: its caller's mode, a project's, or the one its own log holds.
    pub fn choose_stricter(&self, mode: PermissionMode) -> Result<()> {
        self.look().refuse_looser(mode)?;
        self.choose(mode)
    }

    /// Record a mode that was chosen before the session had a log.
    pub(crate) fn settle(&self) {
        // The caller stops on a log that cannot be written, whoever found out.
        let _ = self.change().record_mode();
    }

    /// Keep `patterns` for the rest of the session, and record them.
    pub(crate) fn remember(&self, patterns: &[PermissionPattern]) -> Result<()> {
        if patterns.is_empty() {
            return Ok(());
        }
        // One that cannot be read keeps none of them.
        let allowed: Vec<Allowed> = patterns.iter().map(Allowed::read).collect::<Result<_>>()?;
        let mut state = self.change();
        for (pattern, allowed) in patterns.iter().zip(&allowed) {
            if state.chose.answers.contains(allowed) {
                continue;
            }
            state.commit(CommittedPayload::PermissionRemembered {
                kind: pattern.kind,
                pattern: state.redacted(&pattern.pattern),
                access: pattern.access,
            })?;
            add(&mut state.chose.answers, allowed);
        }
        drop(state);
        self.allowed.send_replace(());
        Ok(())
    }

    /// Allow what the owner has just written to config, without a reload.
    pub(crate) fn add_entries(&self, patterns: &[PermissionPattern]) -> Result<()> {
        let allowed: Vec<Allowed> = patterns.iter().map(Allowed::read).collect::<Result<_>>()?;
        let commands = allowed.into_iter().filter_map(|allowed| match allowed {
            Allowed::Command(glob) => Some(CommandRule {
                glob,
                verdict: PermissionVerdict::Allow,
                source: None,
                from_project: false,
            }),
            Allowed::File(..) => None,
        });
        self.change().added.extend(commands);
        self.allowed.send_replace(());
        Ok(())
    }

    /// Take back the answers spelled `pattern`, or a port or a site that is granted, or all
    /// that holds for the session. Says how many there were. It may wait for another Servo.
    pub(crate) fn forget(&self, pattern: Option<&str>) -> Result<usize> {
        let Some(pattern) = pattern else {
            let mut state = self.change();
            let granted = state.chose.forget_granted(None, None).count();
            if granted > 0 {
                state.commit(CommittedPayload::GrantForgotten {
                    port: None,
                    site: None,
                })?;
            }
            let answers = state.chose.forget(|_| true).len();
            if answers > 0 {
                state.commit(CommittedPayload::PermissionForgotten {
                    kind: None,
                    pattern: None,
                    access: None,
                })?;
            }
            return Ok(granted + answers);
        };
        let named = pattern.trim();
        if let Ok(port) = named.parse::<u16>() {
            let mut is_known = self.forget_granted(Some(port), None)?;
            if let Some((grants, root)) = self.project_grants()
                && grants.listen(&root).contains(&port)
            {
                let forgotten = grants.forget_listen(&root, Some(port));
                forgotten.map_err(servo_agent_plugin_sdk::Error::Other)?;
                is_known = true;
            }
            if is_known {
                return Ok(1);
            }
        }
        let mut is_known = self.forget_granted(None, Some(named))?;
        if let Some((grants, root)) = self.project_grants()
            && grants.sites(&root).iter().any(|site| site == named)
        {
            let forgotten = grants.forget_site(&root, named);
            forgotten.map_err(servo_agent_plugin_sdk::Error::Other)?;
            is_known = true;
        }
        if is_known {
            return Ok(1);
        }
        let wanted = pattern.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut state = self.change();
        let gone = state
            .chose
            .forget(|spelled| spelled == wanted || spelled == pattern);
        for pattern in &gone {
            state.commit(CommittedPayload::PermissionForgotten {
                kind: Some(pattern.kind),
                pattern: Some(state.redacted(&pattern.pattern)),
                access: pattern.access,
            })?;
        }
        Ok(gone.len())
    }

    /// Take back one port or site that was granted for the session, and say whether it was.
    fn forget_granted(&self, port: Option<u16>, site: Option<&str>) -> Result<bool> {
        let mut state = self.change();
        if state.chose.forget_granted(port, site).count() == 0 {
            return Ok(false);
        }
        state.commit(CommittedPayload::GrantForgotten {
            port,
            site: site.map(str::to_owned),
        })?;
        Ok(true)
    }

    /// What the owner is shown. `files_enforced` says whether a sandbox holds the
    /// file rules while a command runs.
    pub(crate) fn report(&self, files_enforced: bool) -> PermissionReport {
        let policy = self.policy();
        let mut report = PermissionReport::default();
        report.mode = policy.mode;
        report.mode_source = policy.mode_source.clone();
        report.project_mode = policy
            .project_mode
            .as_ref()
            .filter(|(mode, _)| *mode != policy.mode)
            .map(|(mode, file)| ProjectMode::new(*mode, file));
        report.entries = policy.entries();
        report.answers = policy.answers.iter().map(Allowed::pattern).collect();
        if policy.read_only_commands {
            report.read_only_commands = read_only::names();
        }
        report.always_refused = harmful::listed();
        report.files_enforced = files_enforced;
        report.reviewer = self.reviewer_report();
        let (ports, sites) = (self.project_ports(), self.project_sites());
        let state = self.look();
        report.local_ports = LocalPortGrants::new(state.chose.granted.listen.clone(), ports);
        report.sites = SiteGrants::new(
            state.chose.granted.sites.clone(),
            sites,
            state.sites.clone(),
        );
        report
    }
}

/// How many reviews are kept to be looked at.
const REVIEWS_KEPT: usize = 20;

fn keep_review(reviews: &Mutex<VecDeque<ReviewedLine>>, payload: &EventPayload, at: Option<u64>) {
    let EventPayload::PermissionReviewed {
        line,
        answers,
        result,
        reason,
        error,
        ..
    } = payload
    else {
        return;
    };
    let mut reviews = reviews.lock().unwrap_or_else(PoisonError::into_inner);
    if reviews.len() == REVIEWS_KEPT {
        reviews.pop_front();
    }
    let reason = reason.clone().or_else(|| error.clone());
    let review = ReviewedLine::new(line, *result, reason, answers.clone()).with_at_unix_ms(at);
    reviews.push_back(review);
}

impl Permissions {
    /// The reviewer as the owner is shown it. It is not started for this, which could
    /// wait for the keychain.
    fn reviewer_report(&self) -> Option<ReviewerReport> {
        let (source, parent, problem) = {
            let state = self.look();
            let problem = match &state.reviewer {
                TheReviewer::Failed(problem) => Some(problem.clone()),
                _ => None,
            };
            (
                state.source.clone()?,
                state.parent_review().cloned(),
                problem,
            )
        };
        let mut report = source.describe(parent.as_ref())?;
        report.problem = problem.or(report.problem);
        let reviews = self.reviews.lock().unwrap_or_else(PoisonError::into_inner);
        let reviews: Vec<ReviewedLine> = reviews.iter().cloned().collect();
        let suggesting = reviews.into_iter().map(|review| {
            let kinds = remembered_as(&review.line).kinds;
            review.with_suggested(<[String; 1]>::try_from(kinds).ok().map(|[one]| one))
        });
        report.reviews = suggesting.collect();
        Some(report)
    }
}

/// An error without the prefix its kind prints.
pub(crate) fn plain_error(error: &servo_agent_plugin_sdk::Error) -> String {
    match error {
        servo_agent_plugin_sdk::Error::Invalid(problem) => problem.clone(),
        other => other.to_string(),
    }
}

impl State {
    fn parent_review(&self) -> Option<&InheritedReview> {
        self.parent.as_ref()?.review.as_ref()
    }

    fn refuse_looser(&self, mode: PermissionMode) -> Result<()> {
        let current = self.as_policy().mode;
        if mode >= current {
            return Ok(());
        }
        Err(servo_agent_plugin_sdk::Error::Invalid(format!(
            "this session is in {}, and a run started from another session cannot make it looser",
            current.as_str()
        )))
    }

    fn refuse_looser_than_held(&self, mode: PermissionMode) -> Result<()> {
        match self.held.as_ref().and_then(Held::mode) {
            Some(held) if mode < held => Err(servo_agent_plugin_sdk::Error::Invalid(format!(
                "the session that started this one is in {}, and this one cannot be looser",
                held.as_str()
            ))),
            _ => match self.chose.written.mode() {
                Some(theirs) if mode < theirs => {
                    Err(servo_agent_plugin_sdk::Error::Invalid(format!(
                        "a session in {} wrote to this one, which cannot be looser until you send a \
                     message",
                        theirs.as_str()
                    )))
                }
                _ => Ok(()),
            },
        }
    }

    /// `policy` with what the sessions above hold this one to.
    fn holding(&self, mut policy: Policy) -> Policy {
        if let Some(held) = &self.held {
            held.apply(&mut policy);
        }
        self.chose.written.apply(&mut policy, self.here.as_deref());
        policy
    }

    fn configured_by(&self, config: &PermissionsConfig) -> Result<Policy> {
        match &self.parent {
            Some(parent) => Policy::under(parent, config),
            None => Ok(Policy::of(config)),
        }
    }

    /// Whether the config leaves the session in `auto` without saying so.
    fn is_in_auto_by_default(&self) -> bool {
        self.chose.mode.is_none()
            && self.configured.mode == PermissionMode::Auto
            && self.configured.mode_source == PermissionModeSource::Default
    }

    /// All of it as one policy.
    fn as_policy(&self) -> Policy {
        let mut policy = self.configured.clone();
        if let Some(mode) = self.chose.mode {
            policy.mode = mode;
            policy.mode_source = PermissionModeSource::Session;
        } else if self.asks_instead && self.is_in_auto_by_default() {
            policy.mode = PermissionMode::Manual;
        }
        if let Some(mode) = self.chose.mode_of_run()
            && mode > policy.mode
        {
            policy.mode = mode;
            policy.mode_source = PermissionModeSource::Session;
        }
        policy.commands.extend(self.added.iter().cloned());
        policy.answers.extend(self.chose.answers.iter().cloned());
        self.holding(policy)
    }

    pub(super) fn redacted(&self, text: &str) -> String {
        self.journal.as_ref().map_or_else(
            || text.to_owned(),
            |journal| journal.redaction.redact_text(text),
        )
    }

    fn record_mode(&mut self) -> Result<()> {
        let Some(mode) = self.unrecorded else {
            return Ok(());
        };
        // A record must not land ahead of the one that names the session, so a
        // mode chosen before the first message waits for it.
        if !self
            .journal
            .as_ref()
            .is_some_and(|journal| journal.identity.written())
        {
            return Ok(());
        }
        self.unrecorded = None;
        self.commit(CommittedPayload::PermissionModeChanged { mode })
    }

    pub(super) fn commit(&self, payload: CommittedPayload) -> Result<()> {
        let Some(journal) = &self.journal else {
            return Ok(());
        };
        journal.emitter.commit(payload);
        match journal.emitter.failure() {
            Some(error) => Err(servo_agent_plugin_sdk::Error::Other(format!(
                "the session log could not be written: {error}"
            ))),
            None => Ok(()),
        }
    }
}

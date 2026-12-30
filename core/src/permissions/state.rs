//! The policy a session and everything it started share, as the owner changes it.

use std::collections::VecDeque;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use servo_agent_sdk::{
    AutomationRun, CommittedPayload, Event, EventPayload, FileRule, GrantDecision, GrantId,
    GrantRequest, LocalPortGrants, PathGlob, PermissionMode, PermissionModeSource,
    PermissionPattern, PermissionReport, PermissionVerdict, ProjectMode, Result, ReviewedLine,
    ReviewerReport, RunTerms, SessionId, SiteGrants, SiteRule,
};
use tokio::sync::watch;

use super::examine::remembered_as;
use super::harmful;
use super::history::History;
use super::inherit::{Inherited, InheritedEntry, anchored, is_relative};
use super::lineage::{Held, Lineage};
use super::policy::{Allowed, Policy};
use super::read_only;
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

/// What a log says the owner chose for the session it belongs to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Remembered {
    mode: Option<PermissionMode>,
    pub(super) answers: Vec<Allowed>,
    pub(super) granted: Granted,
    /// The run that is at work and has terms for these.
    run: Option<RunHold>,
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

    /// Without either it forgets all.
    fn forget(&mut self, port: Option<u16>, site: Option<&str>) {
        match (port, site) {
            (None, None) => *self = Self::default(),
            _ => {
                self.listen.retain(|each| Some(*each) != port);
                self.sites.retain(|each| Some(each.as_str()) != site);
            }
        }
    }

    /// How many there are.
    fn count(&self) -> usize {
        self.listen.len() + self.sites.len()
    }

    fn keep(&mut self, port: impl Fn(&u16) -> bool, site: impl Fn(&String) -> bool) {
        self.listen.retain(port);
        self.sites.retain(site);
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
pub(super) struct RunHold {
    /// The mode it asked for, until the owner chooses one while it works.
    mode: Option<PermissionMode>,
    /// What the owner allowed before it, which counts again once it is over.
    answers: Vec<Allowed>,
    granted: Granted,
}

impl RunHold {
    /// Set aside what the owner had allowed.
    fn over(mode: PermissionMode, answers: &mut Vec<Allowed>, granted: &mut Granted) -> Self {
        Self {
            mode: Some(mode),
            answers: std::mem::take(answers),
            granted: std::mem::take(granted),
        }
    }

    /// Give it back, before what they allowed since.
    fn give_back(self, answers: &mut Vec<Allowed>, granted: &mut Granted) {
        let since = std::mem::replace(answers, self.answers);
        for answer in since {
            if !answers.contains(&answer) {
                answers.push(answer);
            }
        }
        let since = std::mem::replace(granted, self.granted);
        granted.go_on_with(since);
    }
}

impl Remembered {
    fn end_run(&mut self) {
        if let Some(run) = self.run.take() {
            run.give_back(&mut self.answers, &mut self.granted);
        }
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
                    remembered.mode = Some(*mode);
                    if let Some(run) = &mut remembered.run {
                        run.mode = None;
                    }
                }
                EventPayload::RunStarted { terms } if own => {
                    remembered.end_run();
                    remembered.run = terms.permissions.map(|mode| {
                        RunHold::over(mode, &mut remembered.answers, &mut remembered.granted)
                    });
                }
                EventPayload::RunEnded { .. } if own => remembered.end_run(),
                // They were given for other files. The mode stays.
                EventPayload::SessionMoved { .. } => {
                    remembered.answers.clear();
                    remembered.granted = Granted::default();
                    if let Some(run) = &mut remembered.run {
                        run.answers.clear();
                        run.granted = Granted::default();
                    }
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
                    remembered.granted.forget(*port, site.as_deref());
                    if let Some(run) = &mut remembered.run {
                        run.granted.forget(*port, site.as_deref());
                    }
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
                    if let Ok(allowed) = Allowed::read(&spelled)
                        && !remembered.answers.contains(&allowed)
                    {
                        remembered.answers.push(allowed);
                    }
                }
                EventPayload::PermissionForgotten { pattern, .. } if own => {
                    let before = remembered.run.as_mut().map(|run| &mut run.answers);
                    for answers in [Some(&mut remembered.answers), before]
                        .into_iter()
                        .flatten()
                    {
                        match pattern {
                            None => answers.clear(),
                            Some(pattern) => {
                                answers.retain(|answer| answer.pattern().pattern != *pattern);
                            }
                        }
                    }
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
    /// What config asks for. A reload replaces it.
    pub(super) configured: Policy,
    /// Entries the owner added with "always", in force until the next reload
    /// reads them back from the file they were written to.
    pub(super) added: Vec<CommandRule>,
    pub(super) chosen: Option<PermissionMode>,
    /// The mode was chosen before the session had a log to record it in.
    pub(super) unrecorded: bool,
    pub(super) answers: Vec<Allowed>,
    /// Ports the owner allowed for this session.
    pub(super) granted: Granted,
    /// What the config says of sites for a browser.
    pub(super) sites: Vec<SiteRule>,
    /// The run at work that has terms for the three above.
    run: Option<RunHold>,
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
    /// All of the above as one, rebuilt when any of it changes.
    policy: Arc<Policy>,
    /// Where the reviewer of `auto` comes from.
    source: Option<Arc<ReviewSource>>,
    /// The reviewer, once `auto` needed one.
    reviewing: Option<Arc<Reviewing>>,
    /// Why it could not be had when `auto` last needed it.
    problem: Option<String>,
    /// Nobody set a mode, and the reviewer that the default needs cannot be had, so the
    /// owner is asked until the config changes.
    asks_instead: bool,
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
                policy: Arc::new(configured.clone()),
                configured,
                added: Vec::new(),
                chosen: None,
                unrecorded: false,
                answers: Vec::new(),
                granted: Granted::default(),
                sites,
                run: None,
                started_by: None,
                grants: None,
                home: None,
                project: None,
                journal: None,
                desk: None,
                takes_questions: false,
                source: None,
                reviewing: None,
                problem: None,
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
                .map_err(|error| servo_agent_sdk::Error::Invalid(plain_error(&error)))?;
        }
        Ok(())
    }

    /// Hold the session to what `terms` say until [`release_run`](Self::release_run). Terms
    /// without a mode leave what the owner chose and allowed as it is.
    ///
    /// A run that the log has already, with what was allowed before it, stays as it was.
    pub(crate) fn hold_run(&self, terms: &RunTerms) {
        let mut state = self.state();
        state.started_by = terms.automation.as_ref().map(started_by);
        match terms.permissions {
            Some(_) if state.run.is_some() => return,
            Some(mode) => {
                let held = &mut *state;
                held.run = Some(RunHold::over(mode, &mut held.answers, &mut held.granted));
            }
            None => state.end_run(),
        }
        state.rebuild();
    }

    /// What a review is told of the run at work, when an automation started it.
    pub(crate) fn started_by(&self) -> Option<String> {
        self.state().started_by.clone()
    }

    /// Refuse such a question from here on, because the run is over. What the owner chose
    /// and allowed before it counts again.
    pub(crate) fn release_run(&self) {
        {
            let mut state = self.state();
            state.started_by = None;
            state.end_run();
            state.rebuild();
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

    pub(super) fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Read and write this session's project grants in `servo_home/grants.json`,
    /// kept by the canonical `project` root.
    pub fn configure_grants(&self, servo_home: Option<&Path>, project: Option<&Path>) {
        let mut state = self.state();
        state.grants = servo_home.map(GrantsStore::at);
        state.home = servo_home.map(Path::to_path_buf);
        state.project = project.map(Path::to_path_buf);
    }

    /// The servo home, when the session has one.
    pub(crate) fn servo_home(&self) -> Option<PathBuf> {
        self.state().home.clone()
    }

    /// Whether they come from a session that a command of started this one.
    pub(crate) fn is_nested(&self) -> bool {
        self.state().parent.is_some()
    }

    /// The policy as it stands.
    pub(crate) fn policy(&self) -> Arc<Policy> {
        Arc::clone(&self.state().policy)
    }

    /// Say which checkout the session the owner has open works in.
    pub(crate) fn work_in(&self, checkout: PathBuf) {
        let _ = self.checkout.set(checkout);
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
        self.state().journal = Some(Journal {
            emitter,
            identity,
            redaction,
        });
    }

    /// Put the questions of the session's agents to its owner at `desk` from now on.
    pub(crate) fn ask_at(&self, desk: Desk) {
        self.state().desk = Some(desk);
    }

    /// Where the owner answers what an agent asks, when somebody is there to.
    pub(crate) fn desk(&self) -> Option<Desk> {
        self.state().desk.clone().filter(Desk::attended)
    }

    /// What writes the log of the session that the owner has open, and takes out its secrets.
    pub(crate) fn owners_log(&self) -> Option<(Emitter, RedactionBoundary)> {
        let desk = self.state().desk.clone()?;
        Some((desk.emitter, desk.redaction))
    }

    /// Have the owner at the desk answer what the commands of the session's agents ask too.
    pub(crate) fn take_questions(&self) {
        self.state().takes_questions = true;
    }

    /// Where the owner answers what a command of an agent asks, when they do.
    pub(crate) fn question_desk(&self) -> Option<Desk> {
        let state = self.state();
        state.desk.clone().filter(|_| state.takes_questions)
    }

    /// Hears of each thing the owner allows for longer than one line from now on.
    pub(crate) fn follow_answers(&self) -> watch::Receiver<()> {
        self.allowed.subscribe()
    }

    /// Take up what the session's log says the owner chose.
    pub(crate) fn restore(&self, remembered: Remembered) {
        let mut state = self.state();
        if state.parent.is_some() {
            // Answers given in this session are not the caller's to use, and the
            // stricter mode of the two holds.
            state.chosen = remembered.mode.filter(|mode| *mode > state.configured.mode);
        } else {
            state.chosen = remembered.mode;
            state.answers = remembered.answers;
            state.granted = remembered.granted;
            state.run = remembered.run;
        }
        state.rebuild();
    }

    /// Hold a session that another one started, and that somebody opened, to what the
    /// sessions above it are held to: the strictest mode chosen in one of them, and the
    /// relative file entries in their checkouts. `workspace` is where this one works.
    pub fn hold_to(&self, lineage: &Lineage, workspace: &Path) -> Result<()> {
        let held = Held::of(lineage, &checkout_of(workspace, workspace));
        let mut state = self.state();
        held.check(&state.configured)?;
        state.held = Some(held);
        state.rebuild();
        Ok(())
    }

    /// Take what a reloaded config asks for.
    pub fn configure(&self, config: &PermissionsConfig) {
        let mut state = self.state();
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
        state.rebuild();
    }

    /// The files a sandbox guards for this session, as `config` would leave them.
    #[must_use]
    pub fn file_rules(&self, config: &PermissionsConfig) -> Vec<FileRule> {
        let state = self.state();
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
            let state = self.state();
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
            entries: policy
                .entries()
                .into_iter()
                .enumerate()
                .map(|(at, entry)| InheritedEntry {
                    // The commands come first, in the order they have there.
                    from_project: policy
                        .commands
                        .get(at)
                        .is_some_and(|rule| rule.from_project),
                    pattern: entry.pattern,
                    verdict: entry.verdict,
                    source: entry.source,
                })
                .collect(),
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
        let mut state = self.state();
        state.source = Some(Arc::new(source));
        state.reviewing = None;
        state.problem = None;
        state.asks_instead = false;
        state.rebuild();
    }

    /// Whether a session that takes `config` and the reviewer of `source` could review
    /// what it would have to. A reload asks before it changes anything.
    pub fn check_review(&self, config: &PermissionsConfig, source: &ReviewSource) -> Result<()> {
        let state = self.state();
        let mut policy = state.configured_by(config)?;
        if let Some(held) = &state.held {
            held.check(&policy)?;
        }
        policy.mode = state.chosen.unwrap_or(policy.mode);
        let by_default =
            state.chosen.is_none() && policy.mode_source == PermissionModeSource::Default;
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
            let state = self.state();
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
        let state = self.state();
        state.asks_instead && state.is_in_auto_by_default()
    }

    /// The reviewer, or why there is none. The first call can wait for the keychain.
    pub(crate) fn reviewing(&self) -> Result<Arc<Reviewing>> {
        let (source, parent) = {
            let state = self.state();
            if let Some(reviewing) = &state.reviewing {
                return Ok(Arc::clone(reviewing));
            }
            let source = state.source.clone().ok_or_else(|| {
                servo_agent_sdk::Error::Invalid(
                    "this session has no reviewer, which the permission mode auto needs".to_owned(),
                )
            })?;
            (source, state.parent_review().cloned())
        };
        let reviewing = source.start(parent.as_ref()).map(Arc::new);
        let mut state = self.state();
        // A reload can have put another in its place.
        if state
            .source
            .as_ref()
            .is_some_and(|now| Arc::ptr_eq(now, &source))
        {
            state.reviewing = reviewing.as_ref().ok().cloned();
            state.problem = reviewing.as_ref().err().map(plain_error);
            if reviewing.is_err() && state.is_in_auto_by_default() {
                state.asks_instead = true;
                state.rebuild();
            }
        }
        reviewing
    }

    /// Review with `reviewing`, which needs no config.
    #[cfg(test)]
    pub(crate) fn reviewed_by(&self, reviewing: Reviewing) {
        self.state().reviewing = Some(Arc::new(reviewing));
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
        if owners && self.state().parent.is_none() {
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
        self.state().refuse_looser_than_held(mode)?;
        if mode == PermissionMode::Auto {
            self.reviewing()
                .map_err(|error| servo_agent_sdk::Error::Invalid(plain_error(&error)))?;
        }
        let mut state = self.state();
        let of_run = state.run.as_mut().and_then(|run| run.mode.take()).is_some();
        if state.chosen == Some(mode) && !of_run {
            return Ok(());
        }
        if state.parent.is_some() {
            state.refuse_looser(mode)?;
        }
        state.chosen = Some(mode);
        state.unrecorded = true;
        state.rebuild();
        state.record_mode()
    }

    /// Choose a mode for a run a command started, which can only tighten what it is
    /// in: its caller's mode, a project's, or the one its own log holds.
    pub fn choose_stricter(&self, mode: PermissionMode) -> Result<()> {
        self.state().refuse_looser(mode)?;
        self.choose(mode)
    }

    /// Record a mode that was chosen before the session had a log.
    pub(crate) fn settle(&self) {
        // The caller stops on a log that cannot be written, whoever found out.
        let _ = self.state().record_mode();
    }

    /// Keep `patterns` for the rest of the session, and record them.
    pub(crate) fn remember(&self, patterns: &[PermissionPattern]) -> Result<()> {
        if patterns.is_empty() {
            return Ok(());
        }
        let mut state = self.state();
        for pattern in patterns {
            let allowed = Allowed::read(pattern)?;
            if state.answers.contains(&allowed) {
                continue;
            }
            state.answers.push(allowed);
            state.commit(CommittedPayload::PermissionRemembered {
                kind: pattern.kind,
                pattern: state.redacted(&pattern.pattern),
                access: pattern.access,
            })?;
        }
        state.rebuild();
        drop(state);
        self.allowed.send_replace(());
        Ok(())
    }

    /// Allow what the owner has just written to config, without a reload.
    pub(crate) fn add_entries(&self, patterns: &[PermissionPattern]) -> Result<()> {
        let mut state = self.state();
        for pattern in patterns {
            let Allowed::Command(glob) = Allowed::read(pattern)? else {
                continue;
            };
            state.added.push(CommandRule {
                glob,
                verdict: PermissionVerdict::Allow,
                source: None,
                from_project: false,
            });
        }
        state.rebuild();
        drop(state);
        self.allowed.send_replace(());
        Ok(())
    }

    /// Take back the answers spelled `pattern`, or all of them. Says how many
    /// there were.
    pub(crate) fn forget(&self, pattern: Option<&str>) -> Result<usize> {
        self.forget_with_ports(pattern)
    }

    /// Take back a permission answer or a local port grant.
    fn forget_with_ports(&self, pattern: Option<&str>) -> Result<usize> {
        let mut state = self.state();
        // Also what was allowed before the run at work, so that it does not come back.
        let run = state.run.clone();
        state.end_run();
        let forgotten = Self::forget_in(&mut state, pattern);
        if let Some(run) = run {
            state.set_aside(run);
        }
        state.rebuild();
        forgotten
    }

    fn forget_in(state: &mut State, pattern: Option<&str>) -> Result<usize> {
        let port = pattern.and_then(|pattern| pattern.trim().parse::<u16>().ok());
        if let Some(port) = port {
            let mut changed = false;
            if state.granted.listen.contains(&port) {
                state.granted.forget(Some(port), None);
                state.commit(CommittedPayload::GrantForgotten {
                    port: Some(port),
                    site: None,
                })?;
                changed = true;
            }
            if let Some(grants) = state.grants.clone()
                && let Some(root) = state.project.clone()
                && grants.listen(&root).contains(&port)
            {
                grants
                    .forget_listen(&root, Some(port))
                    .map_err(servo_agent_sdk::Error::Other)?;
                changed = true;
            }
            if changed {
                return Ok(1);
            }
        }
        if let Some(site) = pattern.map(str::trim)
            && state.forget_site(site)?
        {
            return Ok(1);
        }
        let mut granted_gone = 0;
        if pattern.is_none() && state.granted.count() > 0 {
            granted_gone = state.granted.count();
            state.granted = Granted::default();
            state.commit(CommittedPayload::GrantForgotten {
                port: None,
                site: None,
            })?;
        }
        let before = state.answers.len();
        let gone: Vec<PermissionPattern> = match pattern {
            None => std::mem::take(&mut state.answers)
                .iter()
                .map(Allowed::pattern)
                .collect(),
            Some(pattern) => {
                let wanted = pattern.split_whitespace().collect::<Vec<_>>().join(" ");
                let (gone, kept) = std::mem::take(&mut state.answers)
                    .into_iter()
                    .partition::<Vec<_>, _>(|answer| {
                        let spelled = answer.pattern().pattern;
                        spelled == wanted || spelled == pattern
                    });
                state.answers = kept;
                gone.iter().map(Allowed::pattern).collect()
            }
        };
        if gone.is_empty() {
            if granted_gone > 0 {
                state.rebuild();
            }
            return Ok(granted_gone);
        }
        state.rebuild();
        if pattern.is_none() {
            state.commit(CommittedPayload::PermissionForgotten {
                kind: None,
                pattern: None,
                access: None,
            })?;
        } else {
            for pattern in &gone {
                state.commit(CommittedPayload::PermissionForgotten {
                    kind: Some(pattern.kind),
                    pattern: Some(state.redacted(&pattern.pattern)),
                    access: pattern.access,
                })?;
            }
        }
        Ok(granted_gone + before - state.answers.len())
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
        let state = self.state();
        let project = state
            .grants
            .as_ref()
            .zip(state.project.as_deref())
            .map_or_else(Vec::new, |(grants, root)| grants.listen(root));
        report.local_ports = LocalPortGrants::new(state.granted.listen.clone(), project);
        report.sites = SiteGrants::new(
            state.granted.sites.clone(),
            state.project_sites(),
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
    let suggested = match remembered_as(line).1.as_slice() {
        [one] => Some(one.clone()),
        _ => None,
    };
    let mut reviews = reviews.lock().unwrap_or_else(PoisonError::into_inner);
    if reviews.len() == REVIEWS_KEPT {
        reviews.pop_front();
    }
    let reason = reason.clone().or_else(|| error.clone());
    let review = ReviewedLine::new(line, *result, reason, answers.clone())
        .with_at_unix_ms(at)
        .with_suggested(suggested);
    reviews.push_back(review);
}

impl Permissions {
    /// The reviewer as the owner is shown it. It is not started for this, which could
    /// wait for the keychain.
    fn reviewer_report(&self) -> Option<ReviewerReport> {
        let (source, parent, problem) = {
            let state = self.state();
            (
                state.source.clone()?,
                state.parent_review().cloned(),
                state.problem.clone(),
            )
        };
        let mut report = source.describe(parent.as_ref())?;
        report.problem = problem.or(report.problem);
        report.reviews = self
            .reviews
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .cloned()
            .collect();
        Some(report)
    }
}

/// An error without the prefix its kind prints.
pub(crate) fn plain_error(error: &servo_agent_sdk::Error) -> String {
    match error {
        servo_agent_sdk::Error::Invalid(problem) => problem.clone(),
        other => other.to_string(),
    }
}

impl State {
    /// The sites that the owner allowed for the project.
    pub(super) fn project_sites(&self) -> Vec<String> {
        let grants = self.grants.as_ref().zip(self.project.as_deref());
        grants.map_or_else(Vec::new, |(grants, root)| grants.sites(root))
    }

    /// Take back what the owner said of `site`, and say whether there was anything.
    fn forget_site(&mut self, site: &str) -> Result<bool> {
        let mut is_changed = false;
        if self.granted.sites.iter().any(|each| each == site) {
            self.granted.forget(None, Some(site));
            self.commit(CommittedPayload::GrantForgotten {
                port: None,
                site: Some(site.to_owned()),
            })?;
            is_changed = true;
        }
        if self.project_sites().iter().any(|each| each == site)
            && let Some((grants, root)) = self.grants.as_ref().zip(self.project.as_deref())
        {
            let forgotten = grants.forget_site(root, site);
            forgotten.map_err(servo_agent_sdk::Error::Other)?;
            is_changed = true;
        }
        Ok(is_changed)
    }

    fn parent_review(&self) -> Option<&InheritedReview> {
        self.parent.as_ref()?.review.as_ref()
    }

    fn refuse_looser(&self, mode: PermissionMode) -> Result<()> {
        let current = self.policy.mode;
        if mode >= current {
            return Ok(());
        }
        Err(servo_agent_sdk::Error::Invalid(format!(
            "this session is in {}, and a run started from another session cannot make it looser",
            current.as_str()
        )))
    }

    fn refuse_looser_than_held(&self, mode: PermissionMode) -> Result<()> {
        match self.held.as_ref().and_then(Held::mode) {
            Some(held) if mode < held => Err(servo_agent_sdk::Error::Invalid(format!(
                "the session that started this one is in {}, and this one cannot be looser",
                held.as_str()
            ))),
            _ => Ok(()),
        }
    }

    /// `policy` with what the sessions above hold this one to.
    fn holding(&self, mut policy: Policy) -> Policy {
        if let Some(held) = &self.held {
            held.apply(&mut policy);
        }
        policy
    }

    fn configured_by(&self, config: &PermissionsConfig) -> Result<Policy> {
        match &self.parent {
            Some(parent) => Policy::under(parent, config),
            None => Ok(Policy::of(config)),
        }
    }

    fn end_run(&mut self) {
        if let Some(run) = self.run.take() {
            run.give_back(&mut self.answers, &mut self.granted);
        }
    }

    /// Set aside again what `run` had, less what is no longer there.
    fn set_aside(&mut self, mut run: RunHold) {
        run.answers.retain(|answer| self.answers.contains(answer));
        run.granted.keep(
            |port| self.granted.listen.contains(port),
            |site| self.granted.sites.contains(site),
        );
        self.answers.retain(|answer| !run.answers.contains(answer));
        self.granted.keep(
            |port| !run.granted.listen.contains(port),
            |site| !run.granted.sites.contains(site),
        );
        self.run = Some(run);
    }

    /// Whether the config leaves the session in `auto` without saying so.
    fn is_in_auto_by_default(&self) -> bool {
        self.chosen.is_none()
            && self.configured.mode == PermissionMode::Auto
            && self.configured.mode_source == PermissionModeSource::Default
    }

    fn rebuild(&mut self) {
        let mut policy = self.configured.clone();
        if let Some(mode) = self.chosen {
            policy.mode = mode;
            policy.mode_source = PermissionModeSource::Session;
        } else if self.asks_instead && self.is_in_auto_by_default() {
            policy.mode = PermissionMode::Manual;
        }
        if let Some(mode) = self.run.as_ref().and_then(|run| run.mode)
            && mode > policy.mode
        {
            policy.mode = mode;
            policy.mode_source = PermissionModeSource::Session;
        }
        policy.commands.extend(self.added.iter().cloned());
        policy.answers.extend(self.answers.iter().cloned());
        self.policy = Arc::new(self.holding(policy));
    }

    pub(super) fn redacted(&self, text: &str) -> String {
        self.journal.as_ref().map_or_else(
            || text.to_owned(),
            |journal| journal.redaction.redact_text(text),
        )
    }

    fn record_mode(&mut self) -> Result<()> {
        let Some(mode) = self.chosen.filter(|_| self.unrecorded) else {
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
        self.unrecorded = false;
        self.commit(CommittedPayload::PermissionModeChanged { mode })
    }

    pub(super) fn commit(&self, payload: CommittedPayload) -> Result<()> {
        let Some(journal) = &self.journal else {
            return Ok(());
        };
        journal.emitter.commit(payload);
        match journal.emitter.failure() {
            Some(error) => Err(servo_agent_sdk::Error::Other(format!(
                "the session log could not be written: {error}"
            ))),
            None => Ok(()),
        }
    }
}

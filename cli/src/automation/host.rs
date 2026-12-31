//! What the automations plugin asks of its host: runs in sessions of their own, how they
//! stand and what they cost, a notification, and the service.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use async_trait::async_trait;
use jiff::Timestamp;
use servo_agent_core::connection::Waited;
use servo_agent_core::host::{HostFiles, HostState};
use servo_agent_core::{
    EVENTS_FILE, LoadedConfig, NotifyDetached, ProjectConfigPolicy, ReviewSource, SessionStore,
    SmallModel, sha256_hex, storage,
};
use servo_agent_plugin_budgeting::usage::{self, Query, Scope, SessionSource};
use servo_agent_sdk::json::sorted;
use servo_agent_sdk::{
    AutomationRun, CheckScript, Checked, ChildSpec, DecisionRequest, Error, Event, EventPayload,
    GitHubReader, GitHubRepository, Input, ModelAnswer, PermissionMode, PriceTable, Result,
    RunCommit, RunGlance, RunHost, RunOutlook, RunRequest, RunState, RunStatus, Runner,
    SeenSession, SessionDriver as _, SessionId, StartRun, TurnId, WorktreeChoice,
};

use super::service::Service;
use super::{commits, runner, script};
use crate::app::{self, Given};
use crate::args::{Access, Fail};
use crate::host::{self, Asked, Run, Start, StartedBy};
use crate::manager::failed;
use crate::sessions::waiting::{self, Came};
use crate::sessions::{self, stopping};
use crate::workflows::Begun;
use crate::{run, sandbox};

/// A run reads the project as one that a person starts does, so one that is not trusted is
/// refused.
const PROJECT: ProjectConfigPolicy = ProjectConfigPolicy::RequireTrust;

/// How deep the agents of a run are looked for, which is more than can be below it.
const DEEPEST: usize = 16;

/// Starts and watches the runs of the automations of this Servo home.
#[derive(Debug, Default)]
pub(crate) struct Runs;

#[async_trait]
impl RunHost for Runs {
    fn servo_home(&self) -> Result<PathBuf> {
        sessions::home().map_err(failed)
    }

    fn user_home(&self) -> Option<PathBuf> {
        app::user_home(&std::env::vars().collect())
    }

    async fn outlook(&self, run: &RunRequest) -> Result<RunOutlook> {
        let (request, flow) = (run.clone(), run.workflow.clone());
        let outlook = apart(move || Ready::read(&request).map(|ready| ready.outlook)).await?;
        let Some(flow) = flow else {
            return Ok(outlook);
        };
        let given = Given::default();
        let begins = run::begins_with(&flow, &run.cwd, PROJECT, &given);
        let (ready, known) = begins.await.map_err(failed)?;
        if !outlook.sandboxed {
            ready.unconfined().await?;
        }
        Ok(outlook.with_workflow(Some(known)))
    }

    async fn start(&self, run: StartRun) -> Result<SessionId> {
        let request = run.session.clone();
        let ready = apart(move || Ready::read(&request)).await?;
        let start = ready.start(run).map_err(failed)?;
        let hosts = host::for_script().map_err(failed)?;
        match hosts.begin(&start).await.map_err(failed)? {
            Some(begun) => Ok(begun.session),
            None => Err(Error::Other("another process has its session".to_owned())),
        }
    }

    async fn begun(&self, run: &AutomationRun, since: SystemTime) -> Result<Option<SessionId>> {
        let run = run.clone();
        apart(move || begun(&sessions::home()?, &run, since)).await
    }

    async fn send(&self, session: &SessionId, input: Input) -> Result<TurnId> {
        let hosts = host::for_script().map_err(failed)?;
        let reached = hosts.open_stored(session.clone(), Vec::new(), PROJECT);
        let session = reached.await?.session;
        let sent = session.send(input).await;
        // It goes on without anybody, or was never begun.
        let _ = session.leave().await;
        sent
    }

    async fn status(&self, session: &SessionId, turn: Option<&TurnId>) -> Result<RunStatus> {
        let (session, turn) = (session.clone(), turn.cloned());
        apart(move || status(&sessions::home()?, &session, turn.as_ref())).await
    }

    fn glance(&self, session: &SessionId) -> RunGlance {
        let Ok(home) = sessions::home() else {
            return RunGlance::Over;
        };
        match HostFiles::new(&home).find(session) {
            Ok(Some(host)) => match host.state {
                HostState::Working => RunGlance::Working,
                HostState::NeedsYou => RunGlance::NeedsYou,
                HostState::Idle | HostState::Ending => RunGlance::Over,
            },
            _ => {
                let there = SessionStore::new(&home).dir(session);
                match there.is_ok_and(|dir| dir.join(EVENTS_FILE).exists()) {
                    true => RunGlance::Over,
                    false => RunGlance::Gone,
                }
            }
        }
    }

    async fn sessions(
        &self,
        cwd: &Path,
        since: SystemTime,
        known: &[SessionId],
    ) -> Result<Vec<SeenSession>> {
        let (cwd, known) = (cwd.to_path_buf(), known.to_vec());
        apart(move || seen(&sessions::home()?, &cwd, since, &known)).await
    }

    async fn runner(&self, line: &str, cwd: &Path) -> Result<Runner> {
        let (line, cwd) = (line.to_owned(), cwd.to_path_buf());
        apart(move || script::runner(&line, &cwd)).await
    }

    async fn check(&self, check: CheckScript) -> Result<Checked> {
        script::check(check).await.map_err(failed)
    }

    async fn ask_model(&self, question: DecisionRequest) -> Result<ModelAnswer> {
        let model = apart(|| {
            let given = Given::default();
            let prepared = app::prepare_from(&owners()?, &given, None, None, None)?;
            Ok(SmallModel::new(prepared.providers()))
        });
        let asked = model.await?.ask(question).await?;
        Ok(ModelAnswer::new(asked.decision)
            .with_cost_micros(asked.cost_micros)
            .with_tokens(asked.tokens))
    }

    async fn gh(&self, cwd: &Path) -> Result<PathBuf> {
        let cwd = cwd.to_path_buf();
        apart(move || {
            let path = std::env::var_os("PATH").unwrap_or_default();
            let found = runner::gh(&cwd, &sessions::home()?, &path);
            found.map_err(|why| Fail::new(why, "install gh from https://cli.github.com"))
        })
        .await
    }

    async fn github(
        &self,
        cwd: &Path,
        gh: &Path,
        repository: &GitHubRepository,
    ) -> Result<Arc<dyn GitHubReader>> {
        let (cwd, at) = (cwd.to_path_buf(), gh.to_path_buf());
        let still = move || {
            let folder = at.parent().unwrap_or(&at).as_os_str().to_owned();
            let found = runner::gh(&cwd, &sessions::home()?, &folder);
            found.map_err(|why| Fail::new(why, "turn the automation on again"))
        };
        apart(still).await?;
        servo_agent_plugin_github::reader(gh, repository)
            .ok_or_else(|| Error::Invalid(format!("{repository} is not on github.com")))
    }

    async fn stop(&self, session: &SessionId) -> Result<()> {
        stopping::stop(session).await.map_err(failed)
    }

    async fn tell(&self, title: &str, line: &str) {
        self::tell(title, line).await;
    }

    async fn install_service(&self) -> Result<()> {
        apart(|| {
            let service = Service::of_this_home()?;
            service.may_run()?;
            service.install()
        })
        .await
    }

    async fn remove_service(&self) -> Result<()> {
        apart(|| Service::of_this_home()?.remove()).await
    }
}

/// Do `work`, which reads files, on a thread that may wait.
pub(crate) async fn apart<T: Send + 'static>(
    work: impl FnOnce() -> std::result::Result<T, Fail> + Send + 'static,
) -> Result<T> {
    let done = tokio::task::spawn_blocking(work).await;
    done.map_err(|error| Error::Other(format!("it did not finish: {error}")))?
        .map_err(failed)
}

/// A session that could start now.
struct Ready {
    outlook: RunOutlook,
    /// The agent definition it follows.
    follows: Option<ChildSpec>,
}

impl Ready {
    fn read(run: &RunRequest) -> std::result::Result<Self, Fail> {
        let given = Given::default();
        let home = sessions::home()?;
        if let Some(full) = storage::full(&home) {
            return Err(Fail::new(full, "free some space on it"));
        }
        let there = run.session.as_ref();
        let there = there.map(|id| There::read(&home, id, &run.cwd));
        let there = there.transpose()?;
        let cwd = there.as_ref().map_or(&run.cwd, |there| &there.cwd);
        let cwd = Some(cwd.as_path());
        let follows = run
            .agent
            .as_deref()
            .map(|name| run::definition(name, run.model.clone(), cwd, PROJECT, &given))
            .transpose()?;
        let model = follows.as_ref().and_then(|spec| spec.model.clone());
        let loaded = app::read_at(cwd, PROJECT, &given)?;
        let owners = app::read_at(cwd, ProjectConfigPolicy::UserOnly, &given)?;
        let model = match &there {
            Some(there) => Some(there.model.clone()),
            None => model.or_else(|| run.model.clone()),
        };
        let prepared = app::prepare_from(&loaded, &given, model.as_deref(), None, None)?;
        let model = &prepared.config.model;
        let prices = prepared.config.price_table();
        let setup = loaded.sandbox_setup();
        let (sandboxed, _) = sandbox::containment(loaded.sources(), &setup, &prepared.plugins)?;
        let reviews = !prepared.plugins.contributions().reviewers().is_empty();
        let of = |loaded: &LoadedConfig| {
            let mut permissions = loaded.permissions();
            if !reviews {
                permissions.without_reviewer();
            }
            permissions.mode
        };
        let mode = mode(run.permissions, of(&owners), of(&loaded));
        let priced = prices.get(&model.provider, &model.id).is_some();
        let reviewer = match mode {
            // Nobody is there to hear at its first command that it cannot be asked.
            PermissionMode::Auto => {
                let plugins = prepared.plugins.contributions();
                // A run always has a limit, in dollars when they can be counted.
                let source = ReviewSource::new(prepared.providers(), plugins, priced);
                Some(source.check().map_err(|error| {
                    Fail::new(
                        error.message(),
                        "servo permissions says who reviews commands",
                    )
                })?)
            }
            _ => None,
        };
        let outlook = RunOutlook::new(mode, format!("{}/{}", model.provider, model.id))
            .with_title(there.and_then(|there| there.title))
            .with_priced(priced)
            .with_sandboxed(sandboxed)
            .with_reviewer(reviewer)
            .with_small_model(SmallModel::new(prepared.providers()).name())
            .with_agent_sha256(follows.as_ref().map(digest));
        Ok(Self { outlook, follows })
    }

    /// What the host of `run` is started with.
    fn start(self, run: StartRun) -> std::result::Result<Start, Fail> {
        let StartRun {
            session,
            title,
            task,
            automation,
            mut terms,
            last_answer,
            item,
            tells,
            ..
        } = run;
        let mut chosen = run::Chosen {
            model: session.model,
            effort: session.effort,
            worktree: match session.worktree {
                true => WorktreeChoice::New(None),
                false => WorktreeChoice::Off,
            },
            limits: terms.limits,
            read_only: false,
        };
        let run_as = match self.follows {
            Some(spec) => {
                let mut spec = chosen.following(spec, false, Access::Human)?;
                let defined = std::mem::take(&mut spec.limits);
                let limits = &mut terms.limits;
                limits.requests = limits.requests.or(defined.requests);
                limits.tokens = limits.tokens.or(defined.tokens);
                limits.cost_micros = limits.cost_micros.or(defined.cost_micros);
                Some(spec)
            }
            None => None,
        };
        let asked = Asked::New {
            cwd: Some(session.cwd),
            model: chosen.model,
            worktree: chosen.worktree,
            unsaved: false,
        };
        Ok(Start {
            permissions: Some(self.outlook.permissions),
            effort: chosen.effort,
            name: Some(title),
            run: Some(Run {
                workflow: session.workflow,
                task,
                attach: Vec::new(),
                terms,
                run_as,
                no_stream: false,
                // Nobody is there to answer the keychain, and what it says has no reader.
                from_screen: true,
                started_by: Some(StartedBy {
                    automation,
                    last_answer,
                    item: item.map(|item| item.whole()),
                    tells,
                }),
            }),
            ..Start::plain(asked, Given::default(), PROJECT)
        })
    }
}

/// A session that a run is to go on in.
struct There {
    cwd: PathBuf,
    model: String,
    title: Option<String>,
}

impl There {
    /// Read the session `id`, for an automation that works in `cwd`.
    fn read(home: &Path, id: &SessionId, cwd: &Path) -> std::result::Result<Self, Fail> {
        let store = SessionStore::new(home);
        let listed = store.listed(id).map_err(sessions::fail)?;
        let meta = listed.ok_or_else(|| {
            Fail::new(
                format!("there is no session {id}"),
                "servo sessions ls --all lists them",
            )
        })?;
        let used = store.model_in_use(id).map_err(sessions::fail)?;
        let own = PathBuf::from(meta.cwd);
        // One that an automation started can have a worktree. The page that the owner approved
        // names the folder of theirs.
        let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if real(&own) != real(cwd) && !store.is_of_automation(id) {
            return Err(Fail::new(
                format!("the session {id} works in {}", own.display()),
                "write that folder as cwd, or name another session",
            ));
        }
        Ok(Self {
            title: meta.title,
            model: format!("{}/{}", used.provider, used.model),
            cwd: own,
        })
    }
}

/// The mode of a run whose file asks for `asked`, where the owner's own is `owners` and that
/// with what the project says is `here`. A project can only be stricter.
fn mode(
    asked: Option<PermissionMode>,
    owners: PermissionMode,
    here: PermissionMode,
) -> PermissionMode {
    let theirs = match owners {
        // Nobody approved that a model decides for them while they are away.
        PermissionMode::Auto => PermissionMode::Manual,
        mode => mode,
    };
    let mode = asked.unwrap_or(theirs);
    match here > owners {
        true => mode.max(here),
        false => mode,
    }
}

/// The digest of the definition `spec`, with everything that it gives a session.
fn digest(spec: &ChildSpec) -> servo_agent_sdk::Sha256Hex {
    let spec = serde_json::to_value(spec).map(sorted).unwrap_or_default();
    sha256_hex(spec.to_string().as_bytes())
}

/// How the run in `session` stands that began with it, or with `turn`: by its log, and by its
/// host while that says more.
fn status(
    home: &Path,
    session: &SessionId,
    turn: Option<&TurnId>,
) -> std::result::Result<RunStatus, Fail> {
    let store = SessionStore::new(home);
    // Before the log, so that one that ends in between is known by its log to have.
    let host = HostFiles::new(home).find(session).ok().flatten();
    let held = store.holder(session).ok().flatten().is_some();
    let log = store.committed(session).map_err(sessions::fail)?;
    let log = match turn {
        Some(turn) => from_run_of(&log, turn),
        None => &log,
    };
    let run = through_run(log);
    let alive = host.as_ref().map(|host| host.state);
    let state = match (run, alive) {
        (Some(run), _) => ended(session, run, &Waited::Finished(None)),
        (None, Some(HostState::NeedsYou)) => RunState::NeedsYou,
        (None, Some(_)) => RunState::Working,
        // It is about to have a host, or that is about to be gone.
        (None, None) if held => RunState::Working,
        (None, None) => ended(session, log, &Waited::Lost),
    };
    let after = run.map_or(&[][..], |run| &log[run.len()..]);
    let all = with_agents(&store, session);
    let (cost_micros, tokens) = spent(&store, &all)?;
    let working = matches!(alive, Some(HostState::Working | HostState::NeedsYou));
    let watched = host.is_some_and(|host| host.surfaces > 0);
    // What the owner went on with is theirs. A run that began with a message has its session
    // end what it started.
    let taken = after
        .iter()
        .any(|event| matches!(event.payload, EventPayload::UserMessage { .. }));
    let busy = run.is_some() && turn.is_none() && working && !watched && !taken;
    Ok(RunStatus::new(state)
        .with_cost_micros(cost_micros)
        .with_tokens(tokens)
        .with_busy(busy)
        .with_commits(made(&store, &all, log)))
}

/// The last session that began at `since` or later for just the automation and the item of
/// `run`.
fn begun(
    home: &Path,
    run: &AutomationRun,
    since: SystemTime,
) -> std::result::Result<Option<SessionId>, Fail> {
    let store = SessionStore::new(home);
    let mut found = None;
    for meta in store.list(None).map_err(sessions::fail)?.entries {
        let log = store.dir(&meta.id).map(|dir| dir.join(EVENTS_FILE));
        let changed = log.ok().and_then(|log| std::fs::metadata(log).ok());
        let changed = changed.and_then(|log| log.modified().ok());
        if changed.is_none_or(|changed| changed < since) || !store.is_of_automation(&meta.id) {
            continue;
        }
        let log = store.committed(&meta.id).map_err(sessions::fail)?;
        let Some(first) = log.first() else { continue };
        let at = first.ts().and_then(|ts| ts.parse::<Timestamp>().ok());
        let at = at.and_then(|at| SystemTime::try_from(at).ok());
        let is = |of: &AutomationRun| of.name == run.name && of.item == run.item;
        let EventPayload::SessionCreated { automation, .. } = &first.payload else {
            continue;
        };
        let (Some(at), true) = (at, automation.as_ref().is_some_and(is)) else {
            continue;
        };
        if at >= since && found.as_ref().is_none_or(|(last, _)| *last < at) {
            found = Some((at, meta.id));
        }
    }
    Ok(found.map(|(_, session)| session))
}

/// `log` from where the run began that has `turn`, or nothing while that is not in it.
fn from_run_of<'a>(log: &'a [Event], turn: &TurnId) -> &'a [Event] {
    let is = |event: &Event| matches!(&event.payload, EventPayload::TurnStarted { turn_id } if turn_id == turn);
    let Some(at) = log.iter().position(is) else {
        return &[];
    };
    let begins = |event: &Event| matches!(event.payload, EventPayload::RunStarted { .. });
    &log[log[..at].iter().rposition(begins).unwrap_or(at)..]
}

/// The commits that were made in the checkouts of `sessions` since `log` began.
fn made(store: &SessionStore, sessions: &[SessionId], log: &[Event]) -> Vec<RunCommit> {
    let began = log.iter().find_map(|event| event.ts());
    let began = began.and_then(|ts| ts.parse::<Timestamp>().ok());
    let Some(began) = began.and_then(|at| SystemTime::try_from(at).ok()) else {
        return Vec::new();
    };
    let folders = sessions.iter().filter_map(|session| store.cwd_of(session));
    let folders: BTreeSet<_> = folders.collect();
    let folders = folders.iter();
    folders
        .flat_map(|folder| commits::since(folder, began))
        .collect()
}

/// The sessions of `cwd` that are open, are among `known`, or have changed since `since`.
fn seen(
    home: &Path,
    cwd: &Path,
    since: SystemTime,
    known: &[SessionId],
) -> std::result::Result<Vec<SeenSession>, Fail> {
    let store = SessionStore::new(home);
    let listed = store.list_here(&cwd.to_string_lossy());
    let listed = listed.map_err(sessions::fail)?;
    let mut seen = Vec::new();
    for meta in listed.entries {
        if meta.parent_id.is_some() {
            continue;
        }
        let open = store.holder(&meta.id).ok().flatten().is_some();
        let log = store.dir(&meta.id).map(|dir| dir.join(EVENTS_FILE));
        let log = log.ok().and_then(|log| std::fs::metadata(log).ok());
        let Some(changed) = log.and_then(|log| log.modified().ok()) else {
            continue;
        };
        if !open && changed <= since && !known.contains(&meta.id) {
            continue;
        }
        let automation = store.is_of_automation(&meta.id);
        seen.push(
            SeenSession::new(meta.id, changed)
                .with_title(meta.title)
                .with_open(open)
                .with_automation(automation),
        );
    }
    Ok(seen)
}

/// `log` through the end of the run that it began with, unless that goes on.
fn through_run(log: &[Event]) -> Option<&[Event]> {
    let ends = |event: &Event| matches!(event.payload, EventPayload::RunEnded { .. });
    log.iter().position(ends).map(|at| &log[..=at])
}

/// How a run ended whose `log` is this.
fn ended(session: &SessionId, log: &[Event], waited: &Waited) -> RunState {
    match waiting::came_to(session, log, waited) {
        Came::Completed(answer) => {
            let mut begun = Begun::default();
            log.iter().for_each(|event| begun.follow(&event.payload));
            match begun.failure() {
                Some(why) => RunState::Failed(Some(why)),
                None => RunState::Completed(answer),
            }
        }
        Came::Stopped => RunState::Stopped(stop(log)),
        Came::Failed(why) => {
            RunState::Failed(Some(why.unwrap_or_else(|| {
                "Servo was stopped before it was finished".to_owned()
            })))
        }
    }
}

/// Why the run of `log` was stopped, when something says it.
fn stop(log: &[Event]) -> Option<String> {
    let by = log.iter().rev().find_map(|event| match &event.payload {
        EventPayload::RunEnded { stopped_by, .. } => Some(stopped_by.as_ref()),
        _ => None,
    })??;
    Some(by.reason.clone()).filter(|reason| !reason.is_empty())
}

/// `session` and its agents.
fn with_agents(store: &SessionStore, session: &SessionId) -> Vec<SessionId> {
    let mut all = vec![session.clone()];
    let mut from = 0;
    for _ in 0..DEEPEST {
        let to = all.len();
        for at in from..to {
            for child in store.children_of(&all[at]).unwrap_or_default() {
                if !all.contains(&child) {
                    all.push(child);
                }
            }
        }
        if all.len() == to {
            break;
        }
        from = to;
    }
    all
}

/// What `sessions` cost so far, in millionths of a dollar, and their tokens.
fn spent(store: &SessionStore, sessions: &[SessionId]) -> std::result::Result<(u64, u64), Fail> {
    let sources = sessions.iter().filter_map(|id| {
        let log = store.dir(id).ok()?.join(EVENTS_FILE);
        Some(SessionSource {
            id: id.to_string(),
            title: None,
            log,
        })
    });
    let query = Query {
        scope: Scope::All(sources.collect()),
        deleted: Vec::new(),
        since: None,
        cache_visible: true,
    };
    let report = usage::report(&query, &prices()?).report;
    let total = report.total();
    let tokens = total.input_tokens().saturating_add(total.output_tokens());
    Ok((total.cost_units().map_or(0, micros), tokens))
}

/// Millionths of a dollar, for the smaller `units` that prices are counted in.
fn micros(units: u64) -> u64 {
    const UNITS: u64 = 1_000_000;
    units.div_ceil(UNITS)
}

/// The prices that the owner's config has, which a run of any project is counted at.
fn prices() -> std::result::Result<PriceTable, Fail> {
    Ok(owners()?.prompt_setup().pricing)
}

/// The owner's own config.
pub(crate) fn owners() -> std::result::Result<LoadedConfig, Fail> {
    app::read_at(None, ProjectConfigPolicy::UserOnly, &Given::default())
}

/// Show the owner a notification, unless they turned off those that come without a terminal.
pub(super) async fn tell(title: &str, line: &str) {
    let off = owners().is_ok_and(|config| config.tui().notify_detached == NotifyDetached::Off);
    if !off {
        host::notify(title, line).await;
    }
}

#[cfg(test)]
mod tests;

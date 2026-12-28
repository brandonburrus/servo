//! What the automations plugin asks of its host: runs in sessions of their own, how they
//! stand and what they cost, a notification, and the service.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use async_trait::async_trait;
use servo_agent_core::connection::Waited;
use servo_agent_core::host::{HostFiles, HostState};
use servo_agent_core::{
    EVENTS_FILE, LoadedConfig, NotifyDetached, ProjectConfigPolicy, SessionStore, sha256_hex,
    storage,
};
use servo_agent_plugin_budgeting::usage::{self, Query, Scope, SessionSource};
use servo_agent_sdk::json::sorted;
use servo_agent_sdk::{
    CheckScript, Checked, ChildSpec, Error, Event, EventPayload, PermissionMode, PriceTable,
    Result, RunGlance, RunHost, RunOutlook, RunRequest, RunState, RunStatus, Runner, SeenSession,
    SessionId, StartRun, WorktreeChoice,
};

use super::script;
use super::service::Service;
use crate::app::{self, Given};
use crate::args::{Access, Fail};
use crate::host::{self, Asked, Run, Start, StartedBy};
use crate::manager::failed;
use crate::sessions::waiting::{self, Came};
use crate::sessions::{self, stopping};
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
        let run = run.clone();
        apart(move || Ready::read(&run).map(|ready| ready.outlook)).await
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

    async fn status(&self, session: &SessionId) -> Result<RunStatus> {
        let session = session.clone();
        apart(move || status(&sessions::home()?, &session)).await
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
            _ => RunGlance::Over,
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

    async fn stop(&self, session: &SessionId) -> Result<()> {
        stopping::stop(session).await.map_err(failed)
    }

    async fn tell(&self, title: &str, line: &str) {
        self::tell(title, line).await;
    }

    async fn install_service(&self) -> Result<()> {
        apart(|| Service::of_this_home()?.install()).await
    }

    async fn remove_service(&self) -> Result<()> {
        apart(|| Service::of_this_home()?.remove()).await
    }
}

/// Do `work`, which reads files, on a thread that may wait.
pub(super) async fn apart<T: Send + 'static>(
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
        let cwd = Some(run.cwd.as_path());
        if let Some(full) = storage::full(&sessions::home()?) {
            return Err(Fail::new(full, "free some space on it"));
        }
        let follows = run
            .agent
            .as_deref()
            .map(|name| run::definition(name, run.model.clone(), cwd, PROJECT, &given))
            .transpose()?;
        let model = follows.as_ref().and_then(|spec| spec.model.clone());
        let loaded = app::read_at(cwd, PROJECT, &given)?;
        let owners = app::read_at(cwd, ProjectConfigPolicy::UserOnly, &given)?;
        let model = model.or_else(|| run.model.clone());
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
        let outlook = RunOutlook::new(mode, format!("{}/{}", model.provider, model.id))
            .with_priced(prices.get(&model.provider, &model.id).is_some())
            .with_sandboxed(sandboxed)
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

/// How the run in `session` stands: by its log, and by its host while that says more.
fn status(home: &Path, session: &SessionId) -> std::result::Result<RunStatus, Fail> {
    let store = SessionStore::new(home);
    // Before the log, so that one that ends in between is known by its log to have.
    let host = HostFiles::new(home).find(session).ok().flatten();
    let held = store.holder(session).ok().flatten().is_some();
    let log = store.committed(session).map_err(sessions::fail)?;
    let run = through_run(&log);
    let alive = host.as_ref().map(|host| host.state);
    let state = match (run, alive) {
        (Some(run), _) => ended(session, run, &Waited::Finished(None)),
        (None, Some(HostState::NeedsYou)) => RunState::NeedsYou,
        (None, Some(_)) => RunState::Working,
        // It is about to have a host, or that is about to be gone.
        (None, None) if held => RunState::Working,
        (None, None) => ended(session, &log, &Waited::Lost),
    };
    let after = run.map_or(&[][..], |run| &log[run.len()..]);
    let (cost_micros, tokens) = spent(&store, session)?;
    let working = matches!(alive, Some(HostState::Working | HostState::NeedsYou));
    let watched = host.is_some_and(|host| host.surfaces > 0);
    // What the owner went on with is theirs.
    let taken = after
        .iter()
        .any(|event| matches!(event.payload, EventPayload::UserMessage { .. }));
    Ok(RunStatus::new(state)
        .with_cost_micros(cost_micros)
        .with_tokens(tokens)
        .with_busy(run.is_some() && working && !watched && !taken))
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
        Came::Completed(answer) => RunState::Completed(answer),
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

/// What `session` and its agents cost so far, in millionths of a dollar, and their tokens.
fn spent(store: &SessionStore, session: &SessionId) -> std::result::Result<(u64, u64), Fail> {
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
    let sources = all.iter().filter_map(|id| {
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
pub(super) fn owners() -> std::result::Result<LoadedConfig, Fail> {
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

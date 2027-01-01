//! The pull requests of a project, for an app that shows them, and the issues that a message can
//! name before it has a session. The pull request of each branch is here, and the open ones and all
//! of one are in [`open`].
//!
//! The `github` plugin asks for them, set up as a session in that project would have it: the
//! owner has to trust the project, whose own files say which repository is asked about.

use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Deserialize;
use servo_agent_core::{
    LoadedConfig, PluginSet, PluginSettings, ProjectConfigPolicy, RedactionBoundary,
};
use servo_agent_plugin_sdk::protocol::rpc::{
    BranchPull, BranchPulls, ChangePull, CheckLog, Face, FindReferences, ListOpenPulls,
    ListPullChoices, ListPulls, NoPulls, OpenPulls, PullAnswer, PullChoices, PullState,
    ReadCheckLog, ReadFace, ReadPull, RerunCheck,
};
use servo_agent_plugin_sdk::{
    Completions, EmptyResult, ErrorCode, GitHubProblem, GitHubReader, GitHubRepository,
    HostContext, NameSign, NameSource, RpcError, display_safe,
};
use tokio::time::Instant;

use faces::Faces;

use super::App;
use super::workspaces::{Result, beside};
use crate::{app, plugins};

/// The plugin that knows how to ask GitHub.
pub(super) const PLUGIN: &str = "github";
/// It, and what keeps the owner's sign-in.
const PLUGINS: [&str; 2] = [PLUGIN, "secrets"];
/// How long an answer is taken for what GitHub has.
const FRESH: Duration = Duration::from_secs(5 * 60);
/// How long it is taken that there is none, so that a sign-in is soon noticed.
const FAILED: Duration = Duration::from_secs(15);
/// The most characters of a title.
const TITLE_MOST: usize = 200;

const PATH: &str = "pulls?state=all&sort=updated&direction=desc&per_page=100";

/// A pull request, as GitHub has it.
#[derive(Deserialize)]
struct Found {
    number: u64,
    title: String,
    state: String,
    draft: Option<bool>,
    merged_at: Option<String>,
    head: Side,
    base: Side,
}

/// The branch that a pull request comes from, or goes to.
#[derive(Deserialize)]
struct Side {
    #[serde(rename = "ref")]
    branch: String,
    /// Gone when somebody deleted it.
    repo: Option<Repo>,
}

#[derive(Deserialize, PartialEq, Eq)]
struct Repo {
    id: u64,
}

impl Found {
    /// One from a fork has a branch of the same name that is not one of this repository.
    fn is_of_a_fork(&self) -> bool {
        self.head.repo.is_none() || self.head.repo != self.base.repo
    }

    fn into_pull(self, of: &GitHubRepository) -> BranchPull {
        let state = match self.state.as_str() {
            _ if self.merged_at.is_some() => PullState::Merged,
            "open" if self.draft == Some(true) => PullState::Draft,
            "open" => PullState::Open,
            _ => PullState::Closed,
        };
        let url = of.pull_url(self.number);
        let branch = display_safe(&self.head.branch).into_owned();
        BranchPull::new(branch, self.number, title(&self.title), state, url)
    }
}

/// What strangers wrote, on one line.
fn title(said: &str) -> String {
    let said = display_safe(said);
    let words: Vec<&str> = said.split_whitespace().collect();
    words.join(" ").chars().take(TITLE_MOST).collect()
}

/// What GitHub said. It is only ever in memory.
#[derive(Default)]
pub(super) struct Pulling {
    branches: Kept<GitHubRepository, BranchPulls>,
    open: Kept<GitHubRepository, OpenPulls>,
    whole: Kept<(GitHubRepository, u64), PullAnswer>,
    choices: Kept<GitHubRepository, PullChoices>,
    faces: Faces,
    /// What knows the numbers of each project, which reads them once for all that is typed.
    numbers: Mutex<HashMap<PathBuf, (Instant, Numbers)>>,
}

/// Answers by what was asked for, each until it is too old. Whoever asks while the same is
/// asked waits for that answer.
struct Kept<K, V> {
    known: Mutex<HashMap<K, Arc<Known<V>>>>,
}

type Known<V> = tokio::sync::Mutex<Option<Answer<V>>>;

struct Answer<V> {
    came: Instant,
    /// How long it is taken for what GitHub has.
    lasts: Duration,
    said: V,
}

impl<V> Answer<V> {
    fn is_fresh(&self) -> bool {
        self.came.elapsed() < self.lasts
    }
}

impl<K, V> Default for Kept<K, V> {
    fn default() -> Self {
        Self {
            known: Mutex::default(),
        }
    }
}

impl<K: Eq + Hash, V: Clone> Kept<K, V> {
    fn forget(&self) {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        known.clear();
    }

    /// What is known of `key`, or what `ask` gives with how long that lasts.
    async fn get(&self, key: K, refresh: bool, ask: impl Future<Output = (Duration, V)>) -> V {
        let known = {
            let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
            // Those that are too old only take up memory. One that is locked is being asked for.
            known.retain(|_, one| {
                let one = one.try_lock();
                one.is_err() || one.is_ok_and(|one| one.as_ref().is_some_and(Answer::is_fresh))
            });
            Arc::clone(known.entry(key).or_default())
        };
        let begun = Instant::now();
        let mut known = known.lock().await;
        if let Some(one) = &*known
            && one.is_fresh()
            // One that came while this waited is as new as it can be.
            && (!refresh || one.came >= begun)
        {
            return one.said.clone();
        }
        let (lasts, said) = ask.await;
        *known = Some(Answer {
            came: Instant::now(),
            lasts,
            said: said.clone(),
        });
        said
    }
}

/// How long an answer is taken for what GitHub has, which is `fresh` when it is one.
fn lasts(why: Option<NoPulls>, fresh: Duration) -> Duration {
    if why.is_none() { fresh } else { FAILED }
}

/// Nothing for a project that has none, such as one that is not trusted.
type Numbers = Option<Arc<dyn NameSource>>;

impl Pulling {
    /// Ask GitHub again, for another login may see something else.
    pub(super) fn forget(&self) {
        self.changed();
        self.choices.forget();
        self.faces.forget();
        self.numbers().clear();
    }

    /// Ask GitHub again for the pull requests, for one is another now.
    fn changed(&self) {
        self.branches.forget();
        self.open.forget();
        self.whole.forget();
    }

    fn numbers(&self) -> MutexGuard<'_, HashMap<PathBuf, (Instant, Numbers)>> {
        self.numbers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn of(&self, reader: &dyn GitHubReader, refresh: bool) -> BranchPulls {
        let Some(repository) = reader.repository().await else {
            return BranchPulls::none(NoPulls::NoRepository);
        };
        let ask = async {
            let said = asked(reader, &repository).await;
            (lasts(said.why, FRESH), said)
        };
        self.branches.get(repository.clone(), refresh, ask).await
    }
}

/// Why there is nothing to show, and what went wrong when an app can't say it by itself.
fn why(problem: &GitHubProblem) -> (NoPulls, Option<String>) {
    match problem {
        GitHubProblem::NoSuch => (NoPulls::NotVisible, None),
        GitHubProblem::NotInstalled | GitHubProblem::NotSignedIn(_) => (NoPulls::SignedOut, None),
        GitHubProblem::TimedOut => {
            let slow = "GitHub didn't answer in time";
            (NoPulls::Failed, Some(slow.to_owned()))
        }
        _ => (NoPulls::Failed, Some(problem.to_string())),
    }
}

async fn asked(reader: &dyn GitHubReader, of: &GitHubRepository) -> BranchPulls {
    let found = reader.get(PATH).await.and_then(|found| {
        serde_json::from_value::<Vec<Found>>(found).map_err(|_| GitHubProblem::Unreadable)
    });
    let said = match found {
        Ok(found) => {
            // The last one to change need not be the newest of its branch.
            let mut newest: BTreeMap<String, Found> = BTreeMap::new();
            for one in found.into_iter().filter(|one| !one.is_of_a_fork()) {
                let known = newest.get(&one.head.branch);
                if known.is_none_or(|known| known.number < one.number) {
                    newest.insert(one.head.branch.clone(), one);
                }
            }
            let pulls = newest.into_values().map(|one| one.into_pull(of));
            BranchPulls::new(pulls.collect())
        }
        Err(problem) => {
            let (why, reason) = why(&problem);
            BranchPulls::none(why).with_reason(reason)
        }
    };
    said.with_repository(Some(of.to_string()))
}

impl App {
    /// The settings of the plugin for a session in `root`, and what it is told of the project.
    fn github_in(&self, root: &Path) -> Result<(PluginSettings, HostContext)> {
        if !self.places.may_read(root)? {
            return Err(RpcError::of(
                ErrorCode::NotFound,
                format!("{} is no project of this owner", root.display()),
                "start a session there, or open it with folders.open",
            ));
        }
        let mut sources = self.sources(Some(root), ProjectConfigPolicy::IgnoreUntrusted)?;
        let loaded = LoadedConfig::read_reviewed(&mut sources);
        let setup = loaded
            .map_err(|error| super::failure(&error.into()))?
            .prompt_setup();
        let mut settings = setup.plugins;
        settings.retain(|id, _| PLUGINS.contains(&id.as_str()));
        Ok((settings, app::host_context(&sources)))
    }
}

/// What the plugin has for the project at `root`, unless that is not trusted.
async fn loaded(app: &Arc<App>, root: PathBuf) -> Result<Option<PluginSet>> {
    let from = Arc::clone(app);
    let (settings, host) = beside(move || from.github_in(&root)).await?;
    if !host.project_trusted() {
        return Ok(None);
    }
    let mut plugins = plugins::builtins();
    plugins.retain(|plugin| PLUGINS.contains(&plugin.manifest().id.as_ref()));
    let set = PluginSet::load_in(&plugins, &settings, &[], plugins::program(), &host).await;
    set.map(Some)
        .map_err(|error| RpcError::of(ErrorCode::Other, error.to_string(), error.hint()))
}

/// What asks GitHub about the project at `root`, and what keeps secrets out of an answer.
async fn reader(
    app: &Arc<App>,
    root: PathBuf,
) -> Result<std::result::Result<(Arc<dyn GitHubReader>, RedactionBoundary), NoPulls>> {
    let Some(set) = loaded(app, root).await? else {
        return Ok(Err(NoPulls::Untrusted));
    };
    let reader = set.contributed().ok_or(NoPulls::Off);
    Ok(reader.map(|reader| (reader, set.redaction())))
}

/// The repository that the project at `root` has on github.com.
pub(super) async fn on_github(app: &Arc<App>, root: &Path) -> Result<GitHubRepository> {
    let none = |why: String, hint: &str| RpcError::of(ErrorCode::Invalid, why, hint);
    let shown = root.display();
    let (reader, _) = reader(app, root.to_owned()).await?.map_err(|why| {
        let untrusted = why == NoPulls::Untrusted;
        none(
            match untrusted {
                true => format!("{shown} is not trusted"),
                false => "the github plugin is turned off".to_owned(),
            },
            match untrusted {
                true => "open it in Servo and trust it first",
                false => "run servo plugin enable github",
            },
        )
    })?;
    let repository = reader.repository().await;
    repository
        .filter(|repository| repository.host == "github.com")
        .ok_or_else(|| {
            none(
                format!("{shown} has no repository on GitHub"),
                "choose a project with a remote on github.com",
            )
        })
}

pub(super) async fn references(app: Arc<App>, asked: FindReferences) -> Result<Completions> {
    let known = {
        let mut numbers = app.pulling.numbers();
        numbers.retain(|_, (at, _)| at.elapsed() < FRESH);
        numbers.get(&asked.root).map(|(_, source)| source.clone())
    };
    let source = match known {
        Some(source) => source,
        None => {
            let set = loaded(&app, asked.root.clone()).await?;
            let sources = set
                .map(|set| plugins::name_sources(&set))
                .unwrap_or_default();
            let mut sources = sources.into_iter();
            let source = sources.find(|source| source.sign() == NameSign::Hash);
            let mut numbers = app.pulling.numbers();
            // Another call can have been first, and its list is being read already.
            let first = numbers
                .entry(asked.root)
                .or_insert((Instant::now(), source));
            first.1.clone()
        }
    };
    Ok(match source {
        Some(source) => source.complete(&asked.typed).await,
        None => Completions::default().with_absent(true),
    })
}

pub(super) async fn list(app: Arc<App>, asked: ListPulls) -> Result<BranchPulls> {
    Ok(match reader(&app, asked.root).await? {
        Ok((reader, _)) => app.pulling.of(&*reader, asked.refresh).await,
        Err(why) => BranchPulls::none(why),
    })
}

pub(super) async fn list_open(app: Arc<App>, asked: ListOpenPulls) -> Result<OpenPulls> {
    Ok(match reader(&app, asked.root).await? {
        Ok((reader, hide)) => app.pulling.open(&*reader, &hide, asked.refresh).await,
        Err(why) => open::no_list(why, None),
    })
}

pub(super) async fn read(app: Arc<App>, asked: ReadPull) -> Result<PullAnswer> {
    let ReadPull { root, number, .. } = asked;
    Ok(match reader(&app, root).await? {
        Ok((reader, hide)) => {
            let pulling = &app.pulling;
            pulling.whole(&*reader, &hide, number, asked.refresh).await
        }
        Err(why) => open::no_pull(why, None),
    })
}

pub(super) async fn choices(app: Arc<App>, asked: ListPullChoices) -> Result<PullChoices> {
    Ok(match reader(&app, asked.root).await? {
        Ok((reader, hide)) => app.pulling.choices(&*reader, &hide).await,
        Err(why) => change::no_choices(why, None),
    })
}

/// [`reader`] for what can't be answered without one.
async fn needed(
    app: &Arc<App>,
    root: PathBuf,
) -> Result<(Arc<dyn GitHubReader>, RedactionBoundary)> {
    reader(app, root).await?.map_err(|why| match why {
        NoPulls::Untrusted => RpcError::of(
            ErrorCode::Untrusted,
            "The project is not trusted",
            "trust it with folders.trust",
        ),
        _ => RpcError::of(
            ErrorCode::NotAvailable,
            "The github plugin is off",
            "turn it on in the config",
        ),
    })
}

pub(super) async fn change(app: Arc<App>, asked: ChangePull) -> Result<EmptyResult> {
    let (reader, hide) = needed(&app, asked.root.clone()).await?;
    app.pulling.change(&*reader, &hide, asked).await?;
    Ok(EmptyResult::new())
}

pub(super) async fn log(app: Arc<App>, asked: ReadCheckLog) -> Result<CheckLog> {
    let (reader, hide) = needed(&app, asked.root.clone()).await?;
    change::read_log(&*reader, &hide, &asked).await
}

pub(super) async fn face(app: Arc<App>, asked: ReadFace) -> Result<Face> {
    let (reader, _) = needed(&app, asked.root).await?;
    Ok(app.pulling.faces.get(&*reader, &asked.login).await)
}

pub(super) async fn rerun(app: Arc<App>, asked: RerunCheck) -> Result<EmptyResult> {
    let (reader, hide) = needed(&app, asked.root.clone()).await?;
    app.pulling.rerun(&*reader, &hide, &asked).await?;
    Ok(EmptyResult::new())
}

mod change;
mod faces;
mod open;
#[cfg(test)]
mod tests;

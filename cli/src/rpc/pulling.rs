//! The pull request of each branch of a project, for an app that shows them, and the issues that
//! a message can name before it has a session.
//!
//! The `github` plugin asks for them, set up as a session in that project would have it: the
//! owner has to trust the project, whose own files say which repository is asked about.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Deserialize;
use servo_agent_core::{LoadedConfig, PluginSet, PluginSettings, ProjectConfigPolicy};
use servo_agent_sdk::protocol::rpc::{
    BranchPull, BranchPulls, FindReferences, ListPulls, NoPulls, PullState,
};
use servo_agent_sdk::{
    Completions, ErrorCode, GitHubProblem, GitHubReader, GitHubRepository, HostContext, NameSign,
    NameSource, RpcError, display_safe,
};
use tokio::time::Instant;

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
        // The app opens it, so it is not taken from the answer.
        let url = format!("https://{}/{of}/pull/{}", of.host, self.number);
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

/// What is known of each repository. It is only ever in memory.
#[derive(Default)]
pub(super) struct Pulling {
    known: Mutex<HashMap<GitHubRepository, Arc<Known>>>,
    /// What knows the numbers of each project, which reads them once for all that is typed.
    numbers: Mutex<HashMap<PathBuf, (Instant, Numbers)>>,
}

/// Nothing for a project that has none, such as one that is not trusted.
type Numbers = Option<Arc<dyn NameSource>>;

/// What GitHub said last, and when. Whoever asks while it is asked waits for the answer.
type Known = tokio::sync::Mutex<Option<(Instant, BranchPulls)>>;

impl Pulling {
    /// Ask GitHub again, for another login may see something else.
    pub(super) fn forget(&self) {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        known.clear();
        self.numbers().clear();
    }

    fn numbers(&self) -> MutexGuard<'_, HashMap<PathBuf, (Instant, Numbers)>> {
        self.numbers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn of(&self, reader: &dyn GitHubReader) -> BranchPulls {
        let Some(repository) = reader.repository().await else {
            return BranchPulls::none(NoPulls::NoRepository);
        };
        let known = {
            let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(known.entry(repository.clone()).or_default())
        };
        let mut known = known.lock().await;
        if let Some((at, said)) = &*known {
            let lasts = if said.why.is_none() { FRESH } else { FAILED };
            if at.elapsed() < lasts {
                return said.clone();
            }
        }
        let said = asked(reader, &repository).await;
        *known = Some((Instant::now(), said.clone()));
        said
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
            let why = match problem {
                GitHubProblem::NoSuch => NoPulls::NotVisible,
                GitHubProblem::NotInstalled | GitHubProblem::NotSignedIn(_) => NoPulls::SignedOut,
                _ => NoPulls::Failed,
            };
            let reason = (why == NoPulls::Failed).then(|| problem.to_string());
            BranchPulls::none(why).with_reason(reason)
        }
    };
    said.with_repository(Some(of.to_string()))
}

impl App {
    /// The settings of the plugin for a session in `root`, and what it is told of the project.
    fn github_in(&self, root: &Path) -> Result<(PluginSettings, HostContext)> {
        if !self.places.is_open(root) && !self.places.is_of_a_project(root)? {
            return Err(RpcError::of(
                ErrorCode::NotFound,
                format!("{} is no project that a session worked in", root.display()),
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
    let Some(set) = loaded(&app, asked.root).await? else {
        return Ok(BranchPulls::none(NoPulls::Untrusted));
    };
    match set.contributions().github_reader() {
        Some(reader) => Ok(app.pulling.of(&*reader).await),
        None => Ok(BranchPulls::none(NoPulls::Off)),
    }
}

#[cfg(test)]
mod tests;

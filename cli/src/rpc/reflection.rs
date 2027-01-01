//! What Servo learned from finished sessions, for the page of an app, and what the owner makes
//! of its suggestions there.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_core::{
    ConfigError, PluginSet, ProjectConfigPolicy, PromptSetup, SessionStore, Sources, TrustStore,
    plugin_config,
};
use servo_agent_plugin_reflection::{self as reflection, Desk, ProjectConfig};
use servo_agent_plugin_sdk::protocol::rpc::{
    DecideSuggestion, PullSuggestions, ReadReflection, ReadSuggestion, ReflectionReport,
    ReviewSuggestion, SuggestionDecided, SuggestionDetail, SuggestionPull,
};
use servo_agent_plugin_sdk::{
    CommandHook, ConfigDraft, EmptyResult, Error, ErrorCode, LOCKS_DIR, PastSession, PluginConfig,
    RpcError, ServiceSlot, SessionLibrary as _, SessionMeta, StricterRule,
};

use super::widgets::refused;
use super::workspaces::{Result, beside};
use super::{App, failure};
use crate::app;
use crate::manager::{failed, for_a_person};
use crate::verbs::Load;

/// The most sessions, and the most changed memories, that a page is told of.
const LATEST: usize = 30;

/// A project as the app has it, with what reflection made of it.
struct Here {
    desk: Desk,
    sessions: Vec<PastSession>,
}

/// The config of reflection in `cwd`, as the plugin has it in a session there.
fn config(set: &PluginSet, setup: &PromptSetup, sources: &Sources) -> Result<PluginConfig> {
    if !set.enabled().any(|plugin| plugin.id == reflection::ID) {
        return Err(RpcError::of(
            ErrorCode::NotAvailable,
            "the reflection plugin is turned off",
            "run servo plugin enable reflection, or set reflection.disabled to false",
        ));
    }
    let services = ServiceSlot::new();
    services.fill(set.contributions());
    let host = app::host_context(sources).with_services(services);
    Ok(plugin_config(&setup.plugins, reflection::ID, &host))
}

/// The owner's own sessions in the project that `cwd` is in.
fn sessions_in(cwd: &Path, all: &[SessionMeta]) -> Vec<PastSession> {
    let cwd = cwd.to_string_lossy();
    let here = SessionStore::of_repository(&cwd, all);
    let own = here.filter(|meta| meta.parent_id.is_none() && meta.depth == 0);
    own.map(|meta| PastSession::new(meta.id.clone(), meta.title.clone(), &meta.updated_at))
        .collect()
}

impl App {
    /// `None` for a project that the owner does not trust.
    fn reflected(&self, cwd: &Path, all: &[SessionMeta]) -> Result<Option<Here>> {
        let sources = self.sources(Some(cwd), ProjectConfigPolicy::IgnoreUntrusted)?;
        let loaded = app::load_from(&sources, Load::Listing);
        let (sources, setup, set) = loaded.map_err(|error| failure(&error))?;
        let config = config(&set, &setup, &sources)?;
        let redact = set.redaction();
        let written = self.sources(Some(cwd), ProjectConfigPolicy::RequireTrust)?;
        let desk = Desk::open(
            &config,
            cwd,
            Arc::new(OfSources(written)),
            Arc::new(move |text: &str| redact.redact_text(text)),
        );
        Ok(desk.map_err(refused)?.map(|desk| Here {
            desk,
            sessions: sessions_in(cwd, all),
        }))
    }
}

/// The project at `cwd`, for what is about one suggestion.
async fn here(app: &Arc<App>, cwd: PathBuf) -> Result<Here> {
    let app = Arc::clone(app);
    beside(move || {
        let here = app.reflected(&cwd, &app.listing.all())?;
        here.ok_or_else(|| {
            RpcError::of(
                ErrorCode::Untrusted,
                "the project is not trusted",
                "trust it with folders.trust",
            )
        })
    })
    .await
}

/// The same for somebody who may change something.
async fn here_to_change(app: &Arc<App>, cwd: PathBuf) -> Result<Here> {
    for_a_person("nothing is decided").map_err(refused)?;
    here(app, cwd).await
}

fn said(why: String) -> RpcError {
    refused(Error::Invalid(why))
}

pub(super) async fn read(app: Arc<App>, asked: ReadReflection) -> Result<ReflectionReport> {
    let own = Arc::clone(&app);
    let (mut report, all) = beside(move || {
        let sources = own.sources(None, ProjectConfigPolicy::UserOnly)?;
        let loaded = app::load_from(&sources, Load::Listing);
        let (sources, setup, set) = loaded.map_err(|error| failure(&error))?;
        let config = config(&set, &setup, &sources)?;
        let (settings, spent) = reflection::standing(&config).map_err(refused)?;
        let all = Arc::new(own.listing.all());
        Ok((ReflectionReport::new(settings, spent), all))
    })
    .await?;
    let reads = asked.cwds.into_iter().map(|cwd| {
        let (app, all) = (Arc::clone(&app), Arc::clone(&all));
        tokio::spawn(async move {
            let here = beside(move || app.reflected(&cwd, &all)).await.ok()??;
            Some(here.desk.report(&here.sessions).await)
        })
    });
    let reads: Vec<_> = reads.collect();
    for read in reads {
        // One project that cannot be read hides no other.
        let Ok(Some(found)) = read.await else {
            continue;
        };
        report.suggestions.extend(found.suggestions);
        report.later += found.later;
        report.memories.extend(found.memories);
        report.read.extend(found.read);
    }
    // Those that wait stay before the others, which have a day.
    let decided = |at: Option<i64>| at.map_or(i64::MIN, |at| -at);
    report
        .suggestions
        .sort_by_key(|one| decided(one.decided_at));
    report.memories.sort_by_key(|one| -one.at);
    report.read.sort_by_key(|one| -one.at);
    report.memories.truncate(LATEST);
    report.read.truncate(LATEST);
    Ok(report)
}

pub(super) async fn suggestion(app: Arc<App>, asked: ReadSuggestion) -> Result<SuggestionDetail> {
    let here = here(&app, asked.cwd).await?;
    let read = here.desk.read(&asked.id, &here.sessions).await;
    read.map_err(said)
}

pub(super) async fn decide(app: Arc<App>, asked: DecideSuggestion) -> Result<SuggestionDecided> {
    let here = here_to_change(&app, asked.cwd.clone()).await?;
    let start = async |new, task: String| app.library.start(new, &task).await;
    here.desk.decide(&asked, start).await.map_err(said)
}

pub(super) async fn pull(app: Arc<App>, asked: PullSuggestions) -> Result<SuggestionPull> {
    let here = here_to_change(&app, asked.cwd).await?;
    here.desk.pull(&asked.branch).await.map_err(said)
}

pub(super) async fn review(app: Arc<App>, asked: ReviewSuggestion) -> Result<EmptyResult> {
    let here = here_to_change(&app, asked.cwd).await?;
    beside(move || {
        let noted = here.desk.review(&asked.id, &asked.session);
        noted.map_err(said).map(|()| EmptyResult::new())
    })
    .await
}

/// The config of a project that no session is open in, for its owner.
struct OfSources(Sources);

impl OfSources {
    async fn with<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Sources) -> std::result::Result<T, ConfigError> + Send + 'static,
    ) -> servo_agent_plugin_sdk::Result<T> {
        let sources = self.0.clone();
        let done = tokio::task::spawn_blocking(move || work(&sources)).await;
        let done = done.map_err(|error| Error::Other(error.to_string()))?;
        done.map_err(|error| failed(app::fail_from(error)))
    }
}

#[async_trait]
impl ProjectConfig for OfSources {
    async fn draft_rule(
        &self,
        rule: &StricterRule,
    ) -> servo_agent_plugin_sdk::Result<Option<ConfigDraft>> {
        let rule = rule.clone();
        self.with(move |sources| servo_agent_core::draft_project_rule(sources, &rule))
            .await
    }

    async fn add_rule(
        &self,
        rule: &StricterRule,
        draft: &ConfigDraft,
    ) -> servo_agent_plugin_sdk::Result<bool> {
        let (rule, draft) = (rule.clone(), draft.clone());
        self.with(move |sources| servo_agent_core::add_project_rule(sources, &rule, &draft))
            .await
    }

    async fn draft_hook(
        &self,
        hook: &CommandHook,
    ) -> servo_agent_plugin_sdk::Result<Option<ConfigDraft>> {
        let hook = hook.clone();
        self.with(move |sources| servo_agent_core::draft_project_hook(sources, &hook))
            .await
    }

    async fn add_hook(
        &self,
        hook: &CommandHook,
        draft: &ConfigDraft,
    ) -> servo_agent_plugin_sdk::Result<bool> {
        let (hook, draft) = (hook.clone(), draft.clone());
        self.with(move |sources| servo_agent_core::add_project_hook(sources, &hook, &draft))
            .await
    }

    async fn write_part(
        &self,
        file: &Path,
        old: Option<&str>,
        new: &str,
    ) -> servo_agent_plugin_sdk::Result<bool> {
        let (file, old, new) = (file.to_path_buf(), old.map(str::to_owned), new.to_owned());
        self.with(move |sources| servo_agent_core::write_project_part(sources, &file, &old, &new))
            .await
    }

    async fn restore(
        &self,
        file: &Path,
        now: &str,
        was: Option<&str>,
    ) -> servo_agent_plugin_sdk::Result<bool> {
        let (file, now, was) = (file.to_path_buf(), now.to_owned(), was.map(str::to_owned));
        self.with(move |sources| {
            let store = TrustStore::for_env(&sources.env);
            let home = store
                .ok()
                .and_then(|store| Some(store.path().parent()?.to_path_buf()));
            let locks = home.unwrap_or_default().join(LOCKS_DIR);
            let now = Some(now);
            servo_agent_core::replace_file(Some(sources), &locks, &file, &now, was.as_deref())
        })
        .await
    }
}

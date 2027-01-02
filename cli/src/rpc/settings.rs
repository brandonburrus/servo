//! The owner's settings and a trusted project's, and what Servo says about itself.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde_json::Value;
use servo_agent_core::{
    ConfigError, LoadedConfig, ProjectConfigPolicy, ProjectContent, SessionStore, Sources,
    TrustError, TrustStore, approve_plugin_entry, load_app_config, load_permissions_config,
    plugin_config,
};
use servo_agent_plugin_mcp::{Resolved, resolve};
use servo_agent_plugin_sdk::protocol::rpc::{
    AddPrompt, AppSettings, Changelog, CheckStatus, DoctorCheck, DoctorReport, ListPrompts,
    ListSettings, ListThemes, Prompts, ReadAppSettings, ReadChangelog, ReadStorage, ReadUsage,
    RunDoctor, SetSetting, Settings, ThemeFiles, UnsetSetting,
};
use servo_agent_plugin_sdk::{
    ConfigChange, ConfigScope, EmptyResult, Error, ErrorCode, PermissionMode, RpcError,
    StorageAdmin as _, StorageReport, TrimReport, TrimRequest, UsageNews, UsageReport, Warning,
};

use super::workspaces::{Result, beside, whole};
use super::{App, failure, refusal};
use crate::app;
use crate::doctor::{self, Status};
use crate::manager::for_a_person;
use crate::verbs::{self, Load};
use crate::{config, plugins, storage, usage};

impl App {
    /// Where the config for `cwd` comes from, or for no project.
    pub(super) fn sources(
        &self,
        cwd: Option<&Path>,
        policy: ProjectConfigPolicy,
    ) -> Result<Sources> {
        let (cwd, policy) = match cwd {
            Some(cwd) => (whole(cwd)?, policy),
            None => (self.home.clone(), ProjectConfigPolicy::UserOnly),
        };
        app::sources_at(Some(&cwd), policy, self.projects.given()).map_err(|fail| failure(&fail))
    }

    /// The permission mode that a new session in `cwd` starts in, unless its config is broken.
    fn mode_in(&self, cwd: &Path) -> Option<PermissionMode> {
        let sources = self.sources(Some(cwd), ProjectConfigPolicy::IgnoreUntrusted);
        let (sources, _, set) = app::load_from(&sources.ok()?, Load::Listing).ok()?;
        let mut permissions = load_permissions_config(&sources).ok()?;
        if set.contributions().reviewers().is_empty() {
            permissions.without_reviewer();
        }
        Some(permissions.mode)
    }

    /// The project at `cwd`, which its owner trusts as it is.
    pub(super) fn sources_trusted(&self, cwd: Option<&Path>) -> Result<Sources> {
        let Some(cwd) = cwd else {
            let problem = "a project's settings are changed in one of its folders, and cwd is none";
            return Err(refusal(Error::Invalid(problem.into())));
        };
        for_a_person("a project's trust is not renewed").map_err(refusal)?;
        let sources = self.sources(Some(cwd), ProjectConfigPolicy::RequireTrust)?;
        let content = ProjectContent::resolve(&sources.cwd).map_err(distrusted)?;
        let store = TrustStore::for_env(&sources.env).map_err(distrusted)?;
        match store.status(&content).map_err(distrusted)? {
            true => Ok(sources),
            false => Err(RpcError::of(
                ErrorCode::Untrusted,
                format!("the project at {} is not trusted as it is", content.root()),
                "open a session there and answer the question about its trust",
            )),
        }
    }

    /// Set `key` in the project at `cwd`, or take it out.
    pub(super) fn change_project(
        &self,
        cwd: Option<&Path>,
        key: &str,
        value: Option<&Value>,
    ) -> Result<ConfigChange> {
        let sources = self.sources_trusted(cwd)?;
        let path = config::project_key(key, value.is_some()).map_err(|fail| failure(&fail))?;
        let servers = named_servers(&path, value);
        // One that was not approved is approved only with all of it, since the owner has
        // not said the rest.
        let approved: BTreeSet<String> = match servers.is_empty() {
            true => BTreeSet::new(),
            false => {
                let known = mcp_servers(&sources)?.servers.into_iter();
                let known = known.filter(|(_, entry)| entry.approved);
                known.map(|(name, _)| name).collect()
            }
        };
        let edit = servo_agent_core::edit_project_key(&sources, &path, value, |loaded| {
            let setup = loaded.prompt_setup();
            plugins::check_settings(&setup.plugins, &setup.runtime, &setup.pricing, &sources)
                .map_err(|error| {
                    let fail = app::fail_plugin(error);
                    ConfigError::global(fail.problem(), fail.hint())
                })
        });
        let edit = edit.map_err(|error| failure(&error.into()))?;
        // A nearer file can define a server of the same name, which the owner did not set.
        let written = edit.path.canonicalize().ok();
        let change = config::change(&path, edit);
        let whole = path.len() <= 3;
        let mut now = match servers.is_empty() {
            true => Resolved::default(),
            false => mcp_servers(&sources)?,
        };
        for name in servers {
            let Some(entry) = now.servers.remove(&name) else {
                continue;
            };
            let is_the_owners = written.is_some() && entry.file.canonicalize().ok() == written;
            if entry.scope == ConfigScope::Project
                && is_the_owners
                && (whole || approved.contains(&name))
            {
                approve_plugin_entry(&sources, "mcp", &name, &entry.def.definition_sha256())
                    .map_err(|error| failure(&error.into()))?;
            }
        }
        Ok(change)
    }
}

/// The MCP servers that setting `path` to `value` says something about.
fn named_servers(path: &[String], value: Option<&Value>) -> Vec<String> {
    let path: Vec<&str> = path.iter().map(String::as_str).collect();
    let block = match (path.as_slice(), value) {
        (["mcp", "servers", name, ..], _) => return vec![(*name).to_owned()],
        (["mcp", "servers"], Some(servers)) => Some(servers),
        (["mcp"], Some(block)) => block.get("servers"),
        _ => None,
    };
    let block = block.and_then(Value::as_object);
    block.map_or_else(Vec::new, |servers| servers.keys().cloned().collect())
}

/// The servers that a session in the project of `sources` would have.
fn mcp_servers(sources: &Sources) -> Result<Resolved> {
    let mut sources = sources.clone();
    let loaded = LoadedConfig::read_reviewed(&mut sources);
    let setup = loaded
        .map_err(|error| failure(&error.into()))?
        .prompt_setup();
    let host = app::host_context(&sources);
    resolve(&plugin_config(&setup.plugins, "mcp", &host))
        .map_err(|error| refusal(Error::Invalid(error.to_string())))
}

pub(super) async fn app(app: Arc<App>, asked: ReadAppSettings) -> Result<AppSettings> {
    beside(move || {
        let sources = app.sources(None, ProjectConfigPolicy::UserOnly)?;
        let read = load_app_config(&sources).map_err(|error| failure(&error.into()))?;
        Ok(
            AppSettings::new(read.bash_verbosity, read.transcript_verbosity)
                .with_permission_mode(asked.cwd.and_then(|cwd| app.mode_in(&cwd))),
        )
    })
    .await
}

pub(super) async fn list(app: Arc<App>, asked: ListSettings) -> Result<Settings> {
    beside(move || {
        let policy = ProjectConfigPolicy::IgnoreUntrusted;
        let sources = app.sources(asked.cwd.as_deref(), policy)?;
        let settings = config::settings(&sources).map_err(|fail| failure(&fail))?;
        let warnings = LoadedConfig::read(&sources).err().into_iter();
        let warnings = warnings
            .map(|error| Warning::new(app::fail_from(error.clone()).problem(), error.hint()));
        Ok(Settings::new(settings, warnings.collect()))
    })
    .await
}

pub(super) async fn themes(app: Arc<App>, _: ListThemes) -> Result<ThemeFiles> {
    beside(move || {
        let sources = app.sources(None, ProjectConfigPolicy::UserOnly)?;
        Ok(servo_agent_core::theme_files(&sources))
    })
    .await
}

pub(super) async fn set(app: Arc<App>, asked: SetSetting) -> Result<ConfigChange> {
    beside(move || match asked.scope {
        ConfigScope::Project => {
            app.change_project(asked.cwd.as_deref(), &asked.key, Some(&asked.value))
        }
        _ => {
            let sources = app::process_sources().map_err(|error| failure(&error.into()))?;
            let value = asked.value.to_string();
            config::set(&sources, &asked.key, &value, plugins::toggle)
                .map_err(|fail| failure(&fail))
        }
    })
    .await
}

pub(super) async fn unset(app: Arc<App>, asked: UnsetSetting) -> Result<ConfigChange> {
    beside(move || match asked.scope {
        ConfigScope::Project => app.change_project(asked.cwd.as_deref(), &asked.key, None),
        _ => {
            let sources = app::process_sources().map_err(|error| failure(&error.into()))?;
            config::unset(&sources, &asked.key, plugins::toggle).map_err(|fail| failure(&fail))
        }
    })
    .await
}

#[cfg(feature = "tui")]
pub(super) async fn prompts(app: Arc<App>, _: ListPrompts) -> Result<Prompts> {
    let kept = beside(move || servo_agent_tui::prompts(&app.home).map_err(unkept)).await?;
    Ok(Prompts::new(kept))
}

#[cfg(feature = "tui")]
pub(super) async fn add_prompt(app: Arc<App>, asked: AddPrompt) -> Result<EmptyResult> {
    beside(move || servo_agent_tui::add_prompt(&app.home, &asked.text).map_err(unkept)).await?;
    Ok(EmptyResult::new())
}

/// The surface that keeps a history is not in this build.
#[cfg(not(feature = "tui"))]
pub(super) async fn prompts(_: Arc<App>, _: ListPrompts) -> Result<Prompts> {
    Ok(Prompts::default())
}

#[cfg(not(feature = "tui"))]
pub(super) async fn add_prompt(_: Arc<App>, _: AddPrompt) -> Result<EmptyResult> {
    Ok(EmptyResult::new())
}

pub(super) async fn used(app: Arc<App>, asked: ReadUsage) -> Result<UsageReport> {
    beside(move || {
        let project = asked.cwd.as_deref();
        let sources = app.sources(project, ProjectConfigPolicy::IgnoreUntrusted)?;
        let (_, setup, set) =
            app::load_from(&sources, Load::Listing).map_err(|fail| failure(&fail))?;
        app::require_plugin(&set, verbs::BUDGETING).map_err(|fail| failure(&fail))?;
        let (tell, told) = std::sync::mpsc::channel();
        let store = SessionStore::new(&app.home);
        let stop = AtomicBool::new(false);
        usage::stream(&store, &setup.pricing, project, &stop, |news| {
            // Only the last of it says something, which a refusal is too.
            matches!(news, Ok(UsageNews::Read { .. })) || tell.send(news).is_ok()
        });
        match told.try_recv() {
            Ok(Ok(UsageNews::Report(report))) => Ok(report),
            Ok(Err(error)) => Err(refusal(error)),
            _ => Err(refusal(Error::Other("the usage was not added up".into()))),
        }
    })
    .await
}

pub(super) async fn stored(app: Arc<App>, _: ReadStorage) -> Result<StorageReport> {
    app.storage().storage().await.map_err(refusal)
}

pub(super) async fn trim(app: Arc<App>, asked: TrimRequest) -> Result<TrimReport> {
    app.storage().trim(asked).await.map_err(refusal)
}

impl App {
    fn storage(&self) -> storage::Admin {
        storage::Admin::new(self.projects.given().overrides.clone())
    }
}

pub(super) async fn examine(app: Arc<App>, asked: RunDoctor) -> Result<DoctorReport> {
    beside(move || {
        let policy = ProjectConfigPolicy::SkipUntrusted;
        let mut sources = app.sources(asked.cwd.as_deref(), policy)?;
        let report = doctor::examine(&mut sources);
        let checks = report.checks.into_iter().map(|check| {
            DoctorCheck::new(check.id, status(check.status), check.summary).with_hint(check.hint)
        });
        let checks = checks.collect();
        Ok(DoctorReport::new(
            report.version,
            status(report.status),
            checks,
        ))
    })
    .await
}

fn status(status: Status) -> CheckStatus {
    match status {
        Status::Pass => CheckStatus::Pass,
        Status::Warn => CheckStatus::Warn,
        Status::Fail => CheckStatus::Fail,
        Status::Skip => CheckStatus::Skip,
    }
}

pub(super) async fn changelog(_: Arc<App>, _: ReadChangelog) -> Result<Changelog> {
    #[cfg(feature = "tui")]
    let releases = servo_agent_tui::release_notes(crate::changelog::installed());
    #[cfg(not(feature = "tui"))]
    let releases = Vec::new();
    Ok(Changelog::new(releases))
}

#[cfg(feature = "tui")]
fn unkept(error: std::io::Error) -> RpcError {
    RpcError::of(
        ErrorCode::Other,
        format!("the prompt history could not be used: {error}"),
        "check the permissions of the file history in the Servo home",
    )
}

fn distrusted(error: TrustError) -> RpcError {
    failure(&app::fail_from(ConfigError::global(
        error.to_string(),
        error.hint(),
    )))
}

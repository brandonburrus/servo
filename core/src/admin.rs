//! Listing, validating, and toggling the build's plugins.
//!
//! The CLI and the terminal frontend both answer the same questions: which
//! plugins are installed, what each contributes, whether a plugin may be turned
//! off while this session is running, and how the user config changes. Keeping
//! those answers here is what stops the two surfaces from drifting.

use servo_agent_sdk::{
    HookListing, PluginAdornmentListing, PluginApply, PluginListing, PluginPromptListing,
    PluginRuntimeView, PluginStatusListing, PluginToggle,
};

use crate::config::{self, Sources, StoredKey};
use crate::plugins::{PluginError, PluginSet};

/// Every installed plugin, enabled or not, with its contributions.
///
/// Contributions belong to plugins whose registration is live; a disabled
/// plugin's listing is empty because it contributed nothing.
#[must_use]
pub fn listing(set: &PluginSet, required: &[&str]) -> Vec<PluginListing> {
    let mut rows: Vec<PluginListing> = set
        .installed()
        .iter()
        .map(|installed| {
            PluginListing::new(
                installed.manifest.id.to_string(),
                installed.manifest.version.to_string(),
                installed.manifest.description.to_string(),
            )
            .with_enabled(installed.enabled)
            .with_required(required.contains(&&*installed.manifest.id))
            .with_owns_frontend(set.owns_frontend(&installed.manifest.id))
        })
        .collect();
    let row_for = |rows: &mut Vec<PluginListing>, plugin: &str| -> Option<usize> {
        rows.iter().position(|row| row.id == plugin)
    };
    let contributions = set.contributions();
    for command in contributions.commands() {
        if let Some(index) = row_for(&mut rows, command.plugin()) {
            rows[index]
                .contributions
                .commands
                .push(command.spec().name.clone());
        }
    }
    for hook in contributions.hooks() {
        if let Some(index) = row_for(&mut rows, hook.plugin()) {
            rows[index].contributions.hooks.push(HookListing::new(
                hook.point().as_str().to_owned(),
                hook.phase().as_str().to_owned(),
            ));
        }
    }
    for prompt in contributions.prompts() {
        if let Some(index) = row_for(&mut rows, prompt.plugin()) {
            rows[index]
                .contributions
                .prompts
                .push(PluginPromptListing::new(
                    prompt.item().id().to_owned(),
                    prompt.item().order(),
                ));
        }
    }
    for frontend in contributions.frontends() {
        if let Some(index) = row_for(&mut rows, frontend.plugin()) {
            rows[index]
                .contributions
                .frontends
                .push(frontend.item().id().to_owned());
        }
    }
    for slash in contributions.slash_commands() {
        if let Some(index) = row_for(&mut rows, slash.plugin()) {
            rows[index]
                .contributions
                .slash_commands
                .push(slash.item().name().to_owned());
        }
    }
    for adornment in contributions.prompt_adornments() {
        if let Some(index) = row_for(&mut rows, adornment.plugin()) {
            rows[index]
                .contributions
                .prompt_adornments
                .push(PluginAdornmentListing::new(
                    adornment.item().id().to_owned(),
                    adornment.item().slot(),
                    adornment.item().order(),
                ));
        }
    }
    for store in contributions.secret_stores() {
        if let Some(index) = row_for(&mut rows, store.plugin()) {
            rows[index]
                .contributions
                .secret_stores
                .push(store.item().id().to_owned());
        }
    }
    for redactor in contributions.redactors() {
        if let Some(index) = row_for(&mut rows, redactor.plugin()) {
            rows[index]
                .contributions
                .redactors
                .push(redactor.item().id().to_owned());
        }
    }
    for executor in contributions.executors() {
        if let Some(index) = row_for(&mut rows, executor.plugin()) {
            rows[index]
                .contributions
                .executors
                .push(executor.item().id().to_owned());
        }
    }
    for provider in contributions.providers() {
        if let Some(index) = row_for(&mut rows, provider.plugin()) {
            rows[index]
                .contributions
                .providers
                .push(provider.item().api().to_owned());
        }
    }
    for provider in contributions.decision_providers() {
        if let Some(index) = row_for(&mut rows, provider.plugin()) {
            rows[index]
                .contributions
                .providers
                .push(provider.item().api().to_owned());
        }
    }
    for policy in contributions.context_policies() {
        if let Some(index) = row_for(&mut rows, policy.plugin()) {
            rows[index]
                .contributions
                .context_policies
                .push(policy.item().id().to_owned());
        }
    }
    for status in contributions.statuses() {
        if let Some(index) = row_for(&mut rows, status.plugin()) {
            rows[index]
                .contributions
                .statuses
                .push(PluginStatusListing::new(
                    status.item().id().to_owned(),
                    status.priority(),
                ));
        }
    }
    for source in contributions.dictations() {
        if let Some(index) = row_for(&mut rows, source.plugin()) {
            rows[index]
                .contributions
                .dictations
                .push(source.item().id().to_owned());
        }
    }
    for source in contributions.change_sources() {
        if let Some(index) = row_for(&mut rows, source.plugin()) {
            rows[index]
                .contributions
                .change_sources
                .push(source.item().id().to_owned());
        }
    }
    for source in contributions.spending_sources() {
        if let Some(index) = row_for(&mut rows, source.plugin()) {
            rows[index]
                .contributions
                .spending_sources
                .push(source.item().id().to_owned());
        }
    }
    for external in contributions.external_commands() {
        if let Some(index) = row_for(&mut rows, external.plugin()) {
            rows[index]
                .contributions
                .external_commands
                .push(external.item().spec.name.clone());
        }
    }
    rows
}

/// Look up one plugin's listing.
#[must_use]
pub fn row(set: &PluginSet, required: &[&str], id: &str) -> Option<PluginListing> {
    listing(set, required)
        .into_iter()
        .find(|plugin| plugin.id == id)
}

impl From<crate::config::ConfigError> for PluginError {
    fn from(error: crate::config::ConfigError) -> Self {
        let source = error.source().unwrap_or("the user config");
        Self::new(error.problem(), error.hint()).with_source(source)
    }
}

fn unknown(set: &PluginSet, id: &str) -> PluginError {
    let installed: Vec<&str> = set
        .installed()
        .iter()
        .map(|installed| &*installed.manifest.id)
        .collect();
    PluginError::new(
        format!("no plugin named {id} is installed"),
        format!("installed plugins: {}", installed.join(", ")),
    )
}

/// Why turning `id` off would break the running session, if it would.
fn refuse_disable(
    set: &PluginSet,
    id: &str,
    required: &[&str],
    runtime: &PluginRuntimeView,
    stored_key: Option<&StoredKey>,
) -> Result<(), PluginError> {
    if required.contains(&id) {
        return Err(PluginError::new(
            format!("the {id} plugin cannot be disabled"),
            "this build requires it to start; leave it enabled",
        ));
    }
    let contributions = set.contributions();
    if let Some(frontend) = contributions.frontends().iter().find(|frontend| {
        frontend.plugin() == id
            && runtime
                .active_frontend
                .as_deref()
                .is_some_and(|active| active == frontend.item().id())
    }) {
        return Err(PluginError::new(
            format!(
                "the {id} plugin supplies the active frontend {}",
                frontend.item().id()
            ),
            "start a different surface before disabling it",
        ));
    }
    if let Some(provider) = contributions.providers().iter().find(|provider| {
        provider.plugin() == id && runtime.provider_api.as_deref() == Some(provider.item().api())
    }) {
        return Err(PluginError::new(
            format!(
                "the {id} plugin provides the provider api {}, which this session is using",
                provider.item().api()
            ),
            format!(
                "switch the session's model away from {} before disabling {id}",
                provider.item().api()
            ),
        ));
    }
    if let Some(executor) = contributions.executors().iter().find(|executor| {
        executor.plugin() == id && runtime.executor.as_deref() == Some(executor.item().id())
    }) {
        return Err(PluginError::new(
            format!(
                "the {id} plugin provides the executor {}, which this session is using",
                executor.item().id()
            ),
            format!(
                "change sandbox.mode away from {} before disabling {id}",
                executor.item().id()
            ),
        ));
    }
    if let Some(key) = stored_key
        && let Some(store) = contributions
            .secret_stores()
            .iter()
            .find(|store| store.plugin() == id)
    {
        return Err(PluginError::new(
            format!(
                "the {id} plugin provides the secret store {}, which provider {} reads its key from",
                store.item().id(),
                key.provider
            ),
            format!(
                "replace the secret {} with providers.{}.api_key_env before disabling {id}",
                key.secret, key.provider
            ),
        ));
    }
    Ok(())
}

/// What a plugin enable/disable request names.
#[derive(Debug)]
pub struct ToggleRequest<'a> {
    /// The config sources the user file is read and written through.
    pub sources: &'a Sources,
    /// The plugin set loaded before the change.
    pub set: &'a PluginSet,
    /// The plugin id to toggle.
    pub id: &'a str,
    /// Whether the plugin should end up enabled.
    pub enabled: bool,
    /// Plugin ids this build requires.
    pub required: &'a [&'a str],
    /// What the running session currently depends on.
    pub runtime: &'a PluginRuntimeView,
    /// The provider in use that reads its key from the secret store, if any.
    pub stored_key: Option<&'a StoredKey>,
}

/// Enable or disable one installed plugin in the user config and report the
/// rebuilt contributions.
///
/// Validation happens before the file is touched: `validate` checks the candidate
/// plugin set and the configured provider/executor selections against each other.
/// It runs under the config lock and has to read the config itself, so that the
/// candidate it accepts includes every edit made before this one.
/// `reload` loads the plugin set again after the write; if it fails, the config
/// file has already changed and the error says so.
pub fn set_enabled<V, F>(
    request: ToggleRequest<'_>,
    validate: V,
    reload: F,
) -> Result<PluginToggle, PluginError>
where
    V: FnOnce() -> Result<(), PluginError>,
    F: FnOnce() -> Result<PluginSet, PluginError>,
{
    let ToggleRequest {
        sources,
        set,
        id,
        enabled,
        required,
        runtime,
        stored_key,
    } = request;
    let Some(current) = row(set, required, id) else {
        return Err(unknown(set, id));
    };
    if !enabled {
        refuse_disable(set, id, required, runtime, stored_key)?;
    }
    let edit = config::set_plugin_disabled_if(sources, id, !enabled, validate)?;
    let rebuilt = reload().map_err(|error| {
        PluginError::new(
            error.problem(),
            format!(
                "{} was written, but the plugin set did not load again: {}",
                edit.path.display(),
                error.hint()
            ),
        )
    })?;
    let plugin = row(&rebuilt, required, id).ok_or_else(|| {
        PluginError::new(
            format!("the {id} plugin disappeared after the config write"),
            format!("inspect {}", edit.path.display()),
        )
    })?;
    let apply = if plugin.apply() == PluginApply::NextSession
        || current.apply() == PluginApply::NextSession
    {
        PluginApply::NextSession
    } else {
        PluginApply::Reload
    };
    Ok(PluginToggle::new(plugin, apply)
        .with_config_path(Some(edit.path.display().to_string()))
        .with_changed(edit.changed))
}

/// The runtime view from a loaded config and plugin set.
#[must_use]
pub fn runtime_view(
    config: &crate::config::Config,
    set: &PluginSet,
    active_frontend: Option<&str>,
) -> PluginRuntimeView {
    runtime_view_parts(
        Some(&config.endpoint.api),
        Some(&config.sandbox.mode),
        set,
        active_frontend,
    )
}

/// The runtime view from the selected provider api and executor id, for callers
/// that can read the plugin set without a complete model configuration.
#[must_use]
pub fn runtime_view_parts(
    provider_api: Option<&str>,
    executor: Option<&str>,
    set: &PluginSet,
    active_frontend: Option<&str>,
) -> PluginRuntimeView {
    PluginRuntimeView::default()
        .with_active_frontend(active_frontend.map(str::to_owned))
        .with_provider_api(provider_api.map(str::to_owned))
        .with_executor(executor.map(str::to_owned))
        .with_context_policy(Some(set.context_policy().id().to_owned()))
}
#[cfg(test)]
mod tests;

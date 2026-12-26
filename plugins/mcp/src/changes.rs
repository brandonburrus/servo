//! What `/mcp` changes: the entries in config, and the session that is running by them.

use std::path::PathBuf;
use std::sync::Arc;

use servo_agent_sdk::{
    ConfigApplied, ConfigScope, Error, FrontendServices, PluginAdmin, Result, SecretsHandle,
    SessionHandle, SettingEdit, SettingEditReport,
};

use crate::admin;
use crate::config::{Resolved, ServerDef, anchor_paths};
use crate::error::McpError;
use crate::plugin::{Hub, Setup};
use crate::surface::forget_removed_login;

fn plugins(services: &dyn FrontendServices) -> Result<Arc<dyn PluginAdmin>> {
    services
        .plugins()
        .ok_or_else(|| Error::Invalid("This surface cannot change plugin settings".to_owned()))
}

/// Make `edit`, which the person asked for. A project they trust stays trusted with it.
pub(crate) async fn write(
    services: &dyn FrontendServices,
    edit: SettingEdit,
) -> Result<SettingEditReport> {
    let project = edit.scope == ConfigScope::Project;
    let edit = edit.with_keep_trust(project);
    plugins(services)?.edit_plugin_setting(&edit).await
}

/// Add `def` to a file of `scope`, and say which. One that is added to a project is approved
/// with it.
pub(crate) async fn add(
    services: &dyn FrontendServices,
    resolved: &Resolved,
    def: &ServerDef,
    scope: ConfigScope,
) -> Result<PathBuf> {
    let edit = admin::add_edit(resolved, def, scope).map_err(spoken)?;
    let report = write(services, edit).await?;
    if scope == ConfigScope::Project {
        let mut def = def.clone();
        anchor_paths(&mut def, &report.file);
        // The entry is written, and one that is not approved can still be reviewed.
        if let Err(error) = approve(services, &def).await {
            tracing::warn!(target: "servo_mcp", server = def.name, "not approved: {error}");
        }
    }
    Ok(report.file)
}

/// Let the project use the server that `def` is, exactly as it is.
pub(crate) async fn approve(services: &dyn FrontendServices, def: &ServerDef) -> Result<()> {
    plugins(services)?
        .approve_entry("mcp", &def.name, &def.definition_sha256())
        .await
}

/// Take a server out of the file that `scope` has it in, and forget its login when that was
/// its last definition. Says which file, and whether there was a login, which is another
/// matter than whether the server is gone.
pub(crate) async fn remove(
    services: &dyn FrontendServices,
    setup: &Setup,
    name: &str,
    scope: ConfigScope,
) -> Result<(PathBuf, Result<bool>)> {
    let edit = admin::remove_edit(&setup.resolved, name, scope).map_err(spoken)?;
    let report = write(services, edit.clone()).await?;
    let resolved = setup.resolved.clone();
    let forgot = with_secrets(&setup.secrets, move |secrets| {
        forget_removed_login(&resolved, &edit, secrets)
    });
    Ok((report.file, forgot.await))
}

/// Delete the login of a server, and say whether there was one.
pub(crate) async fn log_out(setup: &Setup, name: &str) -> Result<bool> {
    let (resolved, name) = (setup.resolved.clone(), name.to_owned());
    with_secrets(&setup.secrets, move |secrets| {
        admin::logout(&resolved, &name, secrets)
    })
    .await
}

/// `work` away from the async threads, because a keychain can wait on a prompt of the system.
pub(crate) async fn with_secrets<T: Send + 'static>(
    secrets: &SecretsHandle,
    work: impl FnOnce(&SecretsHandle) -> std::result::Result<T, McpError> + Send + 'static,
) -> Result<T> {
    let secrets = secrets.clone();
    tokio::task::spawn_blocking(move || work(&secrets))
        .await
        .map_err(|error| {
            Error::Other(format!(
                "the task that uses the secret store did not finish: {error}"
            ))
        })?
        .map_err(spoken)
}

/// Have the session run by the config as it is now. The servers whose entries did not change
/// go on running. Answers with what the session has now, or `None` while a turn that runs has
/// to end first.
pub(crate) async fn apply(
    setup: &Setup,
    hub: &Hub,
    session: &dyn SessionHandle,
) -> Result<Option<Arc<Setup>>> {
    hub.keep_running(true);
    match session.apply_config().await {
        Ok(ConfigApplied::Now(_)) => {
            let latest = hub.latest();
            if let Some(latest) = &latest {
                retire(setup, latest);
            }
            Ok(latest)
        }
        Ok(_) => Ok(None),
        Err(error) => {
            hub.keep_running(false);
            Err(error)
        }
    }
}

/// Stop the servers of `before` that `after` does not have, without waiting for them.
pub(crate) fn retire(before: &Setup, after: &Arc<Setup>) {
    let before = Arc::clone(&before.connections);
    let after = Arc::clone(&after.connections);
    tokio::spawn(async move { before.retire(&after).await });
}

/// A failure as one message. The plugin words its hints for the command line, where the fix
/// is a `servo mcp` command; here the same fix is the `/mcp` form of it.
pub(crate) fn spoken(error: McpError) -> Error {
    let hint = match error.hint().contains("servo mcp approve") {
        true => "open /mcp to review it".to_owned(),
        false => error.hint().replace("servo mcp ", "/mcp "),
    };
    Error::Invalid(format!("{} ({hint})", error.problem()))
}

//! The servers as an app shows them, which `servo rpc` asks for.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use servo_agent_plugin_sdk::protocol::rpc::{
    McpArgument, McpCheckState, McpChecked, McpPrompt, McpResource, McpServerInfo, McpServerState,
    McpServers, McpTool,
};
use servo_agent_plugin_sdk::{Confinement, SecretsHandle, Warning};
use tokio::sync::oneshot;

use crate::admin::{PROBE_TIMEOUT, in_use, login_by, page};
use crate::config::{Entry, Resolved, ServerDef, Transport};
use crate::connection::{Connections, Starter, Transports};
use crate::error::{Kind, McpError};
use crate::escape::escape_line;
use crate::oauth::credential_name;
use crate::offers::{Offers, Shelf};

/// Every definition in `resolved`, without starting a server or reading a secret.
///
/// A definition is as the file has it, so whoever shows it hides what in it is secret.
#[must_use]
pub fn listed(resolved: &Resolved, secrets: &SecretsHandle) -> McpServers {
    // Only the names, which no keychain asks the person about.
    let stored = secrets.store().and_then(|store| store.list().ok());
    let stored: BTreeSet<String> = (stored.into_iter().flatten())
        .map(|entry| entry.name)
        .collect();
    let mut servers = Vec::new();
    for (name, entry) in &resolved.servers {
        servers.push(in_effect(resolved, entry, &stored));
        let lost = resolved.shadowed.iter().filter(|lost| lost.name == *name);
        servers.extend(lost.map(|lost| {
            let state = McpServerState::Overridden;
            McpServerInfo::new(&lost.name, lost.scope, state)
                .with_file(Some(lost.file.clone()))
                .with_overridden_by(Some(lost.by.clone()))
                .with_fixed(lost.fixed)
        }));
    }
    let file = &resolved.project_file;
    let warnings = file.warnings.iter().chain(&resolved.left_out);
    let warnings = warnings.map(|it| Warning::new(&it.problem, &it.hint));
    McpServers::new(servers).with_warnings(warnings.collect())
}

fn in_effect(resolved: &Resolved, entry: &Entry, stored: &BTreeSet<String>) -> McpServerInfo {
    let def = &entry.def;
    let state = match (def.disabled, entry.approved) {
        (true, _) => McpServerState::Off,
        (_, false) => McpServerState::NeedsApproval,
        _ => McpServerState::On,
    };
    let offers = Shelf::new(resolved.cache_dir.as_deref(), def).offers();
    let remote = !matches!(def.transport, Transport::Stdio { .. });
    McpServerInfo::new(&def.name, entry.scope, state)
        .with_file((!entry.file.as_os_str().is_empty()).then(|| entry.file.clone()))
        .with_package(def.packaged.as_ref().map(|it| it.package.clone()))
        .with_fixed(entry.fixed || def.packaged.is_some())
        .with_signed_in(remote && stored.contains(&credential_name(&def.name)))
        .with_variables(def.variables())
        .with_definition(Some(def.to_json()))
        .with_prompts(prompts(&offers))
        .with_resources(resources(&offers))
}

fn prompts(offers: &Offers) -> Vec<McpPrompt> {
    let prompts = offers.prompts.iter().map(|prompt| {
        let arguments = prompt.arguments.iter();
        let arguments =
            arguments.map(|it| McpArgument::new(&it.name, &it.description, it.required));
        McpPrompt::new(&prompt.name, &prompt.description)
            .with_title(prompt.title.clone())
            .with_arguments(arguments.collect())
    });
    prompts.collect()
}

fn resources(offers: &Offers) -> Vec<McpResource> {
    let resources = offers.resources.iter();
    resources
        .map(|it| McpResource::new(&it.uri, it.label(), &it.description, it.template))
        .collect()
}

/// Start the server called `name`, ask what it offers, and stop it again.
///
/// With `def` that is the one tried, whether or not anything defines it, and nothing of what it
/// says is kept.
pub async fn checked(
    resolved: &Resolved,
    name: &str,
    def: Option<ServerDef>,
    secrets: &SecretsHandle,
    cwd: &Path,
    confinement: Option<Confinement>,
) -> Result<McpChecked, McpError> {
    let starter = Arc::new(Transports);
    check_over(resolved, (name, def), secrets, cwd, confinement, starter).await
}

async fn check_over(
    resolved: &Resolved,
    (name, def): (&str, Option<ServerDef>),
    secrets: &SecretsHandle,
    cwd: &Path,
    confinement: Option<Confinement>,
    starter: Arc<dyn Starter>,
) -> Result<McpChecked, McpError> {
    let mut alone = Resolved {
        project_root: resolved.project_root.clone(),
        lock_dir: resolved.lock_dir.clone(),
        pid_dir: resolved.pid_dir.clone(),
        ..Resolved::default()
    };
    let entry = match def {
        Some(def) => Entry {
            def: ServerDef {
                name: name.to_owned(),
                disabled: false,
                ..def
            },
            scope: servo_agent_plugin_sdk::ConfigScope::User,
            file: std::path::PathBuf::new(),
            default_cwd: Some(cwd.to_path_buf()),
            approved: true,
            given: None,
            fixed: false,
            // Another definition of a project's server is tried as that one runs.
            outside: resolved.servers.get(name).is_none_or(|it| it.outside),
        },
        None => {
            in_use(resolved, name)?;
            alone.cache_dir.clone_from(&resolved.cache_dir);
            resolved.servers[name].clone()
        }
    };
    if !entry.approved {
        let state = McpCheckState::NeedsApproval;
        return Ok(unready(state, &McpError::needs_approval(name)));
    }
    alone.servers.insert(name.to_owned(), entry);
    let connections = Connections::new(alone, secrets, starter);
    connections.called_from(cwd);
    connections.confine(move || confinement.clone());
    let server = connections.get(name).expect("it was just put there");
    let asked = tokio::time::timeout(PROBE_TIMEOUT, async {
        let tools = server.tools().await?;
        // Its tools are what a server is for, so it is ready without the rest.
        let offers = server.current_offers().await.unwrap_or_default();
        Ok((tools, offers))
    })
    .await;
    connections.shutdown().await;
    let asked = asked.unwrap_or_else(|_| {
        let limit = PROBE_TIMEOUT.as_secs();
        let problem = format!("it did not answer within {limit} seconds");
        Err(McpError::connect(name, problem))
    });
    Ok(match asked {
        Ok((tools, offers)) => {
            let tools = tools.iter().map(|tool| {
                McpTool::new(&*tool.name)
                    .with_title(tool.title.clone())
                    .with_description(tool.description.as_deref().map(str::to_owned))
            });
            McpChecked::new(McpCheckState::Ready)
                .with_tools(tools.collect())
                .with_prompts(prompts(&offers))
                .with_resources(resources(&offers))
        }
        Err(error) if error.kind() == Kind::NeedsLogin => {
            unready(McpCheckState::NeedsSignIn, &error)
        }
        Err(error) => unready(McpCheckState::Failed, &error),
    })
}

fn unready(state: McpCheckState, error: &McpError) -> McpChecked {
    McpChecked::new(state).with_problem(Some(Warning::new(error.problem(), error.hint())))
}

/// Sign in to the server called `name`. The address of the page goes to `opens`, for whoever
/// has a browser, and the scopes that were granted are the answer once the person is back.
pub async fn sign_in(
    resolved: &Resolved,
    name: &str,
    secrets: &SecretsHandle,
    opens: oneshot::Sender<String>,
) -> Result<Vec<String>, McpError> {
    let opens = Mutex::new(Some(opens));
    let open = |url: &str| {
        // Dropped without an address when that is none for a browser, so that nobody waits.
        let opens = opens.lock().unwrap_or_else(PoisonError::into_inner).take();
        let sent = opens.zip(page(url));
        sent.is_some_and(|(opens, page)| opens.send(page.into()).is_ok())
    };
    let scopes = login_by(resolved, name, secrets, &open, &|_| {}).await?;
    Ok(scopes.iter().map(|scope| escape_line(scope)).collect())
}

#[cfg(test)]
mod tests;

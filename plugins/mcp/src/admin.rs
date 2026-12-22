//! The operations behind `servo mcp` and `/mcp`, apart from how either prints them.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rmcp::model::Tool;
use serde_json::Value;
use servo_agent_sdk::{ConfigScope, SecretsHandle, SettingChange, SettingEdit};
use url::Url;

use crate::config::{Resolved, ServerDef, Transport};
use crate::connection::{Connections, Status, Transports};
use crate::error::McpError;
use crate::oauth::LoginPlan;

/// How long a listing waits for one server before reporting it as failed.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// How one configured server stands, as a listing shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowStatus {
    /// Connected, with this many tools.
    Ready {
        /// How many tools it offers.
        tools: usize,
    },
    /// The server wants a login that has not happened.
    NeedsLogin,
    /// The project defines it, but its exact definition is not approved.
    NeedsApproval,
    /// It could not be started or reached.
    Failed(String),
    /// A nearer file defines the same name, and this definition is not used.
    Shadowed {
        /// The file whose definition is in effect.
        by: PathBuf,
    },
}

impl RowStatus {
    /// The word `--json` uses: `ready`, `needs_login`, `needs_approval`, `failed`, or `shadowed`.
    #[must_use]
    pub fn word(&self) -> &'static str {
        match self {
            Self::Ready { .. } => "ready",
            Self::NeedsLogin => "needs_login",
            Self::NeedsApproval => "needs_approval",
            Self::Failed(_) => "failed",
            Self::Shadowed { .. } => "shadowed",
        }
    }
}

/// One line of a server listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// The server's name.
    pub name: String,
    /// `stdio`, `http`, or `sse`.
    pub transport: &'static str,
    /// Whether the definition is the user's or a project's.
    pub scope: ConfigScope,
    /// The file that defines it; empty when the settings did not come from a file.
    pub file: PathBuf,
    /// How it stands.
    pub status: RowStatus,
}

/// One tool a server offers.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolInfo {
    /// The tool's name.
    pub name: String,
    /// Its human title, when it has one.
    pub title: Option<String>,
    /// Its description.
    pub description: Option<String>,
    /// Its input JSON Schema.
    pub input_schema: Value,
}

impl ToolInfo {
    /// A tool as a server's connection describes it.
    pub fn from_tool(tool: &Tool) -> Self {
        Self {
            name: tool.name.to_string(),
            title: tool.title.clone(),
            description: tool.description.as_deref().map(str::to_owned),
            input_schema: Value::Object((*tool.input_schema).clone()),
        }
    }
}

/// Every server in effect, connected to and reported, then the definitions that lost.
///
/// Servers are probed together, each with a 10-second limit, and closed again before
/// this returns: a listing does not leave programs running.
pub async fn overview(resolved: &Resolved, secrets: &SecretsHandle, cwd: &Path) -> Vec<Row> {
    let connections = Connections::new(resolved.clone(), secrets, Arc::new(Transports));
    let rows = rows(&connections, resolved, cwd).await;
    connections.shutdown().await;
    rows
}

/// [`overview`] over connections that already exist, such as a session's.
pub(crate) async fn rows(connections: &Connections, resolved: &Resolved, cwd: &Path) -> Vec<Row> {
    let probes = connections.servers().map(|server| {
        let server = Arc::clone(server);
        let cwd = cwd.to_path_buf();
        async move {
            let status = tokio::time::timeout(PROBE_TIMEOUT, server.status(&cwd))
                .await
                .unwrap_or_else(|_| Status::Failed("it did not answer in time".to_owned()));
            let entry = server.entry();
            Row {
                name: entry.def.name.clone(),
                transport: entry.def.transport.kind(),
                scope: entry.scope,
                file: entry.file.clone(),
                status: match status {
                    Status::Ready { tools } => RowStatus::Ready { tools },
                    Status::NeedsLogin => RowStatus::NeedsLogin,
                    Status::NeedsApproval => RowStatus::NeedsApproval,
                    Status::Failed(problem) => RowStatus::Failed(problem),
                },
            }
        }
    });
    let mut rows = futures::future::join_all(probes).await;
    for lost in &resolved.shadowed {
        let transport = resolved
            .servers
            .get(&lost.name)
            .map_or("", |entry| entry.def.transport.kind());
        rows.push(Row {
            name: lost.name.clone(),
            transport,
            scope: lost.scope,
            file: lost.file.clone(),
            status: RowStatus::Shadowed {
                by: lost.by.clone(),
            },
        });
    }
    rows.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| shadow_rank(a).cmp(&shadow_rank(b)))
    });
    rows
}

fn shadow_rank(row: &Row) -> u8 {
    u8::from(matches!(row.status, RowStatus::Shadowed { .. }))
}

/// The tools of the server called `name`.
pub async fn tools(
    resolved: &Resolved,
    name: &str,
    secrets: &SecretsHandle,
    cwd: &Path,
) -> Result<Vec<ToolInfo>, McpError> {
    if !resolved.servers.contains_key(name) {
        return Err(unknown_server(resolved, name));
    }
    let connections = Connections::new(resolved.clone(), secrets, Arc::new(Transports));
    let server = connections.get(name).expect("the server was just found");
    let listed = server.tools(cwd).await;
    connections.shutdown().await;
    let mut tools: Vec<ToolInfo> = listed?.iter().map(ToolInfo::from_tool).collect();
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(tools)
}

/// The refusal for a server name nothing defines, with the names that are defined.
pub(crate) fn unknown_server(resolved: &Resolved, name: &str) -> McpError {
    let known: Vec<&str> = resolved.servers.keys().map(String::as_str).collect();
    let hint = if known.is_empty() {
        "no mcp servers are configured; add one with `servo mcp add`".to_owned()
    } else {
        format!("the configured servers are {}", known.join(", "))
    };
    McpError::usage(format!("there is no mcp server called `{name}`"), hint)
}

/// The config edit that adds `def` to a file of `scope`.
///
/// Refused when `resolved` already defines the name at that scope, so an add never
/// replaces an entry unseen; `servo mcp rm` it first.
pub fn add_edit(
    resolved: &Resolved,
    def: &ServerDef,
    scope: ConfigScope,
) -> Result<SettingEdit, McpError> {
    let existing = resolved
        .servers
        .get(&def.name)
        .map(|entry| (entry.scope, &entry.file))
        .into_iter()
        .chain(
            resolved
                .shadowed
                .iter()
                .filter(|lost| lost.name == def.name)
                .map(|lost| (lost.scope, &lost.file)),
        )
        .find(|(found, _)| *found == scope);
    if let Some((_, file)) = existing {
        let place = if file.as_os_str().is_empty() {
            "the config".to_owned()
        } else {
            file.display().to_string()
        };
        return Err(McpError::usage(
            format!(
                "the mcp server `{}` is already defined in {place}",
                def.name
            ),
            format!(
                "remove it first with `servo mcp rm {} --scope {}`",
                def.name,
                scope.as_str()
            ),
        ));
    }
    Ok(SettingEdit {
        plugin: "mcp".to_owned(),
        path: vec!["servers".to_owned(), def.name.clone()],
        change: SettingChange::Set(def.to_json()),
        scope,
        file: None,
    })
}

/// The config edit that removes the server called `name` from a file of `scope`.
///
/// For a project scope that is the nearest project file that defines it, and the
/// refusal names where the server is defined when `scope` does not hold it.
pub fn remove_edit(
    resolved: &Resolved,
    name: &str,
    scope: ConfigScope,
) -> Result<SettingEdit, McpError> {
    let defined: Vec<(ConfigScope, &PathBuf)> = resolved
        .servers
        .get(name)
        .map(|entry| (entry.scope, &entry.file))
        .into_iter()
        .chain(
            resolved
                .shadowed
                .iter()
                .filter(|lost| lost.name == name)
                .map(|lost| (lost.scope, &lost.file)),
        )
        .collect();
    // The nearest file is the last one read, and a winner is nearer than any loser.
    let found = defined
        .iter()
        .find(|(found, _)| *found == scope)
        .map(|(_, file)| (*file).clone());
    let Some(file) = found else {
        let hint = match defined.first() {
            Some((other, file)) => format!(
                "it is defined in the {} config{}; use `--scope {}`",
                other.as_str(),
                if file.as_os_str().is_empty() {
                    String::new()
                } else {
                    format!(" ({})", file.display())
                },
                other.as_str()
            ),
            None => "run `servo mcp ls` to see the configured servers".to_owned(),
        };
        return Err(McpError::usage(
            format!(
                "the mcp server `{name}` is not defined in the {} config",
                scope.as_str()
            ),
            hint,
        ));
    };
    Ok(SettingEdit {
        plugin: "mcp".to_owned(),
        path: vec!["servers".to_owned(), name.to_owned()],
        change: SettingChange::Remove,
        scope,
        file: (scope == ConfigScope::Project).then_some(file),
    })
}

/// Run the OAuth login for the server called `name` and return the scopes granted.
///
/// `announce` is told the authorization URL and anything else the person needs to see
/// while the flow waits. The browser is opened as well when the system can.
pub async fn login(
    resolved: &Resolved,
    name: &str,
    secrets: &SecretsHandle,
    announce: &(dyn Fn(&str) + Sync),
) -> Result<Vec<String>, McpError> {
    let entry = resolved
        .servers
        .get(name)
        .ok_or_else(|| unknown_server(resolved, name))?;
    if !entry.approved {
        return Err(McpError::needs_approval(name));
    }
    let (url, oauth) = match &entry.def.transport {
        Transport::Http { url, oauth, .. } | Transport::Sse { url, oauth, .. } => {
            (url, oauth.as_ref())
        }
        Transport::Stdio { .. } => {
            return Err(McpError::usage(
                format!("the mcp server `{name}` is a stdio server, which has no login"),
                "login applies to `http` and `sse` servers; a stdio server gets its credentials from `env`",
            ));
        }
    };
    let http =
        crate::http::oauth_http_client(url).map_err(|error| McpError::connect(name, error))?;
    let outcome = crate::oauth::login(LoginPlan {
        server: name,
        url,
        oauth,
        secrets,
        http,
        open_browser: &open_browser,
        announce,
    })
    .await?;
    Ok(outcome.scopes)
}

/// Ask the system to open `url` in the person's browser; whether it was asked.
///
/// The URL comes from a server's metadata, so only `http` and `https` are opened:
/// anything else handed to `open` could launch an application.
fn open_browser(url: &str) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let spawned = std::process::Command::new(program)
        .arg(parsed.as_str())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    match spawned {
        Ok(mut child) => {
            // Reaped on its own thread so a finished opener is not left a zombie.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            true
        }
        Err(_) => false,
    }
}

/// Delete the stored login for the server called `name`; whether there was one.
pub fn forget_login(name: &str, secrets: &SecretsHandle) -> Result<bool, McpError> {
    crate::oauth::forget(name, secrets)
}

#[cfg(test)]
mod tests;

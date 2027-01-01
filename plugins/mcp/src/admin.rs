//! The operations behind `servo mcp` and `/mcp`, apart from how either prints them.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rmcp::model::Tool;
use serde_json::Value;
use servo_agent_plugin_sdk::{ConfigScope, Confinement, SecretsHandle, SettingChange, SettingEdit};
use url::Url;

use crate::config::{self, Resolved, ServerDef, Transport};
use crate::connection::{Connections, Status, Transports};
use crate::error::{Kind, McpError};
use crate::oauth::LoginPlan;
use crate::packaged;
use crate::project_file;

/// How long a listing waits for one server before reporting it as failed.
pub(crate) const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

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
    /// Its entry turns it off.
    Disabled,
    /// A nearer file defines the same name, and this definition is not used.
    Shadowed {
        /// The file whose definition is in effect.
        by: PathBuf,
    },
}

impl RowStatus {
    /// The word `--json` uses: `ready`, `needs_login`, `needs_approval`, `failed`,
    /// `disabled`, or `shadowed`.
    #[must_use]
    pub fn word(&self) -> &'static str {
        match self {
            Self::Ready { .. } => "ready",
            Self::NeedsLogin => "needs_login",
            Self::NeedsApproval => "needs_approval",
            Self::Failed(_) => "failed",
            Self::Disabled => "disabled",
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
/// this returns: a listing does not leave programs running. Those of a project run in
/// `confinement`.
pub async fn overview(
    resolved: &Resolved,
    secrets: &SecretsHandle,
    cwd: &Path,
    confinement: Option<Confinement>,
) -> Vec<Row> {
    let connections = Connections::new(resolved.clone(), secrets, Arc::new(Transports));
    connections.called_from(cwd);
    connections.confine(move || confinement.clone());
    let rows = rows(&connections, resolved).await;
    connections.shutdown().await;
    rows
}

/// [`overview`] over connections that already exist, such as a session's.
pub(crate) async fn rows(connections: &Connections, resolved: &Resolved) -> Vec<Row> {
    let probes = connections.servers().map(|server| {
        let server = Arc::clone(server);
        async move {
            let status = tokio::time::timeout(PROBE_TIMEOUT, server.status())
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
    rows.extend(
        resolved
            .servers
            .values()
            .filter(|entry| entry.def.disabled)
            .map(|entry| Row {
                name: entry.def.name.clone(),
                transport: entry.def.transport.kind(),
                scope: entry.scope,
                file: entry.file.clone(),
                status: RowStatus::Disabled,
            }),
    );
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

/// The tools of the server called `name`. One of a project runs in `confinement`.
pub async fn tools(
    resolved: &Resolved,
    name: &str,
    secrets: &SecretsHandle,
    cwd: &Path,
    confinement: Option<Confinement>,
) -> Result<Vec<ToolInfo>, McpError> {
    in_use(resolved, name)?;
    let connections = Connections::new(resolved.clone(), secrets, Arc::new(Transports));
    connections.called_from(cwd);
    connections.confine(move || confinement.clone());
    let server = connections.get(name).expect("the server was just found");
    let listed = server.tools().await;
    connections.shutdown().await;
    let mut tools: Vec<ToolInfo> = listed?.iter().map(ToolInfo::from_tool).collect();
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(tools)
}

/// Refuse a server that nothing defines, or that its entry turns off.
pub(crate) fn in_use(resolved: &Resolved, name: &str) -> Result<(), McpError> {
    let Some(entry) = resolved.servers.get(name) else {
        return Err(unknown_server(resolved, name));
    };
    if entry.def.disabled {
        return Err(McpError::disabled(name, entry.scope.as_str()));
    }
    Ok(())
}

/// The refusal for a server name nothing defines, with the names that are defined.
pub(crate) fn unknown_server(resolved: &Resolved, name: &str) -> McpError {
    let known: Vec<&str> = resolved.servers.keys().map(String::as_str).collect();
    let problem = format!("there is no mcp server called {name}");
    if known.is_empty() {
        let hint = |command| format!("no mcp servers are configured; add one with {command}");
        return McpError::usage(problem, hint("servo mcp add")).in_session(hint("/mcp add"));
    }
    let known = format!("the configured servers are {}", known.join(", "));
    McpError::usage(problem, known)
}

/// The config edit that adds `def` to a file of `scope`.
///
/// Refused when `resolved` already defines the name at that scope, so an add never
/// replaces an entry unseen; `servo mcp rm` it first. One in a file that
/// Servo does not write is left there, and [`overridden`] says so.
pub fn add_edit(
    resolved: &Resolved,
    def: &ServerDef,
    scope: ConfigScope,
) -> Result<SettingEdit, McpError> {
    let existing = resolved
        .servers
        .get(&def.name)
        .filter(|entry| entry.given.is_none())
        .map(|entry| (entry.scope, &entry.file, entry.fixed))
        .into_iter()
        .chain(
            resolved
                .shadowed
                .iter()
                .filter(|lost| lost.name == def.name)
                .map(|lost| (lost.scope, &lost.file, lost.fixed)),
        )
        .find(|(found, _, fixed)| *found == scope && !fixed);
    if let Some((_, file, _)) = existing {
        let place = if file.as_os_str().is_empty() {
            "the config".to_owned()
        } else {
            file.display().to_string()
        };
        let remove = format!("mcp rm {} --scope {}", def.name, scope.as_str());
        return Err(McpError::usage(
            format!("the mcp server {} is already defined in {place}", def.name),
            format!("remove it first with servo {remove}"),
        )
        .in_session(format!("remove it first with /{remove}")));
    }
    config::check_for(def, scope)?;
    let mut entry = def.to_json();
    if def.disabled {
        entry["disabled"] = Value::Bool(true);
    }
    Ok(SettingEdit::new(
        "mcp",
        vec!["servers".to_owned(), def.name.clone()],
        SettingChange::Set(entry),
        scope,
    ))
}

/// The project's file of another tool, or the user config that tools share, when it defines `name`. A
/// definition in any config that Servo writes is used instead of that one.
#[must_use]
pub fn overridden<'a>(resolved: &'a Resolved, name: &str) -> Option<&'a Path> {
    project_file::definition(resolved, name)
}

/// The file of `scope` that defines `name`, and whether that entry is turned off.
///
/// For a project scope that is the nearest project file that defines it, and the
/// refusal names where the server is defined when `scope` does not hold it.
fn defined_in(
    resolved: &Resolved,
    name: &str,
    scope: ConfigScope,
) -> Result<(PathBuf, bool), McpError> {
    packaged::refuse_change(resolved, name)?;
    let winner = resolved
        .servers
        .get(name)
        .map(|entry| ((entry.scope, &entry.file, entry.def.disabled), entry.fixed));
    let losers = resolved
        .shadowed
        .iter()
        .rev()
        .filter(|lost| lost.name == name)
        .map(|lost| ((lost.scope, &lost.file, lost.disabled), lost.fixed));
    // A winner is nearer than any loser, and a later loser nearer than an earlier one.
    let (fixed, defined): (Vec<_>, Vec<_>) = winner
        .into_iter()
        .chain(losers)
        .partition(|(_, fixed)| *fixed);
    if let (Some(((scope, file, _), _)), true) = (fixed.first(), defined.is_empty()) {
        return Err(project_file::refusal(name, *scope, file));
    }
    let defined: Vec<_> = defined.into_iter().map(|(found, _)| found).collect();
    if let Some((_, file, disabled)) = defined.iter().find(|(found, ..)| *found == scope) {
        return Ok(((*file).clone(), *disabled));
    }
    let hint = match defined.first() {
        Some((other, file, _)) => format!(
            "it is defined in the {} config{}; use --scope {}",
            other.as_str(),
            if file.as_os_str().is_empty() {
                String::new()
            } else {
                format!(" ({})", file.display())
            },
            other.as_str()
        ),
        None => "run servo mcp ls to see the configured servers".to_owned(),
    };
    let error = McpError::usage(
        format!(
            "the mcp server {name} is not defined in the {} config",
            scope.as_str()
        ),
        hint,
    );
    Err(match defined.is_empty() {
        true => error.in_session("run /mcp ls to see the configured servers"),
        false => error,
    })
}

/// What turning a server off or on does.
#[derive(Clone, Debug)]
pub struct Toggle {
    /// The edit to make, or `None` when the entry is already that way.
    pub edit: Option<SettingEdit>,
    /// The file that holds the entry.
    pub file: PathBuf,
    /// The nearer file whose definition is the one in effect, when it is not this.
    pub shadowed_by: Option<PathBuf>,
}

/// Turn the server called `name` off or on in a file of `scope`.
pub fn toggle_edit(
    resolved: &Resolved,
    name: &str,
    scope: ConfigScope,
    disabled: bool,
) -> Result<Toggle, McpError> {
    let (file, was) = defined_in(resolved, name, scope)?;
    let edit = (was != disabled).then(|| {
        let change = match disabled {
            true => SettingChange::Set(Value::Bool(true)),
            false => SettingChange::Remove,
        };
        let path = ["servers", name, "disabled"].map(str::to_owned).to_vec();
        SettingEdit::new("mcp", path, change, scope)
            .with_file((scope == ConfigScope::Project).then(|| file.clone()))
    });
    let shadowed_by = resolved
        .servers
        .get(name)
        .filter(|entry| entry.file != file)
        .map(|entry| entry.file.clone());
    Ok(Toggle {
        edit,
        file,
        shadowed_by,
    })
}

/// The config edit that removes the server called `name` from a file of `scope`.
pub fn remove_edit(
    resolved: &Resolved,
    name: &str,
    scope: ConfigScope,
) -> Result<SettingEdit, McpError> {
    let (file, _) = defined_in(resolved, name, scope)?;
    Ok(SettingEdit::new(
        "mcp",
        vec!["servers".to_owned(), name.to_owned()],
        SettingChange::Remove,
        scope,
    )
    .with_file((scope == ConfigScope::Project).then_some(file)))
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
    login_by(resolved, name, secrets, &open_browser, announce).await
}

/// [`login`] with `open_browser` to take the address, and to say whether it did.
pub async fn login_by(
    resolved: &Resolved,
    name: &str,
    secrets: &SecretsHandle,
    open_browser: &(dyn Fn(&str) -> bool + Sync),
    announce: &(dyn Fn(&str) + Sync),
) -> Result<Vec<String>, McpError> {
    in_use(resolved, name)?;
    let entry = &resolved.servers[name];
    if !entry.approved {
        return Err(McpError::needs_approval(name));
    }
    let def = entry.def.filled()?;
    let (url, oauth) = match &def.transport {
        Transport::Http { url, oauth, .. } | Transport::Sse { url, oauth, .. } => {
            (url.ready(name)?, oauth.as_ref())
        }
        Transport::Stdio { .. } => {
            return Err(McpError::usage(
                format!("the mcp server {name} is a stdio server, which has no login"),
                "login applies to http and sse servers; a stdio server gets its credentials from env",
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
        open_browser,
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
    let Some(parsed) = page(url) else {
        return false;
    };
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

/// `url` as an address that a browser may be given.
pub(crate) fn page(url: &str) -> Option<Url> {
    let parsed = Url::parse(url).ok()?;
    matches!(parsed.scheme(), "http" | "https").then_some(parsed)
}

/// Delete the stored login of the configured server called `name` and keep its entry;
/// whether there was one.
///
/// It applies to a server that is off or not approved too: a login can outlive both.
pub fn logout(resolved: &Resolved, name: &str, secrets: &SecretsHandle) -> Result<bool, McpError> {
    let Some(entry) = resolved.servers.get(name) else {
        return Err(unknown_server(resolved, name));
    };
    // Never logged in to, so a locked keychain is not asked.
    if matches!(entry.def.transport, Transport::Stdio { .. }) {
        return Ok(false);
    }
    if secrets.store().is_none() {
        return Err(McpError::new(
            Kind::Config,
            format!(
                "the login of the mcp server {name} cannot be looked for: this build has no secret store"
            ),
            "enable the secrets plugin, then log out again",
        ));
    }
    forget_login(name, secrets)
}

/// Delete the stored login for the server called `name`; whether there was one.
pub fn forget_login(name: &str, secrets: &SecretsHandle) -> Result<bool, McpError> {
    crate::oauth::forget(name, secrets)
}

#[cfg(test)]
mod tests;

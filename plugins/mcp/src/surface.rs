//! What `servo mcp` and `/mcp` share: the flags `add` takes, how a server's status
//! and tools are worded, and what a login or a removal leaves behind.

use std::result::Result as StdResult;

use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::{ConfigScope, SecretsHandle, SettingEdit};

use crate::admin::{self, RowStatus, ToolInfo};
use crate::config::{Resolved, ServerDef, Transport, parse_server};
use crate::error::McpError;
use crate::escape::{escape, escape_line, flatten};

/// Every flag `add` takes, for the message that refuses one it does not.
pub(crate) const ADD_FLAGS: &str = "--scope, --description, --type, --url, --insecure, --env, --env-secret, \
    --header, --header-secret, --oauth-client-id, --oauth-client-secret, --oauth-scope, \
    --oauth-callback-port";

/// The scope a flag names: `user` or `project`.
pub fn parse_scope(value: &str) -> Result<ConfigScope, McpError> {
    match value {
        "user" => Ok(ConfigScope::User),
        "project" => Ok(ConfigScope::Project),
        other => Err(McpError::usage(
            format!("{other} is not a scope"),
            "the scopes are user and project",
        )),
    }
}

/// What `servo mcp add` and `/mcp add` collect from their flags, before it becomes a
/// server definition.
///
/// Both surfaces tokenize differently (one reads `argv`, the other a typed line) and
/// feed the same flags in here, so the flag vocabulary, the `KEY=VALUE` rule, and the
/// entry that gets written cannot drift apart.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AddRequest {
    name: String,
    scope: Option<ConfigScope>,
    description: Option<String>,
    kind: Option<String>,
    url: Option<String>,
    insecure: Option<bool>,
    env: Map<String, Value>,
    headers: Map<String, Value>,
    oauth_client_id: Option<String>,
    oauth_client_secret: Option<String>,
    oauth_scopes: Vec<String>,
    oauth_callback_port: Option<u16>,
    program: Vec<String>,
}

impl AddRequest {
    /// A request to add the server called `name`, with nothing else decided yet.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    /// Take one `--flag value` pair. `flag` is the name without its dashes.
    pub fn flag(&mut self, flag: &str, value: &str) -> Result<(), McpError> {
        match flag {
            "scope" => once(&mut self.scope, flag, parse_scope(value)?),
            "description" => once(&mut self.description, flag, value.to_owned()),
            "type" => {
                if !matches!(value, "stdio" | "http" | "sse") {
                    return Err(McpError::usage(
                        format!("--type {value} is not a transport"),
                        "the types are stdio, http (Streamable HTTP), and sse (legacy HTTP+SSE)",
                    ));
                }
                once(&mut self.kind, flag, value.to_owned())
            }
            "url" => once(&mut self.url, flag, value.to_owned()),
            "insecure" => {
                let insecure = match value {
                    "true" => true,
                    "false" => false,
                    _ => {
                        return Err(McpError::usage(
                            format!("--insecure {value} is not true or false"),
                            "write --insecure, or --insecure=false to keep it off",
                        ));
                    }
                };
                once(&mut self.insecure, flag, insecure)
            }
            "env" => pair(&mut self.env, flag, value, "KEY=VALUE", Value::String),
            "env-secret" => pair(&mut self.env, flag, value, "KEY=SECRET", secret_reference),
            "header" => pair(&mut self.headers, flag, value, "NAME=VALUE", Value::String),
            "header-secret" => pair(
                &mut self.headers,
                flag,
                value,
                "NAME=SECRET",
                secret_reference,
            ),
            "oauth-client-id" => once(&mut self.oauth_client_id, flag, value.to_owned()),
            "oauth-client-secret" => once(&mut self.oauth_client_secret, flag, value.to_owned()),
            "oauth-scope" => {
                self.oauth_scopes.push(value.to_owned());
                Ok(())
            }
            "oauth-callback-port" => {
                let port = value.parse::<u16>().map_err(|_| {
                    McpError::usage(
                        format!("--oauth-callback-port {value} is not a port number"),
                        "use a port from 1024 to 65535",
                    )
                })?;
                once(&mut self.oauth_callback_port, flag, port)
            }
            other => Err(unknown_flag(&format!("--{other}"), "add", ADD_FLAGS)),
        }
    }

    /// The program and its arguments, as written after `--`.
    pub fn program(&mut self, argv: Vec<String>) {
        self.program = argv;
    }

    /// The validated definition, and the scope to write it to.
    ///
    /// The entry is parsed as config is when it is read back, and [`admin::add_edit`] checks it
    /// once more for the scope, so nothing is
    /// written that the plugin would refuse to load. Every flag that was given is put
    /// in the entry, so a flag for the other transport is refused by the config's own
    /// rules rather than by a second set kept here.
    pub fn build(self) -> Result<(ServerDef, ConfigScope), McpError> {
        let kind = self
            .kind
            .clone()
            .unwrap_or_else(|| if self.url.is_some() { "http" } else { "stdio" }.to_owned());
        if kind == "stdio" && self.program.is_empty() {
            return Err(McpError::usage(
                "a stdio server needs a program to start",
                "write it after --, such as add github -- github-mcp-server stdio",
            ));
        }
        if kind != "stdio" && self.url.is_none() {
            return Err(McpError::usage(
                format!("--type {kind} needs --url"),
                "give the server's address, such as --url https://example.com/mcp",
            ));
        }
        let mut entry = Map::new();
        if kind != "stdio" || self.kind.is_some() {
            entry.insert("type".into(), Value::String(kind));
        }
        if let Some(url) = self.url {
            entry.insert("url".into(), Value::String(url));
        }
        if let Some(insecure) = self.insecure {
            entry.insert("insecure".into(), Value::Bool(insecure));
        }
        if let Some((command, args)) = self.program.split_first() {
            entry.insert("command".into(), Value::String(command.clone()));
            if !args.is_empty() {
                entry.insert("args".into(), json!(args));
            }
        }
        if !self.env.is_empty() {
            entry.insert("env".into(), Value::Object(self.env));
        }
        if !self.headers.is_empty() {
            entry.insert("headers".into(), Value::Object(self.headers));
        }
        let mut oauth = Map::new();
        if let Some(client_id) = self.oauth_client_id {
            oauth.insert("client_id".into(), Value::String(client_id));
        }
        if let Some(secret) = self.oauth_client_secret {
            oauth.insert("client_secret".into(), secret_reference(secret));
        }
        if !self.oauth_scopes.is_empty() {
            oauth.insert("scopes".into(), json!(self.oauth_scopes));
        }
        if let Some(port) = self.oauth_callback_port {
            oauth.insert("callback_port".into(), json!(port));
        }
        if !oauth.is_empty() {
            entry.insert("oauth".into(), Value::Object(oauth));
        }
        if let Some(description) = self.description {
            entry.insert("description".into(), Value::String(description));
        }
        let def = parse_server(&self.name, &Value::Object(entry), "")?;
        Ok((def, self.scope.unwrap_or(ConfigScope::User)))
    }
}

/// The definition of the one server in `text`, for `servo mcp add-json`.
///
/// `text` is one server's object, or the `mcpServers` object a server's documentation
/// shows, whose name is used when `name` gives none. The entry is checked as config is,
/// so a field Servo does not have is refused rather than dropped.
pub fn server_from_json(name: Option<&str>, text: &str) -> Result<ServerDef, McpError> {
    const FORM: &str = "pass an object such as { \"command\": \"npx\", \"args\": [\"-y\", \"some-server\"] }, \
         quoted whole for the shell, or - to read it from standard input";
    let not_an_object = || McpError::usage("the server's JSON is not an object", FORM);
    let value: Value = serde_json::from_str(text).map_err(|error| {
        McpError::usage(format!("the server's JSON cannot be read: {error}"), FORM)
    })?;
    let Value::Object(mut object) = value else {
        return Err(not_an_object());
    };
    let mut written = None;
    if let Some(servers) = object.remove("mcpServers") {
        if let Some(key) = object.keys().next() {
            return Err(McpError::usage(
                format!(
                    "{} stands beside mcpServers, and Servo does not have it",
                    escape_line(key)
                ),
                "pass the mcpServers object alone",
            ));
        }
        let Value::Object(servers) = servers else {
            return Err(McpError::usage(
                "mcpServers is not an object of servers by name",
                "write \"mcpServers\": { \"name\": { ... } }",
            ));
        };
        let names: Vec<String> = servers.keys().map(|name| escape_line(name)).collect();
        if names.len() > 1 {
            return Err(McpError::usage(
                format!("the JSON has {} servers: {}", names.len(), names.join(", ")),
                "add one at a time, each from an mcpServers object that holds it alone",
            ));
        }
        let Some((key, server)) = servers.into_iter().next() else {
            return Err(McpError::usage("mcpServers holds no server", FORM));
        };
        let Value::Object(server) = server else {
            return Err(not_an_object());
        };
        written = Some(key);
        object = server;
    }
    let Some(name) = name.or(written.as_deref()) else {
        return Err(McpError::usage(
            "the JSON does not name the server",
            "put a name before it, as in servo mcp add-json github '{ ... }'",
        )
        .in_session("write it as the value of its name"));
    };
    // As `add --url` does, because much documentation gives a URL alone.
    if object.contains_key("url") && !object.contains_key("type") {
        object.insert("type".into(), Value::String("http".into()));
    }
    parse_server(name, &Value::Object(object), "")
}

pub(crate) fn unknown_flag(shown: &str, form: &str, flags: &str) -> McpError {
    McpError::usage(
        format!("{shown} is not a flag {form} takes"),
        format!("the flags are {flags}"),
    )
}

/// A reference to a stored secret, which is all a config file may hold of one.
fn secret_reference(name: String) -> Value {
    json!({ "secret": name })
}

/// Set a flag that may be given once.
pub(crate) fn once<T>(slot: &mut Option<T>, flag: &str, value: T) -> Result<(), McpError> {
    if slot.is_some() {
        return Err(McpError::usage(
            format!("--{flag} was given twice"),
            "give it once",
        ));
    }
    *slot = Some(value);
    Ok(())
}

/// Add one `KEY=VALUE` flag to a map, splitting at the first `=` so a value may hold more.
fn pair(
    map: &mut Map<String, Value>,
    flag: &str,
    text: &str,
    shape: &str,
    make: fn(String) -> Value,
) -> Result<(), McpError> {
    let Some((key, value)) = text.split_once('=').filter(|(key, _)| !key.is_empty()) else {
        return Err(McpError::usage(
            format!("--{flag} {text} is not {shape}"),
            format!("write --{flag} {shape}"),
        ));
    };
    if map.contains_key(key) {
        return Err(McpError::usage(
            format!("{key} was given twice"),
            format!("--{flag} names each key once, across --{flag} and its secret form"),
        ));
    }
    map.insert(key.to_owned(), make(value.to_owned()));
    Ok(())
}

/// Delete the stored login of the server `edit` removed, when no other file still
/// defines it; whether a login was deleted.
///
/// A server defined in two files keeps its login while either remains, because the
/// remaining definition may be the same server and would ask for a login all over again.
pub fn forget_removed_login(
    resolved: &Resolved,
    edit: &SettingEdit,
    secrets: &SecretsHandle,
) -> StdResult<bool, McpError> {
    let [_, name] = edit.path.as_slice() else {
        return Ok(false);
    };
    let winner_is_stdio = resolved
        .servers
        .get(name)
        .is_some_and(|entry| matches!(entry.def.transport, Transport::Stdio { .. }));
    let winner = resolved
        .servers
        .get(name)
        .map(|entry| (entry.scope, &entry.file));
    let losers = resolved
        .shadowed
        .iter()
        .filter(|lost| lost.name == *name)
        .map(|lost| (lost.scope, &lost.file));
    // The user has more than one file, and an edit of theirs is of only one of them.
    let (of_the_user, of_projects): (Vec<_>, Vec<_>) = winner
        .into_iter()
        .chain(losers)
        .partition(|(scope, _)| *scope == ConfigScope::User);
    let own = usize::from(edit.scope == ConfigScope::User);
    let remains = of_the_user.len() > own
        || of_projects
            .iter()
            .any(|(scope, file)| *scope != edit.scope || edit.file.as_ref() != Some(*file));
    if remains {
        return Ok(false);
    }
    // Only a remote server is ever logged in to, so a stdio server has nothing stored
    // and the store is not asked: a keychain that is locked or missing is no reason for
    // removing a local program to fail.
    if winner_is_stdio {
        return Ok(false);
    }
    admin::forget_login(name, secrets)
}

/// What a finished login says.
pub fn login_report(name: &str, scopes: &[String]) -> String {
    let mut text = format!("Logged in to {}", escape_line(name));
    if !scopes.is_empty() {
        let scopes: Vec<String> = scopes.iter().map(|scope| escape_line(scope)).collect();
        text.push_str(&format!("\n\nGranted scopes: {}", scopes.join(", ")));
    }
    text
}

/// What a finished logout says; `was` is whether there was a login to delete.
pub fn logout_report(name: &str, was: bool) -> String {
    let name = escape_line(name);
    if !was {
        return format!("{name} has no stored login");
    }
    format!(
        "Logged out of {name}: its stored login is deleted, and its entry is kept\n\n\
         The service may still list the access it gave Servo. Only the service can revoke \
         that, in its own settings"
    )
}

/// The widest a status reason or a tool description gets in a listing, in characters.
const CELL_WIDTH: usize = 100;

/// Everything of a definition that an approval covers, one line for each, with every
/// value written out. It is for whoever approves the server.
#[must_use]
pub fn definition_text(def: &ServerDef) -> String {
    let mut text = String::new();
    let mut last = String::new();
    for (name, value) in crate::screen::definition(def, true) {
        let name = if name.is_empty() { last } else { name };
        text.push_str(&format!("  {name}: {value}\n"));
        last = name;
    }
    text
}

/// How a listing words a row's status: `ready`, `needs login`, `failed: <reason>`, or
/// `shadowed by <file>`.
///
/// A failure reason can carry a server's whole stderr tail, so it is flattened to one
/// line and cut: a listing is a table, and one long cell would push every column after
/// it off the screen. `--json` and `tools <name>` carry the reason in full.
pub fn status_text(status: &RowStatus) -> String {
    match status {
        RowStatus::Ready { .. } => "ready".to_owned(),
        RowStatus::NeedsLogin => "needs login".to_owned(),
        RowStatus::NeedsApproval => "needs approval".to_owned(),
        RowStatus::Disabled => "disabled".to_owned(),
        RowStatus::Failed(reason) => {
            let flat = flatten(reason);
            format!("failed: {}", escape(&fit(&flat)))
        }
        RowStatus::Shadowed { by } => {
            format!("shadowed by {}", crate::screen::place(by))
        }
    }
}

/// One line per tool: its name, two spaces, then the first line of its description cut
/// to fit, the way `mcp-<server>` lists them.
pub fn tool_listing(tools: &[ToolInfo]) -> String {
    crate::render::tool_lines(
        tools
            .iter()
            .map(|tool| (tool.name.as_str(), tool.description.as_deref())),
    )
}

/// `text` as it is, or cut to [`CELL_WIDTH`] characters with an ellipsis.
fn fit(text: &str) -> String {
    if text.chars().count() <= CELL_WIDTH {
        return text.to_owned();
    }
    let head: String = text.chars().take(CELL_WIDTH - 3).collect();
    format!("{}...", head.trim_end())
}

#[cfg(test)]
mod tests;

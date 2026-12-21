//! `/mcp`, and the parts of `servo mcp add` that both surfaces share.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::result::Result as StdResult;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use rmcp::model::Tool;
use serde_json::{Map, Value, json};
use servo_agent_sdk::{
    ConfigScope, Error, FrontendServices, Result, SecretsHandle, SessionHandle, SettingEdit,
    SlashCommand,
};

use crate::admin::{self, Row, RowStatus, ToolInfo};
use crate::config::{Resolved, ServerDef, Transport, parse_server};
use crate::connection::Connections;
use crate::error::McpError;
use crate::escape::{escape, escape_line, flatten};

/// Every flag `add` takes, for the message that refuses one it does not.
const ADD_FLAGS: &str = "--scope, --description, --type, --url, --insecure, --env, --env-secret, \
    --header, --header-secret, --oauth-client-id, --oauth-client-secret, --oauth-scope, \
    --oauth-callback-port";

/// The scope a flag names: `user` or `project`.
pub fn parse_scope(value: &str) -> Result<ConfigScope, McpError> {
    match value {
        "user" => Ok(ConfigScope::User),
        "project" => Ok(ConfigScope::Project),
        other => Err(McpError::usage(
            format!("`{other}` is not a scope"),
            "the scopes are `user` and `project`",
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
                        format!("`--type {value}` is not a transport"),
                        "the types are `stdio`, `http` (Streamable HTTP), and `sse` (legacy HTTP+SSE)",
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
                            format!("`--insecure {value}` is not true or false"),
                            "write `--insecure`, or `--insecure=false` to keep it off",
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
                        format!("`--oauth-callback-port {value}` is not a port number"),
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
    /// The entry is parsed exactly as config is when it is read back, so nothing is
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
                "write it after `--`, such as `add github -- github-mcp-server stdio`",
            ));
        }
        if kind != "stdio" && self.url.is_none() {
            return Err(McpError::usage(
                format!("`--type {kind}` needs `--url`"),
                "give the server's address, such as `--url https://example.com/mcp`",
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

fn unknown_flag(shown: &str, form: &str, flags: &str) -> McpError {
    McpError::usage(
        format!("`{shown}` is not a flag `{form}` takes"),
        format!("the flags are {flags}"),
    )
}

/// A reference to a stored secret, which is all a config file may hold of one.
fn secret_reference(name: String) -> Value {
    json!({ "secret": name })
}

/// Set a flag that may be given once.
fn once<T>(slot: &mut Option<T>, flag: &str, value: T) -> Result<(), McpError> {
    if slot.is_some() {
        return Err(McpError::usage(
            format!("`--{flag}` was given twice"),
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
            format!("`--{flag} {text}` is not {shape}"),
            format!("write `--{flag} {shape}`"),
        ));
    };
    if map.contains_key(key) {
        return Err(McpError::usage(
            format!("`{key}` was given twice"),
            format!("`--{flag}` names each key once, across `--{flag}` and its secret form"),
        ));
    }
    map.insert(key.to_owned(), make(value.to_owned()));
    Ok(())
}

/// What failed in a `/mcp` command: the plugin's own refusal, or the host's.
enum Fail {
    Mcp(McpError),
    Host(Error),
}

impl From<McpError> for Fail {
    fn from(error: McpError) -> Self {
        Self::Mcp(error)
    }
}

impl From<Error> for Fail {
    fn from(error: Error) -> Self {
        Self::Host(error)
    }
}

impl From<Fail> for Error {
    /// A slash command fails with one message, so the hint rides in parentheses after
    /// the problem, the way a failure handed on to someone else carries both lines.
    ///
    /// The plugin words its hints for the command line, where the fix is a `servo mcp`
    /// command; here the same fix is the `/mcp` form of it.
    fn from(fail: Fail) -> Self {
        match fail {
            Fail::Mcp(error) => {
                let hint = if error.hint().contains("`servo mcp approve") {
                    error.hint().to_owned()
                } else {
                    error.hint().replace("`servo mcp ", "`/mcp ")
                };
                Self::Invalid(format!("{} ({})", error.problem(), hint))
            }
            Fail::Host(error) => error,
        }
    }
}

/// `/mcp`: the same operations as `servo mcp`, against the running session.
pub(crate) struct McpSlash {
    connections: Arc<Connections>,
    resolved: Resolved,
    secrets: SecretsHandle,
    /// Servers added or removed since this command was built. Their files no longer
    /// match `resolved`, which only a reload refreshes, so changing one again would
    /// be decided on stale facts.
    changed: Mutex<BTreeSet<String>>,
}

impl McpSlash {
    pub(crate) fn new(
        connections: Arc<Connections>,
        resolved: Resolved,
        secrets: SecretsHandle,
    ) -> Self {
        Self {
            connections,
            resolved,
            secrets,
            changed: Mutex::new(BTreeSet::new()),
        }
    }

    /// Where the session's servers run: its own directory once it has started.
    fn cwd(&self) -> PathBuf {
        let caller = std::env::current_dir().unwrap_or_default();
        self.connections.cwd_or(&caller)
    }

    async fn dispatch(&self, args: &str, services: &dyn FrontendServices) -> StdResult<(), Fail> {
        let words = split_words(args)?;
        let Some((form, rest)) = words.split_first() else {
            return self.ls(services).await;
        };
        match form.as_str() {
            "ls" | "list" => {
                no_arguments(form, rest)?;
                self.ls(services).await
            }
            "tools" => self.tools(rest, services).await,
            "add" => self.add(rest, services),
            "rm" | "remove" | "delete" => self.remove(rest, services),
            "login" => self.login(rest, services).await,
            other => Err(McpError::usage(
                format!("`{other}` is not a form of `/mcp`"),
                "the forms are `ls`, `tools <name>`, `add <name> ...`, `rm <name>`, and `login <name>`",
            )
            .into()),
        }
    }

    /// The tools of one server, from the connection the session already holds.
    async fn tools(&self, rest: &[String], services: &dyn FrontendServices) -> StdResult<(), Fail> {
        let [name] = rest else {
            return Err(McpError::usage(
                "`/mcp tools` takes one server name",
                "run `/mcp ls` to see the servers",
            )
            .into());
        };
        let server = self
            .connections
            .get(name)
            .ok_or_else(|| admin::unknown_server(&self.resolved, name))?;
        let tools: Vec<ToolInfo> = server.tools(&self.cwd()).await?.iter().map(info).collect();
        services.print(&tools_block(name, &tools));
        Ok(())
    }

    /// Add a server to config, to take effect when the session reloads.
    fn add(&self, rest: &[String], services: &dyn FrontendServices) -> StdResult<(), Fail> {
        let (def, scope) = parse_add(rest)?.build()?;
        self.ensure_unchanged(&def.name)?;
        let edit = admin::add_edit(&self.resolved, &def, scope)?;
        let report = services.manager().edit_plugin_setting(&edit)?;
        self.mark_changed(&def.name);
        services.print(&format!(
            "Added MCP server `{}` to `{}`; it applies after `/reload`",
            def.name,
            report.file.display()
        ));
        Ok(())
    }

    /// Remove a server from config, to stop when the session reloads, and forget its
    /// login when that was its last definition.
    fn remove(&self, rest: &[String], services: &dyn FrontendServices) -> StdResult<(), Fail> {
        let (name, scope) = parse_remove(rest)?;
        self.ensure_unchanged(&name)?;
        let edit = admin::remove_edit(&self.resolved, &name, scope)?;
        let report = services.manager().edit_plugin_setting(&edit)?;
        self.mark_changed(&name);
        let forgot = forget_removed_login(&self.resolved, &edit, &self.secrets)?;
        let mut text = format!(
            "Removed MCP server `{name}` from `{}`; it stops after `/reload`",
            report.file.display()
        );
        if forgot {
            text.push_str("\n\nDeleted its stored login");
        }
        services.print(&text);
        Ok(())
    }

    /// Run the OAuth login for a remote server. The browser flow can take minutes, and
    /// the authorization URL is printed as soon as there is one, so it can be opened by
    /// hand when the browser does not.
    async fn login(&self, rest: &[String], services: &dyn FrontendServices) -> StdResult<(), Fail> {
        let [name] = rest else {
            return Err(McpError::usage(
                "`/mcp login` takes one server name",
                "run `/mcp ls` to see the servers",
            )
            .into());
        };
        if !self.resolved.servers.contains_key(name) {
            return Err(admin::unknown_server(&self.resolved, name).into());
        }
        let scopes = admin::login(&self.resolved, name, &self.secrets, &|text| {
            services.print(text);
        })
        .await?;
        services.print(&login_report(name, &scopes));
        Ok(())
    }

    fn changed(&self) -> std::sync::MutexGuard<'_, BTreeSet<String>> {
        self.changed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Refuse to change a server again before a reload, because `resolved` still
    /// describes the files as they were and a second change would be decided on that.
    fn ensure_unchanged(&self, name: &str) -> StdResult<(), McpError> {
        if self.changed().contains(name) {
            return Err(McpError::usage(
                format!("`{name}` was already changed in this session"),
                "run `/reload` so the session sees the change, then try again",
            ));
        }
        Ok(())
    }

    fn mark_changed(&self, name: &str) {
        self.changed().insert(name.to_owned());
    }

    /// The session's own connections, started if they have not been, so a server that
    /// will not start is reported where it is listed.
    async fn ls(&self, services: &dyn FrontendServices) -> StdResult<(), Fail> {
        let rows = admin::rows(&self.connections, &self.resolved, &self.cwd()).await;
        services.print(&table(&rows));
        Ok(())
    }
}

#[async_trait]
impl SlashCommand for McpSlash {
    fn name(&self) -> &str {
        "mcp"
    }

    fn summary(&self) -> &str {
        "List, add, remove, or log in to MCP servers"
    }

    fn usage(&self) -> &str {
        "[ls | tools <name> | add <name> [flags] -- <command> [args...] | rm <name> | login <name>]"
    }

    fn details(&self) -> &str {
        "With no argument or `ls` it lists every configured MCP server with its status and \
         tool count, starting any that have not started. `tools <name>` lists one server's \
         tools. `add` and `rm` take the flags `servo mcp add` and `servo mcp rm` do: \
         `--scope user|project`, and for `add` also `--description`, `--env KEY=VALUE`, \
         `--env-secret KEY=SECRET`, `--type http|sse`, `--url`, `--insecure`, \
         `--header NAME=VALUE`, `--header-secret NAME=SECRET`, and the `--oauth-*` flags. A stdio server's program \
         follows `--`, as in `/mcp add github --env-secret GITHUB_TOKEN=github-pat -- \
         github-mcp-server stdio`. No flag takes a secret value: store it with `servo secret \
         set` and name it. A change is written to config and applies after `/reload`. \
         `login <name>` runs the OAuth flow for a remote server and waits for the browser."
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        self.dispatch(args, services).await.map_err(Error::from)
    }
}

/// What a form's words hold: the bare words, the `--flag value` pairs, and whatever
/// follows `--`.
struct Words {
    names: Vec<String>,
    flags: Vec<(String, String)>,
    program: Vec<String>,
}

/// Sort a form's words. Flags take their value in either `--flag value` or
/// `--flag=value` form and may fall anywhere among the bare words; `--` ends them. A
/// short flag is refused, because no form has one. `form` and `flags` only word that
/// refusal.
fn sort_words(
    words: &[String],
    form: &str,
    flags: &str,
    booleans: &[&str],
) -> StdResult<Words, McpError> {
    let mut sorted = Words {
        names: Vec::new(),
        flags: Vec::new(),
        program: Vec::new(),
    };
    let mut rest = words.iter();
    while let Some(word) = rest.next() {
        if word == "--" {
            sorted.program = rest.cloned().collect();
            break;
        }
        if let Some(flag) = word.strip_prefix("--") {
            let (flag, value) = match flag.split_once('=') {
                Some((flag, value)) => (flag, value.to_owned()),
                None if booleans.contains(&flag) => (flag, "true".to_owned()),
                None => {
                    let value = rest.next().ok_or_else(|| {
                        McpError::usage(
                            format!("`--{flag}` needs a value"),
                            format!("write `--{flag} <value>`, or `--{flag}=<value>`"),
                        )
                    })?;
                    (flag, value.clone())
                }
            };
            sorted.flags.push((flag.to_owned(), value));
        } else if word.starts_with('-') {
            return Err(unknown_flag(word, form, flags));
        } else {
            sorted.names.push(word.clone());
        }
    }
    Ok(sorted)
}

fn parse_add(words: &[String]) -> StdResult<AddRequest, McpError> {
    let sorted = sort_words(words, "add", ADD_FLAGS, &["insecure"])?;
    let [name] = sorted.names.as_slice() else {
        return Err(McpError::usage(
            "`/mcp add` takes one server name",
            "write the name once, with the program after `--`: `/mcp add github -- github-mcp-server stdio`",
        ));
    };
    let mut request = AddRequest::new(name);
    for (flag, value) in sorted.flags {
        request.flag(&flag, &value)?;
    }
    request.program(sorted.program);
    Ok(request)
}

fn parse_remove(words: &[String]) -> StdResult<(String, ConfigScope), McpError> {
    let sorted = sort_words(words, "rm", "--scope", &[])?;
    let [name] = sorted.names.as_slice() else {
        return Err(McpError::usage(
            "`/mcp rm` takes one server name",
            "run `/mcp ls` to see the servers",
        ));
    };
    if !sorted.program.is_empty() {
        return Err(McpError::usage(
            "`/mcp rm` takes no `--` and no program",
            "name the server and, if needed, `--scope user` or `--scope project`",
        ));
    }
    let mut scope = None;
    for (flag, value) in sorted.flags {
        if flag != "scope" {
            return Err(unknown_flag(&format!("--{flag}"), "rm", "--scope"));
        }
        once(&mut scope, &flag, parse_scope(&value)?)?;
    }
    Ok((name.clone(), scope.unwrap_or(ConfigScope::User)))
}

fn info(tool: &Tool) -> ToolInfo {
    ToolInfo {
        name: tool.name.to_string(),
        title: tool.title.clone(),
        description: tool.description.as_deref().map(str::to_owned),
        input_schema: Value::Object((*tool.input_schema).clone()),
    }
}

/// The text `/mcp tools` prints for a server's tools.
fn tools_block(name: &str, tools: &[ToolInfo]) -> String {
    if tools.is_empty() {
        return format!("`{}` offers no tools", escape_line(name));
    }
    let listing = tool_listing(tools);
    let fence_len = (longest_backtick_run(&listing) + 1).max(3);
    let fence = "`".repeat(fence_len);
    format!("{fence}text\n{listing}{fence}")
}

/// A cell's text on one line with controls escaped and pipes that cannot end it.
fn markdown_cell(text: &str) -> String {
    let escaped = escape_line(text);
    let chars: Vec<char> = escaped.chars().collect();
    let mut out = String::new();
    let mut index = 0;
    while index < chars.len() {
        match chars[index] {
            '|' => {
                out.push_str("\\|");
                index += 1;
            }
            '\\' => {
                let start = index;
                while index < chars.len() && chars[index] == '\\' {
                    index += 1;
                }
                let slashes = index - start;
                if index < chars.len() && chars[index] == '|' {
                    // Each original backslash needs a pair to stay literal, and the
                    // pipe needs its own escape after them.
                    for _ in 0..slashes {
                        out.push_str("\\\\");
                    }
                    out.push_str("\\|");
                    index += 1;
                } else {
                    for _ in 0..slashes {
                        out.push('\\');
                    }
                }
            }
            ch => {
                out.push(ch);
                index += 1;
            }
        }
    }
    out
}

/// The longest consecutive run of backticks in `text`.
fn longest_backtick_run(text: &str) -> usize {
    let mut longest = 0;
    let mut run = 0;
    for ch in text.chars() {
        if ch == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    longest
}

/// An inline code span that no backtick or edge in `text` can end early.
fn inline_code(text: &str) -> String {
    let content = markdown_cell(text);
    let fence = "`".repeat(longest_backtick_run(&content) + 1);
    let spaces =
        content.starts_with(' ') && content.ends_with(' ') && content.chars().any(|ch| ch != ' ');
    let pad = content.starts_with('`') || content.ends_with('`') || spaces;
    if pad {
        format!("{fence} {content} {fence}")
    } else {
        format!("{fence}{content}{fence}")
    }
}

/// A form that takes nothing is refused when it is given something, rather than
/// ignoring it: `/mcp ls --json` would otherwise look like it did what was asked.
fn no_arguments(form: &str, rest: &[String]) -> StdResult<(), McpError> {
    if rest.is_empty() {
        return Ok(());
    }
    Err(McpError::usage(
        format!("`/mcp {form}` takes no arguments"),
        format!("run `/mcp {form}` on its own"),
    ))
}

/// The server listing as a markdown table.
fn table(rows: &[Row]) -> String {
    if rows.is_empty() {
        return "No MCP servers are configured\n\nAdd one with `/mcp add <name> -- <command> [args...]`, \
                or `/mcp add <name> --url <url>` for a remote server"
            .to_owned();
    }
    let mut text = String::from(
        "| Name | Type | Scope | Status | Tools | Source |\n| - | - | - | - | - | - |\n",
    );
    for row in rows {
        let tools = match row.status {
            RowStatus::Ready { tools } => tools.to_string(),
            _ => "-".to_owned(),
        };
        let source = if row.file.as_os_str().is_empty() {
            "-".to_owned()
        } else {
            inline_code(&row.file.display().to_string())
        };
        let status = status_text(&row.status);
        text.push_str(&format!(
            "| {} | {} | {} | {} | {tools} | {source} |\n",
            inline_code(&row.name),
            markdown_cell(row.transport),
            markdown_cell(row.scope.as_str()),
            markdown_cell(&status),
        ));
    }
    text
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
    let remains = winner.into_iter().chain(losers).any(|(scope, file)| {
        let removed =
            scope == edit.scope && (scope == ConfigScope::User || edit.file.as_ref() == Some(file));
        !removed
    });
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
    let mut text = format!("Logged in to `{}`", escape_line(name));
    if !scopes.is_empty() {
        let scopes: Vec<String> = scopes.iter().map(|scope| escape_line(scope)).collect();
        text.push_str(&format!("\n\nGranted scopes: {}", scopes.join(", ")));
    }
    text
}

/// The widest a status reason or a tool description gets in a listing, in characters.
const CELL_WIDTH: usize = 100;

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
        RowStatus::Failed(reason) => {
            let flat = flatten(reason);
            format!("failed: {}", escape(&fit(&flat)))
        }
        RowStatus::Shadowed { by } => {
            format!("shadowed by {}", escape_line(&by.display().to_string()))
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

/// Split a line into words the way a shell would, honoring quotes.
///
/// A slash command is handed its arguments as one string, so the quoting a person
/// would have used at a prompt has to be undone here. Only what `/mcp add` needs is
/// understood: whitespace separates words, single quotes are literal, double quotes
/// let a backslash escape `"` and `\`, and outside quotes a backslash escapes the
/// next character. Nothing is expanded.
pub(crate) fn split_words(line: &str) -> Result<Vec<String>, McpError> {
    let mut words = Vec::new();
    let mut word = String::new();
    // A word that has seen a quote is a word even when it holds nothing, so `""` survives.
    let mut started = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            '\'' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(inner) => word.push(inner),
                        None => return Err(unclosed('\'')),
                    }
                }
            }
            '"' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(escaped @ ('"' | '\\')) => word.push(escaped),
                            Some(other) => {
                                word.push('\\');
                                word.push(other);
                            }
                            None => return Err(unclosed('"')),
                        },
                        Some(inner) => word.push(inner),
                        None => return Err(unclosed('"')),
                    }
                }
            }
            '\\' => {
                started = true;
                word.push(chars.next().unwrap_or('\\'));
            }
            other => {
                started = true;
                word.push(other);
            }
        }
    }
    if started {
        words.push(word);
    }
    Ok(words)
}

fn unclosed(quote: char) -> McpError {
    McpError::usage(
        format!("a {quote} quote is never closed"),
        "close the quote, or leave it out",
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::config::{OAuthConfig, Transport, ValueSource};

    fn words(line: &str) -> Vec<String> {
        split_words(line).expect("the line splits")
    }

    #[test]
    fn words_are_split_on_runs_of_whitespace() {
        assert_eq!(
            words("add  github\t-- gh-mcp   stdio"),
            ["add", "github", "--", "gh-mcp", "stdio"]
        );
    }

    #[test]
    fn quotes_keep_the_spaces_inside_them_in_one_word() {
        assert_eq!(
            words(r#"add x --description "two words" -- sh -c 'echo hi there'"#),
            [
                "add",
                "x",
                "--description",
                "two words",
                "--",
                "sh",
                "-c",
                "echo hi there"
            ]
        );
    }

    #[test]
    fn an_empty_quoted_string_is_an_empty_word() {
        assert_eq!(words(r#"a "" b"#), ["a", "", "b"]);
    }

    #[test]
    fn quoted_and_bare_text_that_touch_are_one_word() {
        assert_eq!(words(r#"--env=K="a b"c"#), ["--env=K=a bc"]);
    }

    #[test]
    fn a_backslash_escapes_a_quote_inside_double_quotes_and_a_space_outside() {
        assert_eq!(words(r#""say \"hi\"" a\ b"#), [r#"say "hi""#, "a b"]);
    }

    #[test]
    fn single_quotes_keep_a_backslash_literally() {
        assert_eq!(words(r"'a\b'"), [r"a\b"]);
    }

    #[test]
    fn a_blank_line_has_no_words() {
        assert!(words("   ").is_empty());
    }

    #[test]
    fn an_unclosed_quote_is_a_usage_error_naming_the_quote() {
        let error = split_words("add x --description 'oops").expect_err("the quote never closes");
        assert_eq!(error.kind(), crate::Kind::Usage);
        assert!(error.problem().contains("quote"), "{}", error.problem());
    }

    fn built(
        name: &str,
        flags: &[(&str, &str)],
        program: &[&str],
    ) -> Result<(ServerDef, ConfigScope), McpError> {
        let mut request = AddRequest::new(name);
        for (flag, value) in flags {
            request.flag(flag, value)?;
        }
        request.program(program.iter().map(|word| (*word).to_owned()).collect());
        request.build()
    }

    fn refused(name: &str, flags: &[(&str, &str)], program: &[&str]) -> McpError {
        built(name, flags, program).expect_err("the request is refused")
    }

    #[test]
    fn scope_names_parse_to_their_scope() {
        assert_eq!(parse_scope("user").unwrap(), ConfigScope::User);
        assert_eq!(parse_scope("project").unwrap(), ConfigScope::Project);
    }

    #[test]
    fn a_scope_that_is_neither_is_a_usage_error_naming_both() {
        let error = parse_scope("global").expect_err("not a scope");
        assert_eq!(error.kind(), crate::Kind::Usage);
        assert!(error.problem().contains("`global`"), "{}", error.problem());
        assert!(error.hint().contains("user") && error.hint().contains("project"));
    }

    #[test]
    fn a_stdio_server_builds_with_args_plain_env_and_a_secret_reference() {
        let (def, scope) = built(
            "github",
            &[
                ("env", "MODE=ro"),
                ("env-secret", "GITHUB_TOKEN=github-pat"),
                ("description", "GitHub issues."),
            ],
            &["github-mcp-server", "stdio"],
        )
        .expect("builds");

        assert_eq!(scope, ConfigScope::User, "the scope defaults to the user's");
        assert_eq!(def.name, "github");
        assert_eq!(def.description.as_deref(), Some("GitHub issues."));
        assert_eq!(
            def.transport,
            Transport::Stdio {
                command: "github-mcp-server".into(),
                args: vec!["stdio".into()],
                env: BTreeMap::from([
                    ("MODE".into(), ValueSource::Plain("ro".into())),
                    (
                        "GITHUB_TOKEN".into(),
                        ValueSource::Secret("github-pat".into())
                    ),
                ]),
                cwd: None,
            },
            "a secret flag stores the secret's name as a reference, never as a value"
        );
    }

    #[test]
    fn a_remote_server_builds_with_headers_and_a_preregistered_oauth_client() {
        let (def, scope) = built(
            "linear",
            &[
                ("type", "http"),
                ("url", "https://mcp.example.com/mcp"),
                ("header", "X-Team=core"),
                ("header-secret", "X-Api-Key=linear-key"),
                ("oauth-client-id", "abc"),
                ("oauth-client-secret", "linear-client"),
                ("oauth-scope", "read"),
                ("oauth-scope", "write"),
                ("oauth-callback-port", "8123"),
                ("scope", "project"),
            ],
            &[],
        )
        .expect("builds");

        assert_eq!(scope, ConfigScope::Project);
        let Transport::Http {
            url,
            headers,
            oauth,
            insecure,
        } = def.transport
        else {
            panic!("an http server");
        };
        assert_eq!(url.as_str(), "https://mcp.example.com/mcp");
        assert!(!insecure);
        assert_eq!(
            headers,
            BTreeMap::from([
                ("X-Team".into(), ValueSource::Plain("core".into())),
                ("X-Api-Key".into(), ValueSource::Secret("linear-key".into())),
            ])
        );
        assert_eq!(
            oauth,
            Some(OAuthConfig {
                client_id: Some("abc".into()),
                client_secret: Some("linear-client".into()),
                scopes: vec!["read".into(), "write".into()],
                callback_port: Some(8123),
            })
        );
    }

    #[test]
    fn a_url_alone_makes_an_http_server_and_the_type_flag_picks_sse() {
        let (implied, _) = built("remote", &[("url", "https://example.com/mcp")], &[]).unwrap();
        assert_eq!(implied.transport.kind(), "http");

        let (sse, _) = built(
            "legacy",
            &[("type", "sse"), ("url", "https://example.com/sse")],
            &[],
        )
        .unwrap();
        assert_eq!(sse.transport.kind(), "sse");
    }

    #[test]
    fn plain_http_needs_insecure_and_the_bare_flag_does_not_swallow_the_next_flag() {
        let refused = refused("local", &[("url", "http://127.0.0.1:9000/mcp")], &[]);
        assert!(
            refused.problem().contains("cleartext"),
            "{}",
            refused.problem()
        );
        assert!(refused.hint().contains("insecure"), "{}", refused.hint());

        let words: Vec<String> = ["local", "--insecure", "--url", "http://127.0.0.1:9000/mcp"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let (def, _) = parse_add(&words).expect("parses").build().expect("builds");
        let Transport::Http { insecure, .. } = def.transport else {
            panic!("an http server");
        };
        assert!(insecure);
    }

    #[test]
    fn an_env_value_keeps_every_equals_sign_after_the_first() {
        let (def, _) = built("db", &[("env", "DSN=host=a;user=b")], &["db-mcp"]).unwrap();
        let Transport::Stdio { env, .. } = def.transport else {
            panic!("a stdio server");
        };
        assert_eq!(env["DSN"], ValueSource::Plain("host=a;user=b".into()));
    }

    #[test]
    fn a_stdio_server_with_no_arguments_after_the_program_has_none() {
        let (def, _) = built("solo", &[], &["solo-mcp"]).unwrap();
        let Transport::Stdio { command, args, .. } = def.transport else {
            panic!("a stdio server");
        };
        assert_eq!(command, "solo-mcp");
        assert!(args.is_empty());
    }

    #[test]
    fn an_unknown_flag_is_refused_and_the_flags_that_exist_are_listed() {
        let mut request = AddRequest::new("x");
        let error = request.flag("token", "abc").expect_err("no such flag");
        assert_eq!(error.kind(), crate::Kind::Usage);
        assert!(error.problem().contains("--token"), "{}", error.problem());
        for flag in [
            "--env-secret",
            "--header-secret",
            "--oauth-client-secret",
            "--scope",
        ] {
            assert!(
                error.hint().contains(flag),
                "{flag} missing: {}",
                error.hint()
            );
        }
    }

    #[test]
    fn a_pair_flag_without_an_equals_sign_is_refused() {
        for flag in ["env", "env-secret", "header", "header-secret"] {
            let mut request = AddRequest::new("x");
            let error = request.flag(flag, "NOEQUALS").expect_err("not KEY=VALUE");
            assert_eq!(error.kind(), crate::Kind::Usage, "--{flag}");
            assert!(
                error.problem().contains(&format!("--{flag}")),
                "{}",
                error.problem()
            );
            assert!(error.hint().contains('='), "{}", error.hint());
        }
        let mut request = AddRequest::new("x");
        assert!(
            request.flag("env", "=value").is_err(),
            "an empty key is no key"
        );
    }

    #[test]
    fn a_stdio_server_with_no_program_is_refused_with_the_form_to_write() {
        let error = refused("github", &[("env", "A=b")], &[]);
        assert_eq!(error.kind(), crate::Kind::Usage);
        assert!(error.hint().contains("--"), "{}", error.hint());
    }

    #[test]
    fn a_remote_server_with_no_url_is_refused() {
        for kind in ["http", "sse"] {
            let error = refused("remote", &[("type", kind)], &[]);
            assert_eq!(error.kind(), crate::Kind::Usage, "{kind}");
            assert!(error.problem().contains("--url"), "{}", error.problem());
        }
    }

    #[test]
    fn a_flag_for_the_other_transport_is_refused_by_the_config_rules() {
        let remote_with_env = refused(
            "remote",
            &[("url", "https://example.com/mcp"), ("env", "A=b")],
            &[],
        );
        assert!(
            remote_with_env.problem().contains("env"),
            "{}",
            remote_with_env.problem()
        );

        let stdio_with_header = refused("local", &[("header", "A=b")], &["prog"]);
        assert!(
            stdio_with_header.problem().contains("headers"),
            "{}",
            stdio_with_header.problem()
        );

        let remote_with_program =
            refused("remote", &[("url", "https://example.com/mcp")], &["prog"]);
        assert!(
            remote_with_program.problem().contains("command"),
            "{}",
            remote_with_program.problem()
        );
    }

    #[test]
    fn a_single_valued_flag_given_twice_is_refused() {
        let mut request = AddRequest::new("x");
        request.flag("url", "https://a.example/mcp").unwrap();
        let error = request
            .flag("url", "https://b.example/mcp")
            .expect_err("twice");
        assert!(error.problem().contains("--url"), "{}", error.problem());
    }

    #[test]
    fn an_env_key_given_twice_is_refused_even_across_plain_and_secret() {
        let mut request = AddRequest::new("x");
        request.flag("env", "TOKEN=a").unwrap();
        let error = request
            .flag("env-secret", "TOKEN=name")
            .expect_err("same key");
        assert!(error.problem().contains("TOKEN"), "{}", error.problem());
    }

    #[test]
    fn a_type_that_is_not_a_transport_is_refused_with_the_three_that_are() {
        let mut request = AddRequest::new("x");
        let error = request.flag("type", "websocket").expect_err("not a type");
        assert!(error.hint().contains("stdio") && error.hint().contains("sse"));
    }

    #[test]
    fn a_port_that_is_not_a_port_number_is_refused() {
        for value in ["eighty", "70000", "-1"] {
            let mut request = AddRequest::new("x");
            let error = request.flag("oauth-callback-port", value).expect_err(value);
            assert!(
                error.problem().contains("--oauth-callback-port"),
                "{}",
                error.problem()
            );
        }
    }

    #[test]
    fn a_port_below_the_unprivileged_range_is_refused_when_the_entry_is_checked() {
        let error = refused(
            "remote",
            &[
                ("url", "https://example.com/mcp"),
                ("oauth-callback-port", "80"),
            ],
            &[],
        );
        assert!(
            error.problem().contains("callback_port"),
            "{}",
            error.problem()
        );
    }

    #[test]
    fn a_name_the_command_could_not_take_is_refused_before_anything_is_written() {
        let error = refused("GitHub", &[], &["prog"]);
        assert_eq!(error.kind(), crate::Kind::Config);
        assert!(error.problem().contains("`GitHub`"), "{}", error.problem());
    }

    #[test]
    fn a_secret_name_that_could_not_be_stored_is_refused() {
        let error = refused("x", &[("env-secret", "TOKEN=has space")], &["prog"]);
        assert!(error.problem().contains("TOKEN"), "{}", error.problem());
    }

    #[test]
    fn each_status_is_worded_the_way_the_listing_prints_it() {
        assert_eq!(status_text(&RowStatus::Ready { tools: 3 }), "ready");
        assert_eq!(status_text(&RowStatus::NeedsLogin), "needs login");
        assert_eq!(status_text(&RowStatus::NeedsApproval), "needs approval");
        assert_eq!(
            status_text(&RowStatus::Failed("it did not answer in time".into())),
            "failed: it did not answer in time"
        );
        assert_eq!(
            status_text(&RowStatus::Shadowed {
                by: "/repo/.servo.json".into()
            }),
            "shadowed by /repo/.servo.json"
        );
    }

    #[test]
    fn a_failure_reason_is_flattened_to_one_line_and_cut_to_fit_a_cell() {
        let reason = format!("it exited\nstderr:   {}", "x".repeat(300));
        let text = status_text(&RowStatus::Failed(reason));
        assert!(!text.contains('\n'), "{text:?}");
        assert!(text.starts_with("failed: it exited stderr: xxx"), "{text}");
        assert!(text.ends_with("..."), "{text}");
        assert_eq!(text.chars().count(), "failed: ".len() + 100, "{text}");
    }

    fn tool(name: &str, description: Option<&str>) -> ToolInfo {
        ToolInfo {
            name: name.into(),
            title: None,
            description: description.map(str::to_owned),
            input_schema: json!({ "type": "object" }),
        }
    }

    #[test]
    fn tools_list_by_name_with_the_first_line_of_their_description() {
        let listing = tool_listing(&[
            tool("search", Some("Search issues.\nSecond line is not shown.")),
            tool("fetch", Some("\n  Fetch a page.  ")),
        ]);
        assert_eq!(listing, "fetch   Fetch a page.\nsearch  Search issues.\n");
    }

    #[test]
    fn a_tool_without_a_description_is_listed_by_its_name_alone() {
        assert_eq!(
            tool_listing(&[tool("ping", None), tool("pong", Some("  "))]),
            "ping\npong\n"
        );
    }

    #[test]
    fn a_description_over_a_hundred_characters_is_cut_with_an_ellipsis() {
        let listing = tool_listing(&[tool("t", Some(&"d".repeat(150)))]);
        let line = listing.lines().next().expect("a line");
        let description = line.strip_prefix("t  ").expect("name and two spaces");
        assert_eq!(description.chars().count(), 100, "{line}");
        assert!(description.ends_with("..."), "{line}");
    }

    #[test]
    fn no_tools_list_as_nothing() {
        assert_eq!(tool_listing(&[]), "");
    }

    use std::path::PathBuf;

    use servo_agent_sdk::{
        ChildSpec, CommandDoc, CreateOpts, EndReason, EventStream, ListFilter, Listing, ModelInfo,
        Opened, PickItem, ResumeOpts, SessionId, SessionManager, SessionSnapshot, SettingChange,
        SettingEdit, SettingEditReport, Spawned, TurnId, TurnOutcome,
    };

    use crate::testing::{self, Fake, Step};

    /// A manager that writes nothing and remembers the edits it was asked for.
    #[derive(Default)]
    struct Edits {
        recorded: Mutex<Vec<SettingEdit>>,
        /// What every edit is refused with, as an untrusted project is.
        refusal: Option<&'static str>,
    }

    impl Edits {
        fn recorded(&self) -> Vec<SettingEdit> {
            self.recorded.lock().expect("not poisoned").clone()
        }
    }

    #[async_trait]
    impl SessionManager for Edits {
        async fn create(&self, _: CreateOpts) -> Result<Opened> {
            Err(Error::Other("this manager opens nothing".into()))
        }

        async fn resume(&self, _: ResumeOpts) -> Result<Opened> {
            Err(Error::Other("this manager opens nothing".into()))
        }

        async fn list(&self, _: ListFilter) -> Result<Listing> {
            Ok(Listing::default())
        }

        fn models(&self) -> Vec<String> {
            Vec::new()
        }

        async fn close(&self, _: Arc<dyn SessionHandle>, _: EndReason) -> Result<()> {
            Ok(())
        }

        fn edit_plugin_setting(&self, edit: &SettingEdit) -> Result<SettingEditReport> {
            if let Some(refusal) = self.refusal {
                return Err(Error::Invalid(refusal.to_owned()));
            }
            self.recorded
                .lock()
                .expect("not poisoned")
                .push(edit.clone());
            let file = match edit.scope {
                ConfigScope::User => "/home/me/.servo/config.json",
                ConfigScope::Project => "/repo/.servo.json",
            };
            Ok(SettingEditReport {
                file: PathBuf::from(file),
                changed: true,
            })
        }
    }

    /// The surface a command prints into, with the manager it reaches.
    struct Said {
        printed: Mutex<Vec<String>>,
        manager: Arc<Edits>,
    }

    impl Said {
        fn new() -> Self {
            Self::with(Edits::default())
        }

        fn with(manager: Edits) -> Self {
            Self {
                printed: Mutex::new(Vec::new()),
                manager: Arc::new(manager),
            }
        }

        fn printed(&self) -> String {
            self.printed.lock().expect("not poisoned").join("\n---\n")
        }
    }

    #[async_trait]
    impl FrontendServices for Said {
        fn print(&self, markdown: &str) {
            self.printed
                .lock()
                .expect("not poisoned")
                .push(markdown.to_owned());
        }

        async fn ask(&self, _: &str) -> Result<String> {
            Ok(String::new())
        }

        async fn pick(&self, _: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
            Ok(None)
        }

        fn manager(&self) -> Arc<dyn SessionManager> {
            self.manager.clone()
        }

        async fn switch_to(&self, _: Arc<dyn SessionHandle>) -> Result<()> {
            Ok(())
        }

        fn slash_docs(&self) -> Vec<CommandDoc> {
            Vec::new()
        }

        fn quit(&self) {}
    }

    /// A session that does nothing, because `/mcp` never asks it anything.
    struct Idle;

    #[async_trait]
    impl SessionHandle for Idle {
        fn id(&self) -> SessionId {
            SessionId::new("idle")
        }

        fn depth(&self) -> u8 {
            0
        }

        async fn spawn(&self, _: ChildSpec) -> Result<Spawned> {
            Err(Error::Other("this session starts no children".into()))
        }

        async fn ask(&self, _: &str) -> Result<String> {
            Err(Error::Other("this session takes no tasks".into()))
        }

        async fn send(&self, _: &str) -> Result<TurnId> {
            Err(Error::Other("this session takes no input".into()))
        }

        async fn subscribe(&self, _: Option<u64>) -> Result<EventStream> {
            Err(Error::Other("this session streams nothing".into()))
        }

        async fn snapshot(&self) -> Result<SessionSnapshot> {
            Ok(SessionSnapshot::default())
        }

        async fn interrupt(&self) -> Result<()> {
            Ok(())
        }

        async fn wait_idle(&self) -> Result<TurnOutcome> {
            Err(Error::Other("this session runs no turns".into()))
        }

        async fn set_model(&self, _: &str) -> Result<ModelInfo> {
            Err(Error::Other("this session has one model".into()))
        }
    }

    fn command(resolved: Resolved, starter: Fake, secrets: SecretsHandle) -> McpSlash {
        let connections = Arc::new(Connections::new(
            resolved.clone(),
            &secrets,
            Arc::new(starter),
        ));
        McpSlash::new(connections, resolved, secrets)
    }

    fn serving(names: &[&str]) -> McpSlash {
        command(
            testing::resolved(names),
            Fake::serving(),
            SecretsHandle::new(),
        )
    }

    /// Run `/mcp <args>` and return what it printed, or the failure's text.
    async fn typed(slash: &McpSlash, said: &Said, args: &str) -> Result<()> {
        slash.run(args, said, Arc::new(Idle)).await
    }

    /// The text of a refusal, which must be one.
    fn refusal(result: Result<()>) -> String {
        result.expect_err("the command is refused").to_string()
    }

    #[tokio::test]
    async fn listing_prints_a_table_row_for_each_server_with_its_status_and_tool_count() {
        let slash = serving(&["alpha", "beta"]);
        let said = Said::new();

        typed(&slash, &said, "").await.expect("lists");

        let printed = said.printed();
        assert!(
            printed.contains("| Name | Type | Scope | Status | Tools | Source |"),
            "{printed}"
        );
        for name in ["alpha", "beta"] {
            let row = printed
                .lines()
                .find(|line| line.starts_with(&format!("| `{name}` |")))
                .unwrap_or_else(|| panic!("no row for {name}: {printed}"));
            let cells: Vec<&str> = row.split('|').map(str::trim).collect();
            assert_eq!(&cells[2..5], ["stdio", "user", "ready"], "{row}");
            assert!(
                cells[5].parse::<usize>().is_ok_and(|tools| tools > 0),
                "{row}"
            );
            assert_eq!(cells[6], "`/home/me/.servo/config.json`", "{row}");
        }
    }

    #[tokio::test]
    async fn ls_and_list_say_the_same_as_no_argument() {
        let slash = serving(&["alpha"]);
        let bare = Said::new();
        typed(&slash, &bare, "").await.expect("lists");
        for spelling in ["ls", "list"] {
            let said = Said::new();
            typed(&slash, &said, spelling).await.expect("lists");
            assert_eq!(said.printed(), bare.printed(), "{spelling}");
        }
    }

    #[tokio::test]
    async fn listing_with_no_servers_says_how_to_add_one() {
        let slash = serving(&[]);
        let said = Said::new();

        typed(&slash, &said, "ls").await.expect("lists");

        let printed = said.printed();
        assert!(
            printed.contains("No MCP servers are configured"),
            "{printed}"
        );
        assert!(printed.contains("/mcp add"), "{printed}");
    }

    #[tokio::test]
    async fn a_server_that_will_not_start_is_a_failed_row_and_not_a_failed_command() {
        let slash = command(
            testing::resolved(&["down", "up"]),
            Fake::serving().with_server("down", Step::Refuse { retry: false }),
            SecretsHandle::new(),
        );
        let said = Said::new();

        typed(&slash, &said, "ls")
            .await
            .expect("a failing server is a row");

        let printed = said.printed();
        let down = printed
            .lines()
            .find(|line| line.starts_with("| `down`"))
            .expect("a row");
        assert!(down.contains("failed: "), "{down}");
        assert!(down.contains("the fixture refused to start"), "{down}");
        let up = printed
            .lines()
            .find(|line| line.starts_with("| `up`"))
            .expect("a row");
        assert!(up.contains("| ready |"), "{up}");
    }

    #[tokio::test]
    async fn a_server_that_wants_a_login_is_listed_as_needing_one() {
        let slash = command(
            testing::resolved(&["remote"]),
            Fake::serving().with_server("remote", Step::NeedsLogin),
            SecretsHandle::new(),
        );
        let said = Said::new();

        typed(&slash, &said, "ls").await.expect("lists");

        assert!(
            said.printed().contains("| needs login |"),
            "{}",
            said.printed()
        );
    }

    fn unapproved_project(names: &[&str]) -> Resolved {
        let mut resolved = testing::resolved(names);
        for entry in resolved.servers.values_mut() {
            entry.scope = ConfigScope::Project;
            entry.approved = false;
        }
        resolved
    }

    #[tokio::test]
    async fn an_unapproved_project_server_is_listed_as_needing_approval() {
        let slash = command(
            unapproved_project(&["local"]),
            Fake::serving(),
            SecretsHandle::new(),
        );
        let said = Said::new();

        typed(&slash, &said, "ls").await.expect("lists");

        assert!(
            said.printed().contains("| needs approval |"),
            "{}",
            said.printed()
        );
    }

    #[tokio::test]
    async fn tools_and_login_on_an_unapproved_project_server_keep_the_terminal_approval_hint() {
        let slash = command(
            unapproved_project(&["local"]),
            Fake::serving(),
            SecretsHandle::new(),
        );
        let said = Said::new();
        for args in ["tools local", "login local"] {
            let message = refusal(typed(&slash, &said, args).await);
            assert!(
                message.contains("`servo mcp approve local`"),
                "{args}: {message}"
            );
            assert!(message.contains("start a new session"), "{args}: {message}");
            assert!(!message.contains("/mcp approve"), "{args}: {message}");
        }
        assert!(said.printed().is_empty());
    }

    #[tokio::test]
    async fn a_definition_that_lost_to_a_nearer_file_is_listed_with_the_file_that_won() {
        let mut resolved = testing::resolved(&["demo"]);
        resolved.servers.get_mut("demo").expect("defined").file = "/repo/.servo.json".into();
        resolved.servers.get_mut("demo").expect("defined").scope = ConfigScope::Project;
        resolved.shadowed.push(testing::shadowed(
            "demo",
            ConfigScope::User,
            "/home/me/.servo/config.json",
            "/repo/.servo.json",
        ));
        let slash = command(resolved, Fake::serving(), SecretsHandle::new());
        let said = Said::new();

        typed(&slash, &said, "ls").await.expect("lists");

        let printed = said.printed();
        assert!(
            printed.contains("| shadowed by /repo/.servo.json |"),
            "{printed}"
        );
        assert!(printed.contains("| project |"), "{printed}");
    }

    #[tokio::test]
    async fn arguments_after_ls_are_refused_because_it_takes_none() {
        let slash = serving(&["alpha"]);
        let said = Said::new();

        let message = refusal(typed(&slash, &said, "ls --json").await);

        assert!(message.contains("ls"), "{message}");
        assert!(said.printed().is_empty(), "{}", said.printed());
    }

    #[tokio::test]
    async fn a_word_that_is_no_sub_command_is_refused_with_the_forms_there_are() {
        let slash = serving(&[]);
        let said = Said::new();

        let message = refusal(typed(&slash, &said, "frobnicate").await);

        assert!(message.contains("frobnicate"), "{message}");
        for form in ["ls", "tools", "add", "rm", "login"] {
            assert!(message.contains(form), "{form} missing: {message}");
        }
    }

    #[tokio::test]
    async fn tools_prints_the_servers_tools_by_name_in_a_code_block() {
        let slash = serving(&["alpha"]);
        let said = Said::new();

        typed(&slash, &said, "tools alpha")
            .await
            .expect("lists the tools");

        let printed = said.printed();
        assert!(
            printed.starts_with("```text\n") && printed.ends_with("```"),
            "{printed}"
        );
        let echo = printed
            .lines()
            .find(|line| line.starts_with("echo"))
            .expect("echo is listed");
        assert!(echo.ends_with("  Return the text it is given."), "{echo}");
        assert!(
            !printed.contains("A second line"),
            "only the first line shows: {printed}"
        );
        let names: Vec<&str> = printed
            .lines()
            .filter_map(|line| line.split_whitespace().next())
            .filter(|word| *word != "```text" && *word != "```")
            .collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(names, sorted, "listed by name");
    }

    #[tokio::test]
    async fn tools_of_a_server_nothing_defines_names_the_ones_that_are_defined() {
        let slash = serving(&["alpha", "beta"]);
        let said = Said::new();

        let message = refusal(typed(&slash, &said, "tools gamma").await);

        assert!(message.contains("`gamma`"), "{message}");
        assert!(message.contains("alpha, beta"), "{message}");
    }

    #[tokio::test]
    async fn tools_wants_exactly_one_server_name() {
        let slash = serving(&["alpha", "beta"]);
        let said = Said::new();
        for args in ["tools", "tools alpha beta"] {
            let message = refusal(typed(&slash, &said, args).await);
            assert!(message.contains("one server name"), "{args}: {message}");
        }
    }

    #[tokio::test]
    async fn tools_of_a_server_that_wants_a_login_points_at_the_login_form() {
        let slash = command(
            testing::resolved(&["remote"]),
            Fake::serving().with_server("remote", Step::NeedsLogin),
            SecretsHandle::new(),
        );
        let said = Said::new();

        let message = refusal(typed(&slash, &said, "tools remote").await);

        assert!(message.contains("needs authorization"), "{message}");
        assert!(message.contains("/mcp login remote"), "{message}");
    }

    #[tokio::test]
    async fn tools_of_a_server_that_will_not_start_is_the_failure_not_an_empty_list() {
        let slash = command(
            testing::resolved(&["down"]),
            Fake::serving().with_server("down", Step::Refuse { retry: false }),
            SecretsHandle::new(),
        );
        let said = Said::new();

        let message = refusal(typed(&slash, &said, "tools down").await);

        assert!(message.contains("could not be reached"), "{message}");
        assert!(said.printed().is_empty());
    }

    fn set_edit(name: &str, scope: ConfigScope, entry: Value) -> SettingEdit {
        SettingEdit {
            plugin: "mcp".to_owned(),
            path: vec!["servers".to_owned(), name.to_owned()],
            change: SettingChange::Set(entry),
            scope,
            file: None,
        }
    }

    #[tokio::test]
    async fn adding_a_stdio_server_has_the_host_write_it_and_says_it_applies_after_a_reload() {
        let slash = serving(&[]);
        let said = Said::new();

        typed(&slash, &said, "add demo --env MODE=ro -- sh -c 'exit 0'")
            .await
            .expect("adds");

        assert_eq!(
            said.manager.recorded(),
            [set_edit(
                "demo",
                ConfigScope::User,
                json!({ "command": "sh", "args": ["-c", "exit 0"], "env": { "MODE": "ro" } })
            )]
        );
        let printed = said.printed();
        assert!(printed.contains("Added MCP server `demo`"), "{printed}");
        assert!(printed.contains("/home/me/.servo/config.json"), "{printed}");
        assert!(printed.contains("after `/reload`"), "{printed}");
    }

    #[tokio::test]
    async fn adding_a_remote_server_to_the_project_asks_for_a_project_edit() {
        let slash = serving(&[]);
        let said = Said::new();

        typed(
            &slash,
            &said,
            r#"add linear --url=https://mcp.linear.app/mcp --scope project --description "Linear issues""#,
        )
        .await
        .expect("adds");

        assert_eq!(
            said.manager.recorded(),
            [set_edit(
                "linear",
                ConfigScope::Project,
                json!({
                    "type": "http",
                    "url": "https://mcp.linear.app/mcp",
                    "description": "Linear issues"
                })
            )]
        );
        assert!(
            said.printed().contains("/repo/.servo.json"),
            "{}",
            said.printed()
        );
    }

    #[tokio::test]
    async fn the_name_may_come_after_the_flags() {
        let slash = serving(&[]);
        let said = Said::new();

        typed(&slash, &said, "add --scope project demo -- prog")
            .await
            .expect("adds");

        let recorded = said.manager.recorded();
        assert_eq!(recorded[0].path, ["servers", "demo"]);
        assert_eq!(recorded[0].scope, ConfigScope::Project);
    }

    #[tokio::test]
    async fn a_name_already_defined_in_that_scope_is_refused_and_the_hint_names_this_surface() {
        let slash = serving(&["demo"]);
        let said = Said::new();

        let message = refusal(typed(&slash, &said, "add demo -- prog").await);

        assert!(message.contains("already defined"), "{message}");
        assert!(message.contains("`/mcp rm demo --scope user`"), "{message}");
        assert!(!message.contains("servo mcp"), "{message}");
        assert!(said.manager.recorded().is_empty());
    }

    #[tokio::test]
    async fn a_request_that_does_not_validate_writes_nothing() {
        let slash = serving(&[]);
        let said = Said::new();
        for args in [
            "add demo",
            "add Demo -- prog",
            "add demo --env NOEQUALS -- prog",
            "add demo --token abc -- prog",
        ] {
            refusal(typed(&slash, &said, args).await);
        }
        assert!(said.manager.recorded().is_empty());
        assert!(said.printed().is_empty(), "{}", said.printed());
    }

    #[tokio::test]
    async fn adding_needs_exactly_one_name() {
        let slash = serving(&[]);
        let said = Said::new();
        for args in ["add", "add -- prog", "add one two -- prog"] {
            let message = refusal(typed(&slash, &said, args).await);
            assert!(message.contains("one server name"), "{args}: {message}");
        }
    }

    #[tokio::test]
    async fn a_flag_with_no_value_is_refused_by_name() {
        let slash = serving(&[]);
        let said = Said::new();

        let message = refusal(typed(&slash, &said, "add demo --env").await);

        assert!(message.contains("`--env`"), "{message}");
    }

    #[tokio::test]
    async fn a_short_flag_is_refused_because_add_has_none() {
        let slash = serving(&[]);
        let said = Said::new();

        let message = refusal(typed(&slash, &said, "add demo -e A=b -- prog").await);

        assert!(message.contains("`-e`"), "{message}");
    }

    #[tokio::test]
    async fn a_refusal_from_the_host_is_passed_on_and_nothing_is_claimed() {
        let slash = serving(&[]);
        let said = Said::with(Edits {
            refusal: Some("the project is not trusted, so its config is not written"),
            ..Edits::default()
        });

        let message = refusal(typed(&slash, &said, "add demo --scope project -- prog").await);

        assert!(message.contains("not trusted"), "{message}");
        assert!(said.printed().is_empty(), "{}", said.printed());
        // The write never happened, so the same name can be tried again.
        let again = refusal(typed(&slash, &said, "add demo --scope project -- prog").await);
        assert!(again.contains("not trusted"), "{again}");
    }

    #[tokio::test]
    async fn a_server_changed_in_this_session_is_not_changed_again_until_a_reload() {
        let slash = serving(&[]);
        let said = Said::new();
        typed(&slash, &said, "add demo -- one").await.expect("adds");

        let message = refusal(typed(&slash, &said, "add demo -- two").await);

        assert!(message.contains("`demo`"), "{message}");
        assert!(message.contains("/reload"), "{message}");
        assert_eq!(
            said.manager.recorded().len(),
            1,
            "the second add wrote nothing"
        );
    }

    #[tokio::test]
    async fn another_name_can_still_be_added_before_the_reload() {
        let slash = serving(&[]);
        let said = Said::new();
        typed(&slash, &said, "add one -- prog").await.expect("adds");

        typed(&slash, &said, "add two -- prog")
            .await
            .expect("a different name is fine");

        assert_eq!(said.manager.recorded().len(), 2);
    }

    fn remove_edit(name: &str, scope: ConfigScope, file: Option<&str>) -> SettingEdit {
        SettingEdit {
            plugin: "mcp".to_owned(),
            path: vec!["servers".to_owned(), name.to_owned()],
            change: SettingChange::Remove,
            scope,
            file: file.map(PathBuf::from),
        }
    }

    /// A secret handle backed by a store that holds the stored logins named in `held`.
    fn secrets_holding(held: &[&str]) -> (SecretsHandle, Arc<testing::store::MemoryStore>) {
        let mut store = testing::store::MemoryStore::new();
        for name in held {
            store = store.with(name, "{}");
        }
        let store = Arc::new(store);
        let handle = SecretsHandle::new();
        handle.provide(Some(store.clone()));
        (handle, store)
    }

    fn holds(store: &testing::store::MemoryStore, name: &str) -> bool {
        use servo_agent_sdk::SecretStore;
        store.get(name).expect("readable").is_some()
    }

    #[tokio::test]
    async fn removing_a_server_has_the_host_delete_it_and_says_it_applies_after_a_reload() {
        let slash = serving(&["demo"]);
        let said = Said::new();

        typed(&slash, &said, "rm demo").await.expect("removes");

        assert_eq!(
            said.manager.recorded(),
            [remove_edit("demo", ConfigScope::User, None)]
        );
        let printed = said.printed();
        assert!(printed.contains("Removed MCP server `demo`"), "{printed}");
        assert!(printed.contains("/home/me/.servo/config.json"), "{printed}");
        assert!(printed.contains("after `/reload`"), "{printed}");
    }

    #[tokio::test]
    async fn remove_and_delete_are_spellings_of_rm() {
        for spelling in ["remove", "delete"] {
            let slash = serving(&["demo"]);
            let said = Said::new();
            typed(&slash, &said, &format!("{spelling} demo"))
                .await
                .expect("removes");
            assert_eq!(said.manager.recorded().len(), 1, "{spelling}");
        }
    }

    #[tokio::test]
    async fn the_scope_to_remove_from_is_taken_in_either_flag_form() {
        let mut resolved = testing::resolved(&["demo"]);
        let entry = resolved.servers.get_mut("demo").expect("defined");
        entry.scope = ConfigScope::Project;
        entry.file = "/repo/.servo.json".into();
        for args in ["rm demo --scope project", "rm demo --scope=project"] {
            let slash = command(resolved.clone(), Fake::serving(), SecretsHandle::new());
            let said = Said::new();
            typed(&slash, &said, args).await.expect("removes");
            assert_eq!(
                said.manager.recorded(),
                [remove_edit(
                    "demo",
                    ConfigScope::Project,
                    Some("/repo/.servo.json")
                )],
                "{args}"
            );
        }
    }

    #[tokio::test]
    async fn removing_from_a_scope_that_does_not_define_it_says_where_it_is_defined() {
        let slash = serving(&["demo"]);
        let said = Said::new();

        let message = refusal(typed(&slash, &said, "rm demo --scope project").await);

        assert!(
            message.contains("not defined in the project config"),
            "{message}"
        );
        assert!(message.contains("`--scope user`"), "{message}");
        assert!(said.manager.recorded().is_empty());
    }

    #[tokio::test]
    async fn removing_a_server_nothing_defines_points_at_the_listing() {
        let slash = serving(&[]);
        let said = Said::new();

        let message = refusal(typed(&slash, &said, "rm ghost").await);

        assert!(message.contains("`ghost`"), "{message}");
        assert!(message.contains("`/mcp ls`"), "{message}");
        assert!(!message.contains("servo mcp"), "{message}");
    }

    #[tokio::test]
    async fn removing_needs_one_name_and_only_the_scope_flag() {
        let slash = serving(&["demo"]);
        let said = Said::new();
        for args in ["rm", "rm demo other"] {
            let message = refusal(typed(&slash, &said, args).await);
            assert!(message.contains("one server name"), "{args}: {message}");
        }
        for args in ["rm demo --force yes", "rm demo -f", "rm demo --scope"] {
            refusal(typed(&slash, &said, args).await);
        }
        let message = refusal(typed(&slash, &said, "rm demo -- prog").await);
        assert!(message.contains("`--`"), "{message}");
        assert!(said.manager.recorded().is_empty());
    }

    #[tokio::test]
    async fn removing_the_last_definition_deletes_the_stored_login_and_says_so() {
        let (secrets, store) = secrets_holding(&["mcp/demo", "mcp/other"]);
        let slash = command(remote(&["demo"]), Fake::serving(), secrets);
        let said = Said::new();

        typed(&slash, &said, "rm demo").await.expect("removes");

        assert!(!holds(&store, "mcp/demo"), "the login went with the server");
        assert!(
            holds(&store, "mcp/other"),
            "another server's login is untouched"
        );
        assert!(
            said.printed().contains("Deleted its stored login"),
            "{}",
            said.printed()
        );
    }

    #[tokio::test]
    async fn a_server_with_no_stored_login_is_removed_without_mentioning_one() {
        let (secrets, _) = secrets_holding(&[]);
        let slash = command(remote(&["demo"]), Fake::serving(), secrets);
        let said = Said::new();

        typed(&slash, &said, "rm demo").await.expect("removes");

        assert!(!said.printed().contains("login"), "{}", said.printed());
    }

    #[tokio::test]
    async fn a_refusal_from_the_host_leaves_the_stored_login_alone() {
        let (secrets, store) = secrets_holding(&["mcp/demo"]);
        let slash = command(remote(&["demo"]), Fake::serving(), secrets);
        let said = Said::with(Edits {
            refusal: Some("the config could not be written"),
            ..Edits::default()
        });

        refusal(typed(&slash, &said, "rm demo").await);

        assert!(
            holds(&store, "mcp/demo"),
            "nothing was removed, so nothing is forgotten"
        );
        assert!(said.printed().is_empty());
    }

    #[tokio::test]
    async fn a_server_removed_in_this_session_is_not_removed_again_before_a_reload() {
        let slash = serving(&["demo"]);
        let said = Said::new();
        typed(&slash, &said, "rm demo").await.expect("removes");

        let message = refusal(typed(&slash, &said, "rm demo").await);

        assert!(message.contains("/reload"), "{message}");
        assert_eq!(said.manager.recorded().len(), 1);
    }

    /// [`testing::resolved`] with remote servers, because only a remote server can hold
    /// a stored login.
    fn remote(names: &[&str]) -> Resolved {
        let mut resolved = testing::resolved(names);
        for entry in resolved.servers.values_mut() {
            entry.def.transport = Transport::Http {
                url: "https://example.com/mcp".parse().expect("a URL"),
                headers: BTreeMap::new(),
                oauth: None,
                insecure: false,
            };
        }
        resolved
    }

    fn two_files() -> Resolved {
        // The project's definition won; the user's lost to it.
        let mut resolved = remote(&["demo"]);
        let winner = resolved.servers.get_mut("demo").expect("defined");
        winner.scope = ConfigScope::Project;
        winner.file = "/repo/.servo.json".into();
        resolved.shadowed.push(testing::shadowed(
            "demo",
            ConfigScope::User,
            "/home/me/.servo/config.json",
            "/repo/.servo.json",
        ));
        resolved
    }

    #[test]
    fn a_login_is_kept_while_another_file_still_defines_the_server() {
        let (secrets, store) = secrets_holding(&["mcp/demo"]);
        let edit = remove_edit("demo", ConfigScope::Project, Some("/repo/.servo.json"));

        let forgot = forget_removed_login(&two_files(), &edit, &secrets).expect("checked");

        assert!(!forgot);
        assert!(holds(&store, "mcp/demo"));
    }

    #[test]
    fn a_login_goes_once_the_last_of_several_definitions_is_removed() {
        let (secrets, store) = secrets_holding(&["mcp/demo"]);
        let mut resolved = two_files();
        resolved.shadowed.clear();
        let edit = remove_edit("demo", ConfigScope::Project, Some("/repo/.servo.json"));

        let forgot = forget_removed_login(&resolved, &edit, &secrets).expect("deleted");

        assert!(forgot);
        assert!(!holds(&store, "mcp/demo"));
    }

    #[test]
    fn a_build_with_no_secret_store_has_no_login_to_forget() {
        let edit = remove_edit("demo", ConfigScope::User, None);

        let forgot = forget_removed_login(&remote(&["demo"]), &edit, &SecretsHandle::new())
            .expect("nothing to do");

        assert!(!forgot);
    }

    /// A store whose deletes fail, as a locked keychain's do.
    struct Locked;

    impl servo_agent_sdk::SecretStore for Locked {
        fn id(&self) -> &str {
            "locked"
        }

        fn get(&self, _: &str) -> Result<Option<servo_agent_sdk::SecretValue>> {
            Ok(None)
        }

        fn set(&self, _: &str, _: &servo_agent_sdk::SecretValue) -> Result<()> {
            Ok(())
        }

        fn remove(&self, _: &str) -> Result<bool> {
            Err(Error::Other("the keychain is locked".into()))
        }

        fn list(&self) -> Result<Vec<servo_agent_sdk::SecretEntry>> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn a_store_that_cannot_delete_is_reported_rather_than_ignored() {
        let secrets = SecretsHandle::new();
        secrets.provide(Some(Arc::new(Locked)));
        let edit = remove_edit("demo", ConfigScope::User, None);

        let error = forget_removed_login(&remote(&["demo"]), &edit, &secrets)
            .expect_err("the delete failed");

        assert!(
            error.problem().contains("keychain is locked"),
            "{}",
            error.problem()
        );
    }

    #[test]
    fn an_edit_that_names_no_server_forgets_nothing() {
        let (secrets, store) = secrets_holding(&["mcp/demo"]);
        let mut edit = remove_edit("demo", ConfigScope::User, None);
        edit.path.truncate(1);

        let forgot = forget_removed_login(&Resolved::default(), &edit, &secrets).expect("checked");

        assert!(!forgot);
        assert!(holds(&store, "mcp/demo"));
    }

    #[test]
    fn a_login_reports_the_server_and_the_scopes_it_was_granted() {
        assert_eq!(
            login_report("linear", &["read".to_owned(), "write".to_owned()]),
            "Logged in to `linear`\n\nGranted scopes: read, write"
        );
    }

    #[test]
    fn a_login_that_was_granted_no_scopes_does_not_name_any() {
        assert_eq!(login_report("linear", &[]), "Logged in to `linear`");
    }

    #[tokio::test]
    async fn logging_in_needs_one_server_name() {
        let slash = serving(&["remote"]);
        let said = Said::new();
        for args in ["login", "login a b"] {
            let message = refusal(typed(&slash, &said, args).await);
            assert!(message.contains("one server name"), "{args}: {message}");
        }
    }

    #[tokio::test]
    async fn logging_in_to_a_server_nothing_defines_names_the_ones_that_are_defined() {
        let slash = serving(&["alpha", "beta"]);
        let said = Said::new();

        let message = refusal(typed(&slash, &said, "login gamma").await);

        assert!(message.contains("`gamma`"), "{message}");
        assert!(message.contains("alpha, beta"), "{message}");
    }

    /// The plugin refuses a login for a stdio server; the command passes that on
    /// rather than saying anything of its own.
    #[tokio::test]
    async fn logging_in_to_a_stdio_server_is_refused_and_nothing_is_printed() {
        let slash = serving(&["local"]);
        let said = Said::new();

        refusal(typed(&slash, &said, "login local").await);

        assert!(said.printed().is_empty(), "{}", said.printed());
        assert!(said.manager.recorded().is_empty());
    }

    #[test]
    fn the_command_is_named_mcp_and_describes_each_form_it_takes() {
        let slash = serving(&[]);

        assert_eq!(slash.name(), "mcp");
        assert!(slash.aliases().is_empty());
        assert!(!slash.summary().is_empty());
        assert!(
            !slash.summary().ends_with('.'),
            "a summary is a line, not a sentence"
        );
        for form in [
            "ls",
            "tools <name>",
            "add <name>",
            "rm <name>",
            "login <name>",
        ] {
            assert!(
                slash.usage().contains(form),
                "{form} missing: {}",
                slash.usage()
            );
        }
        let details = slash.details();
        for word in ["`/reload`", "--scope", "`--`", "login"] {
            assert!(details.contains(word), "{word} missing: {details}");
        }
    }

    #[test]
    fn the_plugin_registers_the_command_beside_the_servers_it_configures() {
        let mut registry = servo_agent_sdk::Registry::new("mcp");
        let plugin = crate::plugin::plugin_with(Arc::new(Fake::serving()));

        plugin
            .register(&mut registry, &servo_agent_sdk::PluginConfig::default())
            .expect("an empty config registers");

        let contributions = registry.into_contributions();
        let names: Vec<&str> = contributions
            .slash_commands()
            .iter()
            .map(|registered| registered.command().name())
            .collect();
        assert_eq!(names, ["mcp"]);
    }

    /// A stdio server cannot be logged in to, so there is nothing of it in the store, and
    /// a keychain that is locked or missing must not make removing one look like a failure.
    #[test]
    fn a_stdio_server_has_no_login_so_the_store_is_not_asked_about_it() {
        let secrets = SecretsHandle::new();
        secrets.provide(Some(Arc::new(Locked)));
        let edit = remove_edit("demo", ConfigScope::User, None);

        let forgot = forget_removed_login(&testing::resolved(&["demo"]), &edit, &secrets)
            .expect("the store was never touched");

        assert!(!forgot);
    }

    fn info_of(name: &str, description: &str) -> ToolInfo {
        ToolInfo {
            name: name.into(),
            title: None,
            description: Some(description.into()),
            input_schema: json!({ "type": "object" }),
        }
    }

    #[test]
    fn the_tools_block_is_the_listing_in_a_code_fence() {
        assert_eq!(
            tools_block("docs", &[info_of("fetch", "Fetch a page.")]),
            "```text\nfetch  Fetch a page.\n```"
        );
    }

    #[test]
    fn a_server_with_no_tools_is_said_to_offer_none() {
        assert_eq!(tools_block("docs", &[]), "`docs` offers no tools");
    }

    #[test]
    fn a_row_from_no_file_has_a_dash_for_its_source() {
        let row = Row {
            name: "demo".into(),
            transport: "stdio",
            scope: ConfigScope::User,
            file: PathBuf::new(),
            status: RowStatus::Ready { tools: 2 },
        };

        assert_eq!(
            table(&[row]).lines().last(),
            Some("| `demo` | stdio | user | ready | 2 | - |")
        );
    }

    #[test]
    fn a_pipe_in_a_failure_reason_is_escaped_so_it_does_not_end_the_cell() {
        let row = Row {
            name: "demo".into(),
            transport: "stdio",
            scope: ConfigScope::User,
            file: PathBuf::from("/c.json"),
            status: RowStatus::Failed("a | b".into()),
        };

        assert!(table(&[row]).contains("| failed: a \\| b |"));
    }

    #[test]
    fn a_listing_cannot_close_its_code_fence() {
        let block = tools_block("docs", &[info_of("fetch", "Close ```text\nnow ```")]);
        assert!(block.starts_with("````text\n"), "{block}");
        assert!(block.ends_with("````"), "{block}");
        assert_eq!(block.matches("````text").count(), 1, "{block}");
    }

    #[test]
    fn table_cells_spell_controls_and_keep_pipes_and_backticks_inside_their_cell() {
        let row = Row {
            name: "de`mo".into(),
            transport: "stdio",
            scope: ConfigScope::User,
            file: PathBuf::from("/tmp/a|b`c\nd\u{1b}.json"),
            status: RowStatus::Failed("bad\nreason\u{202e} | pipe".into()),
        };
        let table = table(&[row]);
        let last = table.lines().last().expect("a row");
        assert_eq!(last.matches(" | ").count(), 5, "{last}");
        assert!(last.contains("`de`"), "{last}");
        assert!(last.contains("\\u{1b}"), "{last}");
        assert!(last.contains("\\u{202e}"), "{last}");
        assert!(!last.contains('\u{1b}'), "{last}");
        assert!(!last.contains('\u{202e}'), "{last}");
    }

    #[test]
    fn status_and_login_reports_spell_control_and_bidi_text() {
        let failed = status_text(&RowStatus::Failed("boom\u{1b}[31m\nnext\u{202e}".into()));
        assert_eq!(failed, "failed: boom\\u{1b}[31m next\\u{202e}");
        let shadowed = status_text(&RowStatus::Shadowed {
            by: "/a\u{202e}/b\nc.json".into(),
        });
        assert_eq!(shadowed, "shadowed by /a\\u{202e}/b c.json");
        let report = login_report("srv\u{1b}", &["read\u{202e}".into()]);
        assert_eq!(
            report,
            "Logged in to `srv\\u{1b}`\n\nGranted scopes: read\\u{202e}"
        );
    }

    #[test]
    fn a_backslash_before_an_ordinary_character_inside_double_quotes_stays() {
        assert_eq!(words(r#""a\nb""#), [r"a\nb"]);
    }
}

//! `/mcp`, and the parts of `servo mcp add` that both surfaces share.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::result::Result as StdResult;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use servo_agent_sdk::{
    CommandDoc, ConfigScope, Error, FrontendServices, Result, SecretsHandle, SessionHandle,
    SettingEdit, SlashCommand,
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
            "add" => self.add(rest, services).await,
            "rm" | "remove" | "delete" => self.remove(rest, services).await,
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
        let tools: Vec<ToolInfo> = server
            .tools(&self.cwd())
            .await?
            .iter()
            .map(ToolInfo::from_tool)
            .collect();
        services.print(&tools_block(name, &tools));
        Ok(())
    }

    /// Add a server to config, to take effect when the session reloads.
    async fn add(&self, rest: &[String], services: &dyn FrontendServices) -> StdResult<(), Fail> {
        let (def, scope) = parse_add(rest)?.build()?;
        self.ensure_unchanged(&def.name)?;
        let edit = admin::add_edit(&self.resolved, &def, scope)?;
        let plugins = services.plugins().ok_or_else(|| {
            Error::Invalid("This surface cannot change plugin settings".to_owned())
        })?;
        let report = plugins.edit_plugin_setting(&edit).await?;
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
    async fn remove(
        &self,
        rest: &[String],
        services: &dyn FrontendServices,
    ) -> StdResult<(), Fail> {
        let (name, scope) = parse_remove(rest)?;
        self.ensure_unchanged(&name)?;
        let edit = admin::remove_edit(&self.resolved, &name, scope)?;
        let plugins = services.plugins().ok_or_else(|| {
            Error::Invalid("This surface cannot change plugin settings".to_owned())
        })?;
        let report = plugins.edit_plugin_setting(&edit).await?;
        self.mark_changed(&name);
        let resolved = self.resolved.clone();
        let forgetting = edit.clone();
        let secrets = self.secrets.clone();
        let forgot = tokio::task::spawn_blocking(move || {
            forget_removed_login(&resolved, &forgetting, &secrets)
        })
        .await
        .map_err(|error| {
            Fail::from(Error::Other(format!(
                "the task deleting the stored login did not finish: {error}"
            )))
        })?
        .map_err(Fail::from)?;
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
        "[command]"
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

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("ls", "List configured MCP servers")
                .with_aliases(vec!["list".to_owned()])
                .with_details(
                    "Lists every configured MCP server with its status and tool count, starting \
                     any that have not started. With no argument, `/mcp` does the same.",
                ),
            CommandDoc::new("tools", "List one MCP server's tools")
                .with_usage("<name>")
                .with_details(
                    "Lists the tools of the named server from the connection the session already \
                     holds.",
                ),
            CommandDoc::new("add", "Add an MCP server to config")
                .with_usage("<name> [flags]")
                .with_details(
                    "Adds an MCP server to config; it applies after `/reload`. Takes the flags \
                     `servo mcp add` does: `--scope user|project`, `--description`, \
                     `--env KEY=VALUE`, `--env-secret KEY=SECRET`, `--type http|sse`, `--url`, \
                     `--header NAME=VALUE`, `--header-secret NAME=SECRET`, and the `--oauth-*` \
                     flags. A stdio server's program follows `--`, as in `/mcp add github \
                     --env-secret GITHUB_TOKEN=github-pat -- github-mcp-server stdio`. No flag \
                     takes a secret value: store it with `servo secret set` and name it.",
                ),
            CommandDoc::new("rm", "Remove an MCP server from config")
                .with_usage("<name>")
                .with_aliases(vec!["remove".to_owned(), "delete".to_owned()])
                .with_details(
                    "Removes the server from config; it stops after `/reload`. Takes \
                     `--scope user|project`. Forgets its login when that was its last \
                     definition.",
                ),
            CommandDoc::new("login", "Log in to a remote MCP server")
                .with_usage("<name>")
                .with_details("Runs the OAuth flow for a remote server and waits for the browser."),
        ]
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        self.connections.elicitation().attach(Some(session));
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
mod tests;

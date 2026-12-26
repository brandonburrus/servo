//! `/mcp`: the same operations as `servo mcp`, typed into a session.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::result::Result as StdResult;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use servo_agent_sdk::{
    CommandDoc, ConfigScope, Error, FrontendServices, NoticeKind, Result, SecretsHandle,
    SessionHandle, SlashCommand,
};

use crate::admin::{self, Row, RowStatus, ToolInfo};
use crate::config::Resolved;
use crate::connection::Connections;
use crate::error::McpError;
use crate::escape::escape_line;
use crate::surface::{
    ADD_FLAGS, AddRequest, forget_removed_login, login_report, logout_report, once, parse_scope,
    status_text, tool_listing, unknown_flag,
};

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
                let hint = if error.hint().contains("servo mcp approve") {
                    error.hint().to_owned()
                } else {
                    error.hint().replace("servo mcp ", "/mcp ")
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
            "logout" => self.logout(rest, services).await,
            other => Err(McpError::usage(
                format!("{other} is not a form of /mcp"),
                "the forms are ls, tools <name>, add <name> ..., rm <name>, login <name>, and logout <name>",
            )
            .into()),
        }
    }

    /// The tools of one server, from the connection the session already holds.
    async fn tools(&self, rest: &[String], services: &dyn FrontendServices) -> StdResult<(), Fail> {
        let [name] = rest else {
            return Err(McpError::usage(
                "/mcp tools takes one server name",
                "run /mcp ls to see the servers",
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
        services.done();
        services.notice(
            NoticeKind::Feedback,
            &format!(
                "Added MCP server {} to {}; it applies after /reload",
                def.name,
                report.file.display()
            ),
        );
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
            "Removed MCP server {name} from {}; it stops after /reload",
            report.file.display()
        );
        if forgot {
            text.push_str("\n\nDeleted its stored login");
        }
        services.done();
        services.notice(NoticeKind::Feedback, &text);
        Ok(())
    }

    /// Run the OAuth login for a remote server. The browser flow can take minutes, and
    /// the authorization URL is printed as soon as there is one, so it can be opened by
    /// hand when the browser does not.
    async fn login(&self, rest: &[String], services: &dyn FrontendServices) -> StdResult<(), Fail> {
        let [name] = rest else {
            return Err(McpError::usage(
                "/mcp login takes one server name",
                "run /mcp ls to see the servers",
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
        services.notice(NoticeKind::Feedback, &login_report(name, &scopes));
        Ok(())
    }

    /// Delete a server's stored login and keep its entry. The session's connection reads
    /// the login for each request, so the next one is refused with no reload.
    async fn logout(
        &self,
        rest: &[String],
        services: &dyn FrontendServices,
    ) -> StdResult<(), Fail> {
        let [name] = rest else {
            return Err(McpError::usage(
                "/mcp logout takes one server name",
                "run /mcp ls to see the servers",
            )
            .into());
        };
        let (resolved, server) = (self.resolved.clone(), name.clone());
        let secrets = self.secrets.clone();
        // A keychain can wait on a prompt of the system.
        let was = tokio::task::spawn_blocking(move || admin::logout(&resolved, &server, &secrets))
            .await
            .map_err(|error| {
                Fail::from(Error::Other(format!(
                    "the task deleting the stored login did not finish: {error}"
                )))
            })??;
        services.notice(NoticeKind::Feedback, &logout_report(name, was));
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
                format!("{name} was already changed in this session"),
                "run /reload so the session sees the change, then try again",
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
        "List, add, remove, or log in and out of MCP servers"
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
         `login <name>` runs the OAuth flow for a remote server and waits for the browser, and \
         `logout <name>` deletes the stored login and keeps the entry."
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
            CommandDoc::new("logout", "Delete an MCP server's stored login")
                .with_usage("<name>")
                .with_details(
                    "Deletes the server's stored login and keeps its entry. The service may still \
                     list the access it gave Servo, which only its own settings can revoke.",
                ),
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
                            format!("--{flag} needs a value"),
                            format!("write --{flag} <value>, or --{flag}=<value>"),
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
            "/mcp add takes one server name",
            "write the name once, with the program after --: /mcp add github -- github-mcp-server stdio",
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
            "/mcp rm takes one server name",
            "run /mcp ls to see the servers",
        ));
    };
    if !sorted.program.is_empty() {
        return Err(McpError::usage(
            "/mcp rm takes no -- and no program",
            "name the server and, if needed, --scope user or --scope project",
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
        return format!("{} offers no tools", escape_line(name));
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
        format!("/mcp {form} takes no arguments"),
        format!("run /mcp {form} on its own"),
    ))
}

/// The server listing as a markdown table.
fn table(rows: &[Row]) -> String {
    if rows.is_empty() {
        return "No MCP servers are configured\n\nAdd one with /mcp add <name> -- <command> [args...], \
                or /mcp add <name> --url <url> for a remote server"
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
pub(crate) mod tests;

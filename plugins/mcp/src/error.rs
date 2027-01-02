//! What can go wrong between a config entry and a tool result.

use std::fmt;

use servo_agent_plugin_sdk::helpers::flags::Misuse;

use crate::escape::{escape, flatten};

/// A failure the plugin reports, as a problem and the hint that fixes it.
///
/// Surfaces print these in the standard `error:`/`hint:` shape, and a command
/// prints the problem and exits 1, so both parts are written to be read by a person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpError {
    kind: Kind,
    problem: String,
    /// How much of `problem` says what went wrong. After it comes what the server wrote, and
    /// then the advice.
    reason: usize,
    wrote: Option<Box<Wrote>>,
    advice: Option<String>,
    hint: String,
    /// What to do about it in a session, where `hint` names a command for the shell.
    session_hint: Option<String>,
}

/// What a server wrote to its standard error before a failure.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Wrote {
    text: String,
    /// Whether the program was gone before it had answered at all.
    ended: bool,
}

/// What kind of failure, for the callers that react to it rather than print it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The configuration is wrong.
    Config,
    /// A server could not be started or reached.
    Connect,
    /// The server wants a login that has not happened.
    NeedsLogin,
    /// The project defines the server, but its exact definition is not approved.
    NeedsApproval,
    /// A secret the entry names is not stored.
    MissingSecret,
    /// A request failed after the server was reached.
    Request,
    /// The entry turns the server off.
    Disabled,
    /// The caller asked for something that does not exist or is not allowed.
    Usage,
}

impl McpError {
    pub(crate) fn new(kind: Kind, problem: impl Into<String>, hint: impl Into<String>) -> Self {
        let problem = escape(&problem.into()).into_owned();
        let hint = hint.into();
        Self {
            kind,
            reason: problem.len(),
            problem,
            wrote: None,
            advice: None,
            hint: escape(&hint).into_owned(),
            session_hint: None,
        }
    }

    /// With what to do in a session instead, for a hint that names a `servo mcp` command.
    pub(crate) fn in_session(mut self, hint: impl Into<String>) -> Self {
        self.session_hint = Some(escape(&hint.into()).into_owned());
        self
    }

    /// With what to do about it, which is part of the problem from then on: a listing has no
    /// hints, and this is not to be missed there.
    pub(crate) fn with_advice(mut self, advice: Option<String>) -> Self {
        if let Some(advice) = advice {
            let advice = escape(&advice).into_owned();
            self.problem.push('\n');
            self.problem.push_str(&advice);
            self.advice = Some(advice);
        }
        self
    }

    /// With what the server wrote, if anything. It is part of the problem from then on.
    pub(crate) fn with_wrote(mut self, text: Option<String>, ended: bool) -> Self {
        let text = text.map(|text| escape(&text).into_owned());
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            self.problem.push_str(". The server wrote:\n");
            self.problem.push_str(&text);
            self.wrote = Some(Box::new(Wrote { text, ended }));
        }
        self
    }

    pub(crate) fn config(problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self::new(Kind::Config, problem, hint)
    }

    pub(crate) fn usage(problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self::new(Kind::Usage, flatten(&problem.into()), flatten(&hint.into()))
    }

    pub(crate) fn connect(server: &str, detail: impl fmt::Display) -> Self {
        Self::new(
            Kind::Connect,
            format!("mcp server {server} could not be reached: {detail}"),
            "run servo mcp ls to see its status, and check its entry in the config",
        )
        .in_session("run /mcp ls to see its status, and check its entry in the config")
    }

    pub(crate) fn disabled(server: &str, scope: &str) -> Self {
        Self::new(
            Kind::Disabled,
            format!("mcp server {server} is disabled"),
            format!("turn it on with servo mcp enable {server} --scope {scope}"),
        )
        .in_session("open /mcp to turn it on")
    }

    pub(crate) fn needs_login(server: &str) -> Self {
        Self::new(
            Kind::NeedsLogin,
            format!("mcp server {server} needs authorization"),
            format!("run servo mcp login {server} in a terminal, or /mcp login {server}"),
        )
        .in_session(format!("run /mcp login {server}"))
    }

    /// The login holds, and does not cover what was asked for.
    pub(crate) fn needs_scopes(server: &str, scopes: &str) -> Self {
        Self::new(
            Kind::Request,
            format!(
                "mcp server {server} needs a login with more access: {}",
                flatten(scopes)
            ),
            format!(
                "add these scopes to oauth.scopes in the server's entry, then run servo mcp login {server} in a terminal, or /mcp login {server}"
            ),
        )
    }

    pub(crate) fn needs_approval(server: &str) -> Self {
        Self::new(
            Kind::NeedsApproval,
            format!(
                "mcp server {server} is defined by the project but its current definition is not approved"
            ),
            format!("run servo mcp approve {server} in a terminal, then start a new session"),
        )
        .in_session("open /mcp to review it")
    }

    pub(crate) fn missing_secret(server: &str, secret: &str) -> Self {
        Self::new(
            Kind::MissingSecret,
            format!("mcp server {server} refers to the secret {secret}, which is not stored"),
            format!("store it with servo secret set {secret}, or fix the entry"),
        )
    }

    pub(crate) fn no_secret_store(server: &str, secret: &str) -> Self {
        Self::new(
            Kind::MissingSecret,
            format!(
                "mcp server {server} refers to the secret {secret}, but this build has no secret store"
            ),
            "enable the secrets plugin, or write the value in the entry instead of a secret reference",
        )
    }

    pub(crate) fn request(server: &str, detail: impl fmt::Display) -> Self {
        Self::new(
            Kind::Request,
            format!("mcp server {server}: {detail}"),
            "run servo mcp ls to see whether the server is healthy",
        )
        .in_session("run /mcp ls to see whether the server is healthy")
    }

    /// What kind of failure this is.
    #[must_use]
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// What went wrong, in one line.
    #[must_use]
    pub fn problem(&self) -> &str {
        &self.problem
    }

    /// The problem without what the server wrote, and without advice.
    pub(crate) fn reason(&self) -> &str {
        &self.problem[..self.reason]
    }

    /// What to do about it that the problem says itself.
    pub(crate) fn advice(&self) -> Option<&str> {
        self.advice.as_deref()
    }

    /// What the server wrote before it failed.
    pub(crate) fn wrote(&self) -> Option<&str> {
        self.wrote.as_ref().map(|wrote| wrote.text.as_str())
    }

    /// Whether it is a program that wrote something and was gone before it answered.
    pub(crate) fn ended_at_once(&self) -> bool {
        self.wrote.as_ref().is_some_and(|wrote| wrote.ended)
    }

    /// What to do about it, for the command line.
    #[must_use]
    pub fn hint(&self) -> &str {
        &self.hint
    }

    /// What to do about it, for somebody in a session.
    pub(crate) fn session_hint(&self) -> &str {
        self.session_hint.as_deref().unwrap_or(&self.hint)
    }

    /// Whether the hint names another command, which is none for a question on a page.
    pub(crate) fn hints_at_command(&self) -> bool {
        self.session_hint.is_some()
    }
}

impl From<Misuse> for McpError {
    fn from(misuse: Misuse) -> Self {
        Self::usage(misuse.problem(), misuse.hint())
    }
}

impl fmt::Display for McpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.problem)
    }
}

impl std::error::Error for McpError {}

impl From<McpError> for servo_agent_plugin_sdk::Error {
    fn from(error: McpError) -> Self {
        Self::Invalid(error.problem)
    }
}

#[cfg(test)]
mod tests;

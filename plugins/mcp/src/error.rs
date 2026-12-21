//! What can go wrong between a config entry and a tool result.

use std::fmt;

use crate::escape::{escape, flatten};

/// A failure the plugin reports, as a problem and the hint that fixes it.
///
/// Surfaces print these in the standard `error:`/`hint:` shape, and a command
/// prints the problem and exits 1, so both parts are written to be read by a person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpError {
    kind: Kind,
    problem: String,
    hint: String,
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
    /// The caller asked for something that does not exist or is not allowed.
    Usage,
}

impl McpError {
    pub(crate) fn new(kind: Kind, problem: impl Into<String>, hint: impl Into<String>) -> Self {
        let problem = problem.into();
        let hint = hint.into();
        Self {
            kind,
            problem: escape(&problem).into_owned(),
            hint: escape(&hint).into_owned(),
        }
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
            format!("mcp server `{server}` could not be reached: {detail}"),
            "run `servo mcp ls` to see its status, and check its entry in the config",
        )
    }

    pub(crate) fn needs_login(server: &str) -> Self {
        Self::new(
            Kind::NeedsLogin,
            format!("mcp server `{server}` needs authorization"),
            format!("run `servo mcp login {server}` in a terminal, or `/mcp login {server}`"),
        )
    }

    pub(crate) fn needs_approval(server: &str) -> Self {
        Self::new(
            Kind::NeedsApproval,
            format!(
                "mcp server `{server}` is defined by the project but its current definition is not approved"
            ),
            format!("run `servo mcp approve {server}` in a terminal, then start a new session"),
        )
    }

    pub(crate) fn missing_secret(server: &str, secret: &str) -> Self {
        Self::new(
            Kind::MissingSecret,
            format!("mcp server `{server}` refers to the secret `{secret}`, which is not stored"),
            format!("store it with `servo secret set {secret}`, or fix the entry"),
        )
    }

    pub(crate) fn no_secret_store(server: &str, secret: &str) -> Self {
        Self::new(
            Kind::MissingSecret,
            format!(
                "mcp server `{server}` refers to the secret `{secret}`, but this build has no secret store"
            ),
            "enable the `secrets` plugin, or write the value in the entry instead of a secret reference",
        )
    }

    pub(crate) fn request(server: &str, detail: impl fmt::Display) -> Self {
        Self::new(
            Kind::Request,
            format!("mcp server `{server}`: {detail}"),
            "run `servo mcp ls` to see whether the server is healthy",
        )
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

    /// What to do about it.
    #[must_use]
    pub fn hint(&self) -> &str {
        &self.hint
    }
}

impl fmt::Display for McpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.problem)
    }
}

impl std::error::Error for McpError {}

impl From<McpError> for servo_agent_sdk::Error {
    fn from(error: McpError) -> Self {
        Self::Invalid(error.problem)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_error_names_the_server_and_both_ways_to_log_in() {
        let error = McpError::needs_login("linear");
        assert_eq!(error.kind(), Kind::NeedsLogin);
        assert_eq!(error.problem(), "mcp server `linear` needs authorization");
        assert!(error.hint().contains("servo mcp login linear"));
        assert!(error.hint().contains("/mcp login linear"));
    }

    #[test]
    fn a_missing_secret_error_names_the_secret_and_the_command_that_stores_it() {
        let error = McpError::missing_secret("github", "github-pat");
        assert_eq!(error.kind(), Kind::MissingSecret);
        assert!(error.problem().contains("`github-pat`"));
        assert!(error.hint().contains("servo secret set github-pat"));
    }

    #[test]
    fn a_build_without_a_secret_store_says_so_and_names_the_plugin() {
        let error = McpError::no_secret_store("github", "github-pat");
        assert_eq!(error.kind(), Kind::MissingSecret);
        assert!(error.problem().contains("no secret store"));
        assert!(error.hint().contains("`secrets` plugin"));
    }

    #[test]
    fn the_display_form_is_the_problem_alone() {
        let error = McpError::connect("github", "no such file");
        assert_eq!(
            error.to_string(),
            "mcp server `github` could not be reached: no such file"
        );
    }

    #[test]
    fn a_general_error_spells_controls_and_bidi_without_losing_newlines() {
        let error = McpError::new(
            Kind::Request,
            "first\u{1b}[31m\nsecond\u{202e}",
            "use\tthis\u{9b}",
        );
        assert_eq!(error.problem(), "first\\u{1b}[31m\nsecond\\u{202e}");
        assert_eq!(error.hint(), "use\tthis\\u{9b}");
        assert!(error.to_string().contains('\n'));
    }

    #[test]
    fn a_usage_error_is_folded_to_one_line_and_escaped() {
        let error = McpError::usage("flag\n--mode <a\tb\u{1b}c>", "try\u{202e} again");
        assert_eq!(error.problem(), "flag --mode <a b\\u{1b}c>");
        assert_eq!(error.hint(), "try\\u{202e} again");
    }

    #[test]
    fn converting_to_an_sdk_error_keeps_the_problem() {
        let error: servo_agent_sdk::Error = McpError::config("bad", "fix it").into();
        assert!(error.to_string().contains("bad"));
    }
}

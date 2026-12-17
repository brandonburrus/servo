//! The error shape every config problem uses.
//!
//! One rule: a person reading this on a terminal knows what to change. That means
//! naming the source (a file path, an environment variable, a flag), the key path,
//! and the fix, in two lines.

use std::fmt;
use std::path::Path;

use crate::trust::ProjectRoot;

/// A configuration problem, rendered as `error:` over a `hint:`.
///
/// The pieces are kept separate rather than pre-formatted so a caller can point at
/// the key that failed without re-parsing a string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigError {
    source: Option<String>,
    problem: String,
    hint: String,
    trust_gate: Option<ProjectTrustGate>,
}

/// The untrusted project config that stopped a load, or that a
/// `SkipUntrusted` load skipped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectTrustGate {
    root: ProjectRoot,
    keys: Vec<String>,
}

impl ProjectTrustGate {
    /// A refusal or skip for `root` covering the configured gated `keys`.
    pub fn new(root: ProjectRoot, keys: Vec<String>) -> Self {
        Self { root, keys }
    }

    /// The canonical project root the decision applies to.
    pub fn root(&self) -> &ProjectRoot {
        &self.root
    }

    /// The gated key paths in document order.
    pub fn keys(&self) -> &[String] {
        &self.keys
    }
}

impl ConfigError {
    /// A problem in a file, named by its path.
    pub fn file(path: &Path, problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            source: Some(path.display().to_string()),
            problem: problem.into(),
            hint: hint.into(),
            trust_gate: None,
        }
    }

    /// A problem with an environment variable, named as `$NAME`.
    pub fn env(name: &str, problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            source: Some(format!("${name}")),
            problem: problem.into(),
            hint: hint.into(),
            trust_gate: None,
        }
    }

    /// A problem with a command-line flag, named as `--flag`.
    pub fn flag(flag: &str, problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            source: Some(format!("--{flag}")),
            problem: problem.into(),
            hint: hint.into(),
            trust_gate: None,
        }
    }

    /// A problem with no single source, such as a required key nothing set.
    pub fn global(problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            source: None,
            problem: problem.into(),
            hint: hint.into(),
            trust_gate: None,
        }
    }

    /// A project config that needs explicit trust before it can be loaded.
    pub fn trust_required(gate: ProjectTrustGate) -> Self {
        let listed = gate.keys().join(", ");
        Self {
            source: None,
            problem: format!(
                "project `{}` is not trusted, and its config sets {listed}",
                gate.root()
            ),
            hint: format!(
                "run `servo trust grant` in `{}` to trust this project's config",
                gate.root()
            ),
            trust_gate: Some(gate),
        }
    }

    /// The typed trust refusal, when this error is one.
    pub fn trust_gate(&self) -> Option<&ProjectTrustGate> {
        self.trust_gate.as_ref()
    }

    /// Whatever the message points the reader at, if anything.
    pub fn source(&self) -> Option<&str> {
        self.source.as_deref()
    }

    /// What is wrong, without the `error:` prefix.
    pub fn problem(&self) -> &str {
        &self.problem
    }

    /// The suggested fix.
    pub fn hint(&self) -> &str {
        &self.hint
    }

    /// Attach a source to an error that was built without one.
    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Error: ")?;
        if let Some(source) = &self.source {
            write!(f, "{source} ")?;
        }
        writeln!(f, "{}", self.problem)?;
        write!(f, "Hint: {}", self.hint)
    }
}

impl std::error::Error for ConfigError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_error_renders_like_the_spec_example() {
        let error = ConfigError::file(
            Path::new("/repo/.servo.json"),
            "sets providers.openai.base_url, which only user config may set",
            "move it to ~/.servo/config.json or set SERVO_BASE_URL",
        );
        assert_eq!(
            error.to_string(),
            "Error: /repo/.servo.json sets providers.openai.base_url, which only user config may set\n\
             Hint: move it to ~/.servo/config.json or set SERVO_BASE_URL"
        );
    }

    #[test]
    fn a_sourceless_error_opens_with_the_problem() {
        let error = ConfigError::global("model is not set", "pass -m");
        assert_eq!(error.to_string(), "Error: model is not set\nHint: pass -m");
        assert_eq!(error.source(), None);
    }

    #[test]
    fn environment_and_flag_errors_name_their_source() {
        let env = ConfigError::env("SERVO_MODEL", "is empty", "unset it or give it a value");
        assert_eq!(env.source(), Some("$SERVO_MODEL"));
        assert_eq!(env.problem(), "is empty");
        let flag = ConfigError::flag("model", "is empty", "pass a model id");
        assert_eq!(flag.source(), Some("--model"));
        assert_eq!(flag.hint(), "pass a model id");
        assert_eq!(
            flag.with_source("--model=...").source(),
            Some("--model=...")
        );
    }
}

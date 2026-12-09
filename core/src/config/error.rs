//! The error shape every config problem uses.
//!
//! One rule: a person reading this on a terminal knows what to change. That means
//! naming the source (a file path, an environment variable, a flag), the key path,
//! and the fix, in two lines.

use std::fmt;
use std::path::Path;

/// A configuration problem, rendered as `error:` plus an indented `hint:`.
///
/// The pieces are kept separate rather than pre-formatted so a caller can point at
/// the key that failed without re-parsing a string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigError {
    source: Option<String>,
    problem: String,
    hint: String,
}

impl ConfigError {
    /// A problem in a file, named by its path.
    pub fn file(path: &Path, problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            source: Some(path.display().to_string()),
            problem: problem.into(),
            hint: hint.into(),
        }
    }

    /// A problem with an environment variable, named as `$NAME`.
    pub fn env(name: &str, problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            source: Some(format!("${name}")),
            problem: problem.into(),
            hint: hint.into(),
        }
    }

    /// A problem with a command-line flag, named as `--flag`.
    pub fn flag(flag: &str, problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            source: Some(format!("--{flag}")),
            problem: problem.into(),
            hint: hint.into(),
        }
    }

    /// A problem with no single source, such as a required key nothing set.
    pub fn global(problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            source: None,
            problem: problem.into(),
            hint: hint.into(),
        }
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
        f.write_str("error: ")?;
        if let Some(source) = &self.source {
            write!(f, "{source} ")?;
        }
        writeln!(f, "{}", self.problem)?;
        write!(f, "  hint: {}", self.hint)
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
            "error: /repo/.servo.json sets providers.openai.base_url, which only user config may set\n  \
             hint: move it to ~/.servo/config.json or set SERVO_BASE_URL"
        );
    }

    #[test]
    fn a_sourceless_error_opens_with_the_problem() {
        let error = ConfigError::global("model is not set", "pass -m");
        assert_eq!(
            error.to_string(),
            "error: model is not set\n  hint: pass -m"
        );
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

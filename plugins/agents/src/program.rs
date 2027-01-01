//! The owner's own Claude Code and Codex as agents: what the settings say of them, what
//! they say of themselves, and how each is started.
//!
//! Core starts a program and passes lines between it and the driver here, which knows its
//! protocol. Nothing in here starts or reads anything itself.

mod claude;
mod codex;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;
use servo_agent_plugin_sdk::{AgentProgram, Error, ProgramLaunch, ProgramVersion, Result};

use crate::PLUGIN_ID;

/// What the environment of a program has, so that no other program can be started from one
/// that Servo started as if the owner had done it.
pub const MARKER: &str = "SERVO_PROGRAM_AGENT";

/// The variables that a program gets as they are. What could sign it in as somebody else,
/// or have its work billed in place of the plan, is not here.
const KEPT: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "PATH",
    "LANG",
    "LANGUAGE",
    "TERM",
    "COLORTERM",
    "TMPDIR",
    "TZ",
    "SSH_AUTH_SOCK",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "CURL_CA_BUNDLE",
    "REQUESTS_CA_BUNDLE",
    "GIT_SSL_CAINFO",
    "NODE_EXTRA_CA_CERTS",
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "SERVO_BASH",
];

/// What the names of others that it gets begin with.
const KEPT_FAMILIES: &[&str] = &["LC_", "XDG_", "GIT_AUTHOR_", "GIT_COMMITTER_"];

/// What `agents.programs` says of one program.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ProgramSettings {
    pub(crate) path: Option<PathBuf>,
    pub(crate) disabled: bool,
    /// Variables to hand on beside the usual ones.
    pub(crate) env: Vec<String>,
}

/// A program that is there and may be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub name: AgentProgram,
    pub path: PathBuf,
    env: Vec<String>,
}

/// What a start of a program needs beside the program.
#[derive(Clone, Debug)]
pub struct Start<'a> {
    /// Where it works.
    pub cwd: &'a Path,
    /// The folders whose settings are the project's: that one, the root of its checkout, and
    /// that of the main one.
    pub project: Vec<PathBuf>,
    /// What it calls the conversation that goes on.
    pub session: Option<&'a str>,
    /// Where its side can listen.
    pub side: PathBuf,
    /// The command that joins its input and output with a socket, which is its last word.
    pub joins: Vec<String>,
    /// Its [environment](Program::environment).
    pub env: Vec<(String, String)>,
}

impl Program {
    pub(crate) fn new(name: AgentProgram, path: PathBuf, settings: &ProgramSettings) -> Self {
        Self {
            name,
            path,
            env: settings.env.clone(),
        }
    }

    /// The oldest version whose protocol is known to work.
    fn oldest(&self) -> &'static str {
        match self.name {
            AgentProgram::Codex => codex::OLDEST,
            _ => claude::OLDEST,
        }
    }

    /// The arguments that have it say its version, and those that have it say who is signed
    /// in.
    #[must_use]
    pub fn asks(&self) -> [&'static [&'static str]; 2] {
        let account = match self.name {
            AgentProgram::Codex => codex::ACCOUNT,
            _ => claude::ACCOUNT,
        };
        [&["--version"], account]
    }

    /// What it answered to [`asks`](Self::asks): the first text, and the second with whether
    /// that one ended well.
    ///
    /// # Errors
    ///
    /// A version that is too old or cannot be read, and nobody being signed in.
    pub fn read_answers(&self, version: &str, account: (bool, &str)) -> Result<ProgramVersion> {
        let title = self.name.title();
        let oldest = self.oldest();
        let found = version_in(version).ok_or_else(|| {
            Error::Invalid(format!(
                "{title} at {} does not say its version",
                self.path.display()
            ))
        })?;
        if numbers(&found) < numbers(oldest) {
            return Err(Error::Invalid(format!(
                "{title} {found} is too old: Servo needs {oldest} or newer, so update it first"
            )));
        }
        let on_plan = match self.name {
            AgentProgram::Codex => codex::account(account)?,
            _ => claude::account(account)?,
        };
        Ok(ProgramVersion::new(self.name, found).with_on_plan(on_plan))
    }

    /// Its environment, out of the variables `given`.
    #[must_use]
    pub fn environment(
        &self,
        given: impl IntoIterator<Item = (String, String)>,
    ) -> Vec<(String, String)> {
        let kept = given.into_iter().filter(|(name, _)| {
            KEPT.contains(&name.as_str())
                || KEPT_FAMILIES.iter().any(|family| name.starts_with(family))
                || self.env.contains(name)
        });
        let mut kept: BTreeMap<String, String> = kept.collect();
        kept.insert(MARKER.to_owned(), self.name.to_string());
        kept.into_iter().collect()
    }

    /// How it is started.
    #[must_use]
    pub fn launch(&self, start: Start<'_>) -> ProgramLaunch {
        match self.name {
            AgentProgram::Codex => codex::launch(&self.path, start),
            _ => claude::launch(&self.path, start),
        }
    }
}

/// The first version number in `text`.
fn version_in(text: &str) -> Option<String> {
    text.split_whitespace()
        .map(|word| word.trim_start_matches('v'))
        .find(|word| word.contains('.') && word.starts_with(|first: char| first.is_ascii_digit()))
        .map(str::to_owned)
}

/// The numbers of a version, without what a candidate adds.
fn numbers(version: &str) -> Vec<u64> {
    version
        .split(['-', '+'])
        .next()
        .unwrap_or_default()
        .split('.')
        .map(|part| part.parse().unwrap_or_default())
        .collect()
}

/// `agents.programs` as written.
pub(crate) fn read_settings(
    value: Option<Value>,
) -> Result<BTreeMap<AgentProgram, ProgramSettings>> {
    let key = format!("{PLUGIN_ID}.programs");
    let refused = |at: &str, wanted: &str| Error::Invalid(format!("{key}{at} is not {wanted}"));
    let mut read = BTreeMap::new();
    let Some(value) = value else {
        return Ok(read);
    };
    let Value::Object(entries) = value else {
        return Err(refused("", "an object from programs to their settings"));
    };
    for (name, entry) in entries {
        let program = AgentProgram::named(&name)
            .ok_or_else(|| Error::Invalid(format!("{key} has no {name}")))?;
        let Value::Object(entry) = entry else {
            return Err(refused(&format!(".{name}"), "an object"));
        };
        let mut settings = ProgramSettings::default();
        for (field, value) in entry {
            let at = format!(".{name}.{field}");
            match field.as_str() {
                "path" => {
                    let path = value.as_str().map(PathBuf::from);
                    let path = path.filter(|path| path.is_absolute());
                    settings.path = Some(path.ok_or_else(|| refused(&at, "an absolute path"))?);
                }
                "disabled" => {
                    let disabled = value.as_bool();
                    settings.disabled = disabled.ok_or_else(|| refused(&at, "true or false"))?;
                }
                "env" => {
                    let names = value.as_array().and_then(|names| {
                        let names = names.iter().map(|name| name.as_str().map(str::to_owned));
                        names.collect::<Option<Vec<_>>>()
                    });
                    settings.env =
                        names.ok_or_else(|| refused(&at, "a list of names of variables"))?;
                }
                _ => return Err(Error::Invalid(format!("{key} has no {name}.{field}"))),
            }
        }
        read.insert(program, settings);
    }
    Ok(read)
}

/// `text` as JSON, when it is an object.
fn object(line: &str) -> Option<Value> {
    serde_json::from_str(line).ok().filter(Value::is_object)
}

/// `path` as somebody in `cwd` writes it.
fn below(cwd: &Path, path: &str) -> String {
    Path::new(path)
        .strip_prefix(cwd)
        .ok()
        .filter(|rest| !rest.as_os_str().is_empty())
        .map_or_else(|| path.to_owned(), |rest| rest.display().to_string())
}

#[cfg(test)]
mod tests;

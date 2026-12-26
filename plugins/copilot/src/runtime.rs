//! Starting the `copilot` program, and what is asked of it outside a conversation.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use servo_agent_sdk::protocol::ReasoningEffort;
use servo_agent_sdk::{Error, ListedModel, Result};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::{Child, ChildStderr, Command};

use crate::body::{FUSION, TIERS};
use crate::live::Lives;
use crate::rpc::Connection;

/// Names the program to run, as GitHub's own SDK reads it.
const PROGRAM_VARIABLE: &str = "COPILOT_CLI_PATH";

/// Hands the program a token without writing it on a command line.
const TOKEN_VARIABLE: &str = "COPILOT_SDK_AUTH_TOKEN";

/// The version of the runtime's protocol this plugin speaks.
const PROTOCOL: u64 = 4;

/// How many of the program's last stderr lines explain a failure.
const TAIL_LINES: usize = 8;
const TAIL_LINE_BYTES: u64 = 2048;

/// How long a program that stopped is given to finish saying why.
const LAST_WORDS: Duration = Duration::from_millis(500);

/// A running `copilot`, with the conversations it holds.
pub(crate) struct Runtime {
    pub(crate) connection: Connection,
    pub(crate) lives: Lives,
    /// Where the runtime keeps its copy of a conversation, gone with this.
    folder: tempfile::TempDir,
    /// Killed when it is dropped.
    _child: Option<Child>,
}

impl Runtime {
    /// Start the installed program, signed in with `token` or as `copilot login` left it.
    pub(crate) async fn start(token: Option<&str>) -> Result<Arc<Self>> {
        let program = find_program(std::env::var_os(PROGRAM_VARIABLE), std::env::var_os("PATH"))?;
        let folder = private_folder()?;
        let mut command = Command::new(&program);
        command
            .args(arguments(token.is_some()))
            .env("COPILOT_TELEMETRY_DISABLED", "true")
            .env_remove(TOKEN_VARIABLE)
            .current_dir(folder.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // An interrupt typed at the terminal is Servo's to handle.
            .process_group(0)
            .kill_on_drop(true);
        if let Some(token) = token {
            command.env(TOKEN_VARIABLE, token);
        }
        let mut child = command.spawn().map_err(|error| {
            Error::Process(format!(
                "{} could not be started: {error}",
                program.display()
            ))
        })?;
        let (Some(input), Some(output), Some(errors)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(Error::Process(
                "copilot was started without pipes".to_owned(),
            ));
        };
        let tail = Arc::new(Tail::default());
        let draining = tokio::spawn(drain(errors, Arc::clone(&tail)));
        let connection = Connection::new(output, input);
        match Self::over(connection, folder, Some(child)).await {
            Ok(runtime) => Ok(runtime),
            Err(Error::Connect(problem)) => {
                let _ = tokio::time::timeout(LAST_WORDS, draining).await;
                Err(Error::Process(match tail.text() {
                    said if said.is_empty() => problem,
                    said => format!("{problem}: {said}"),
                }))
            }
            Err(error) => Err(error),
        }
    }

    /// Greet the runtime behind `connection`.
    pub(crate) async fn over(
        connection: Connection,
        folder: tempfile::TempDir,
        child: Option<Child>,
    ) -> Result<Arc<Self>> {
        let hello = connection.call("connect", json!({})).await?;
        let version = hello["version"].as_str().unwrap_or("unknown");
        match hello["protocolVersion"].as_u64() {
            Some(PROTOCOL) => {}
            Some(older) if older < PROTOCOL => {
                return Err(Error::Invalid(format!(
                    "GitHub Copilot CLI {version} is too old for Servo: run `copilot update`"
                )));
            }
            _ => {
                return Err(Error::Invalid(format!(
                    "GitHub Copilot CLI {version} is newer than this version of Servo can use: \
                     update Servo, or install an earlier Copilot CLI"
                )));
            }
        }
        Ok(Arc::new(Self {
            connection,
            lives: Lives::default(),
            folder,
            _child: child,
        }))
    }

    /// The folder of this runtime's own, which holds no project.
    pub(crate) fn folder(&self) -> &Path {
        self.folder.path()
    }

    /// Fail when nobody is signed in.
    pub(crate) async fn check_signed_in(&self) -> Result<()> {
        let auth = self
            .connection
            .call("account.getCurrentAuth", json!({}))
            .await?;
        if auth["authInfo"].is_object() {
            return Ok(());
        }
        let why = auth["authErrors"][0]
            .as_str()
            .map(|why| format!(" ({why})"))
            .unwrap_or_default();
        Err(signed_out(&why))
    }

    /// The models this account can use.
    pub(crate) async fn models(&self) -> Result<Vec<ListedModel>> {
        let answer = self.connection.call("models.list", json!({})).await?;
        Ok(listed(&answer))
    }
}

/// Nobody is signed in to Copilot, with `why` when the runtime said.
pub(crate) fn signed_out(why: &str) -> Error {
    Error::Secret {
        problem: format!("GitHub Copilot is not signed in{why}"),
        hint: "run `copilot login`, or set this provider's api_key_env to a variable that holds \
               a fine-grained GitHub token with the Copilot Requests permission"
            .to_owned(),
    }
}

fn arguments(token: bool) -> Vec<&'static str> {
    let mut arguments = vec!["--server", "--stdio", "--no-auto-update"];
    if token {
        arguments.extend(["--auth-token-env", TOKEN_VARIABLE, "--no-auto-login"]);
    }
    arguments
}

/// The program `named` by the variable, or the first `copilot` on `path`.
///
/// Only absolute folders of `path` are looked in: a relative one would find a program
/// in whatever project Servo was started in.
fn find_program(named: Option<OsString>, path: Option<OsString>) -> Result<PathBuf> {
    if let Some(named) = named.filter(|named| !named.is_empty()) {
        let named = PathBuf::from(named);
        return if named.is_absolute() && named.is_file() {
            Ok(named)
        } else {
            Err(Error::Invalid(format!(
                "{PROGRAM_VARIABLE} is {}, which is not the absolute path of a program",
                named.display()
            )))
        };
    }
    std::env::split_paths(&path.unwrap_or_default())
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join("copilot"))
        .find(|program| program.is_file())
        .ok_or_else(|| Error::Secret {
            problem: "the GitHub Copilot CLI is not installed".to_owned(),
            hint: "install it from https://github.com/github/copilot-cli, then run `copilot login`"
                .to_owned(),
        })
}

fn private_folder() -> Result<tempfile::TempDir> {
    // Its default mode lets only this account in.
    tempfile::Builder::new()
        .prefix("servo-copilot-")
        .tempdir()
        .map_err(|error| Error::Process(format!("no folder could be made for copilot: {error}")))
}

/// What a `models.list` answer lists, with Copilot Fusion.
fn listed(answer: &Value) -> Vec<ListedModel> {
    let tiers = || {
        TIERS
            .iter()
            .filter_map(|tier| ReasoningEffort::parse(*tier).ok())
    };
    let mut models: Vec<ListedModel> = answer["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|model| model["policy"]["state"] != "disabled")
        .filter_map(|model| {
            let id = model["id"].as_str()?;
            let limits = &model["capabilities"]["limits"];
            let supports = &model["capabilities"]["supports"];
            let efforts = match &model["supportedReasoningEfforts"] {
                _ if id == FUSION => Some(tiers().collect()),
                Value::Array(levels) => Some(
                    levels
                        .iter()
                        .filter_map(Value::as_str)
                        .filter_map(|level| ReasoningEffort::parse(level).ok())
                        .collect(),
                ),
                _ => (supports["reasoningEffort"] == false).then(Vec::new),
            };
            Some(
                ListedModel::new(id)
                    .with_context_window(limits["max_context_window_tokens"].as_u64())
                    .with_max_output_tokens(limits["max_output_tokens"].as_u64())
                    .with_efforts(efforts)
                    .with_image_input(supports["vision"].as_bool()),
            )
        })
        .collect();
    // Every plan has Fusion, and the list is of models, which Fusion is not.
    if !models.is_empty() && !models.iter().any(|model| model.id == FUSION) {
        models.push(ListedModel::new(FUSION).with_efforts(Some(tiers().collect())));
    }
    models
}

#[derive(Default)]
struct Tail(Mutex<VecDeque<String>>);

impl Tail {
    fn push(&self, line: String) {
        let mut lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if lines.len() == TAIL_LINES {
            lines.pop_front();
        }
        lines.push_back(line);
    }

    fn text(&self) -> String {
        let lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        lines.iter().cloned().collect::<Vec<_>>().join("\n")
    }
}

async fn drain(errors: ChildStderr, tail: Arc<Tail>) {
    let mut errors = BufReader::new(errors);
    loop {
        let mut line = Vec::new();
        match (&mut errors)
            .take(TAIL_LINE_BYTES)
            .read_until(b'\n', &mut line)
            .await
        {
            Ok(0) | Err(_) => return,
            Ok(_) => {
                let line = String::from_utf8_lossy(&line).trim().to_owned();
                if !line.is_empty() {
                    tail.push(line);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;

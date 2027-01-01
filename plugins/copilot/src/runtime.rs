//! Starting the `copilot` program, and what is asked of it outside a conversation.

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use copilot_sdk::{Client, ClientMode, ErrorKind, ProtocolErrorKind};
use serde_json::{Value, json};
use servo_agent_plugin_sdk::helpers::program;
use servo_agent_plugin_sdk::protocol::ReasoningEffort;
use servo_agent_plugin_sdk::{BASE_ENV, Error, ListedModel, Result};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, BufReader};
use tokio::process::{Child, ChildStderr, Command};

use crate::body::{FUSION, TIERS};
use crate::live::Lives;

/// Names the program to run, as the SDK reads it when it starts one.
const PROGRAM_VARIABLE: &str = "COPILOT_CLI_PATH";

/// Hands the program a token without writing it on a command line.
const TOKEN_VARIABLE: &str = "COPILOT_SDK_AUTH_TOKEN";

/// The variables of Servo's environment that the program gets beside [`BASE_ENV`]: how to
/// sign in, how to reach the network, and where a desktop keeps its keys.
const HANDED_ON: &[&str] = &[
    "ALL_PROXY",
    "DBUS_SESSION_BUS_ADDRESS",
    "GH_HOST",
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "LOGNAME",
    "NODE_EXTRA_CA_CERTS",
    "NO_PROXY",
    "SHELL",
    "SSL_CERT_DIR",
    "SSL_CERT_FILE",
];

/// Whether the program gets the variable `name`. Keys of other providers are among those
/// that it does not get.
fn is_handed_on(name: &str) -> bool {
    BASE_ENV.contains(&name)
        || HANDED_ON.contains(&name.to_ascii_uppercase().as_str())
        || name.starts_with("COPILOT_")
        || name.starts_with("XDG_")
}

/// How long a call that asks no model may take. The SDK waits without an end.
const CALL_TIMEOUT: Duration = Duration::from_secs(60);

/// How many of the program's last stderr lines explain a failure.
const TAIL_LINES: usize = 8;
const TAIL_LINE_BYTES: u64 = 2048;

/// How long a program that stopped is given to finish saying why.
const LAST_WORDS: Duration = Duration::from_millis(500);

/// A running `copilot`, with the conversations it holds.
pub(crate) struct Runtime {
    pub(crate) client: Client,
    pub(crate) lives: Lives,
    /// Whether it left something unanswered for so long that nobody waits for it again.
    hangs: AtomicBool,
    /// Where the runtime keeps its copy of a conversation, gone with this.
    folder: tempfile::TempDir,
    /// Killed when it is dropped.
    _child: Option<Child>,
}

impl Runtime {
    /// Start the installed program, signed in with `token` or as `copilot login` left it.
    pub(crate) async fn start(token: Option<&str>) -> Result<Arc<Self>> {
        // Sessions have said where their commands can write. This is for one that is asked
        // outside of any.
        let here = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        let path = std::env::var_os("PATH").unwrap_or_default();
        let program = find_program(std::env::var_os(PROGRAM_VARIABLE), &path, &here)?;
        let folder = private_folder()?;
        let mut command = Command::new(&program);
        command
            .args(arguments(token.is_some()))
            .env_clear()
            .envs(std::env::vars_os().filter(|(name, _)| name.to_str().is_some_and(is_handed_on)))
            .env("PATH", program::search_path_of(&path, &here))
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
        match Self::over(output, input, folder, Some(child)).await {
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

    /// Greet the runtime that writes `output` and reads `input`.
    ///
    /// The SDK could start the program itself, but only with a feature that links
    /// OpenSSL, and it would look for the program in relative folders of `PATH` too.
    pub(crate) async fn over(
        output: impl AsyncRead + Unpin + Send + 'static,
        input: impl AsyncWrite + Unpin + Send + 'static,
        folder: tempfile::TempDir,
        child: Option<Child>,
    ) -> Result<Arc<Self>> {
        let cwd = folder.path().to_owned();
        let client = Client::from_streams(ClientMode::CodingAgent, output, input, cwd)
            .map_err(|error| problem(&error))?;
        within("connect", async {
            match client.verify_protocol_version().await {
                Err(error) => match error.kind() {
                    ErrorKind::Protocol(ProtocolErrorKind::VersionMismatch {
                        server, min, ..
                    }) => Ok(Err(mismatch(server < min))),
                    _ => Err(error),
                },
                // One that states no version is from before there was one.
                Ok(()) if client.protocol_version().is_none() => Ok(Err(mismatch(true))),
                Ok(()) => Ok(Ok(())),
            }
        })
        .await??;
        Ok(Arc::new(Self {
            client,
            lives: Lives::default(),
            hangs: AtomicBool::new(false),
            folder,
            _child: child,
        }))
    }

    /// Whether the program is gone, or hangs, so that the next request needs another one.
    pub(crate) fn is_over(&self) -> bool {
        self.hangs.load(Ordering::SeqCst) || self.client.connection_closed().is_cancelled()
    }

    /// The program said nothing for longer than it can need.
    pub(crate) fn gave_no_answer(&self) {
        self.hangs.store(true, Ordering::SeqCst);
    }

    /// The program's answer to `method`, which must come in time.
    pub(crate) async fn answers<T>(
        &self,
        method: &str,
        answer: impl Future<Output = copilot_sdk::Result<T>>,
    ) -> Result<T> {
        let answer = within(method, answer).await;
        if matches!(answer, Err(Error::Timeout(_))) {
            self.gave_no_answer();
        }
        answer
    }

    /// Ask for `method` and wait for the answer.
    pub(crate) async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let answer = self.client.call(method, Some(params));
        self.answers(method, answer).await
    }

    /// Ask for `method` without waiting, for a caller that is going away.
    pub(crate) fn tell(&self, method: &str, params: Value) {
        // A program that is gone has nothing left to be told.
        let _ = self.client.begin_call(method, Some(params));
    }

    /// The folder of this runtime's own, which holds no project.
    pub(crate) fn folder(&self) -> &Path {
        self.folder.path()
    }

    /// Fail when nobody is signed in.
    pub(crate) async fn check_signed_in(&self) -> Result<()> {
        let auth = self.call("account.getCurrentAuth", json!({})).await?;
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
        let answer = self.call("models.list", json!({})).await?;
        Ok(listed(&answer))
    }
}

/// The answer to `method`, which must come within [`CALL_TIMEOUT`].
async fn within<T>(
    method: &str,
    answer: impl Future<Output = copilot_sdk::Result<T>>,
) -> Result<T> {
    match tokio::time::timeout(CALL_TIMEOUT, answer).await {
        Ok(answer) => answer.map_err(|error| problem(&error)),
        Err(_) => Err(Error::Timeout(format!(
            "the copilot program did not answer {method} within {} seconds",
            CALL_TIMEOUT.as_secs()
        ))),
    }
}

/// What the SDK reports, as Servo says it.
fn problem(error: &copilot_sdk::Error) -> Error {
    match error.kind() {
        ErrorKind::Io | ErrorKind::Protocol(ProtocolErrorKind::RequestCancelled) => gone(),
        ErrorKind::Rpc { .. } | ErrorKind::Session(_) => {
            let said = error.to_string();
            // "Request <method> failed with message: <reason>" says nothing of use
            // before its last part.
            let said = said
                .split_once(" failed with message: ")
                .map_or(said.as_str(), |(_, reason)| reason);
            Error::Other(format!("copilot refused: {said}"))
        }
        _ => Error::Decode(format!(
            "copilot gave an answer that cannot be read: {error}"
        )),
    }
}

pub(crate) fn gone() -> Error {
    Error::Connect("the copilot program stopped".to_owned())
}

fn mismatch(old: bool) -> Error {
    Error::Invalid(
        if old {
            "the installed GitHub Copilot CLI is too old for Servo: run `copilot update`"
        } else {
            "the installed GitHub Copilot CLI is newer than this version of Servo can use: \
             update Servo, or install an earlier Copilot CLI"
        }
        .to_owned(),
    )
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

/// The program `named` by the variable, or the first `copilot` on `path` that no command of a
/// session could have put there, for work in `here`.
fn find_program(named: Option<OsString>, path: &OsStr, here: &Path) -> Result<PathBuf> {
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
    program::find_on("copilot", path, here).map_err(|missing| match missing.refused() {
        Some(_) => Error::Secret {
            problem: missing.to_string(),
            hint: missing.hint(),
        },
        None => Error::Secret {
            problem: "the GitHub Copilot CLI is not installed".to_owned(),
            hint: "install it from https://github.com/github/copilot-cli, then run `copilot login`"
                .to_owned(),
        },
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
                    .with_name(model["name"].as_str().map(str::to_owned))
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

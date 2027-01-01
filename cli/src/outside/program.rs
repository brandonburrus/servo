//! The process of a plugin, and the messages on their way to it and from it.
//!
//! Threads and no tasks, because a plugin is registered on a runtime that can end before the
//! session begins.

use std::collections::BTreeMap;
use std::io::{BufRead as _, BufReader, Read, Write as _};
use std::os::unix::process::CommandExt as _;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use servo_agent_plugin_sdk::protocol::connection::{
    CancelCommand, CommandDone, HookAnswer, RunCommand, RunHook,
};
use servo_agent_plugin_sdk::protocol::plugins::{Ask, CANCEL};
use servo_agent_plugin_sdk::{CommandProgram, Error, Result, RpcError};
use tokio::sync::oneshot;

/// The longest line that a plugin may send.
const LINE_MOST: u64 = 64 * 1024 * 1024;

/// How much of what it says went wrong is kept.
const LAST_WORDS: usize = 4 * 1024;

/// How long a program may usually take to end once its input has.
const TO_END: Duration = Duration::from_secs(1);

/// A message from the program.
#[derive(Debug, Default, Deserialize)]
pub(super) struct Said {
    #[serde(default)]
    pub(super) id: Option<Value>,
    #[serde(default)]
    pub(super) method: Option<String>,
    #[serde(default)]
    pub(super) params: Value,
    #[serde(default)]
    result: Option<Value>,
    #[serde(default)]
    error: Option<RpcError>,
}

/// A program that runs, until this is dropped.
pub(super) struct Running {
    plugin: String,
    out: Mutex<Option<mpsc::Sender<String>>>,
    state: Mutex<State>,
    last: AtomicU64,
    last_words: Mutex<Vec<u8>>,
    process: Mutex<Option<Child>>,
    /// How long it may take to end once its input has.
    to_end: Mutex<Duration>,
}

#[derive(Default)]
struct State {
    waiting: BTreeMap<u64, oneshot::Sender<Result<Value>>>,
    /// Why nothing more comes.
    over: Option<String>,
}

fn locked<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Running {
    /// Start `command` for the plugin `plugin`. What it asks goes to `hear`, on a thread, and
    /// then `None` once it is over.
    pub(super) fn start(
        plugin: &str,
        mut command: Command,
        mut hear: impl FnMut(Option<Said>) + Send + 'static,
    ) -> std::io::Result<Arc<Self>> {
        let mut process = command
            // What a terminal tells a whole group, such as with Ctrl-C, is for Servo.
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let (input, output, errors) = (
            process.stdin.take(),
            process.stdout.take(),
            process.stderr.take(),
        );
        let (out, lines) = mpsc::channel();
        let running = Arc::new(Self {
            plugin: plugin.to_owned(),
            out: Mutex::new(Some(out)),
            state: Mutex::default(),
            last: AtomicU64::new(0),
            last_words: Mutex::default(),
            process: Mutex::new(Some(process)),
            to_end: Mutex::new(TO_END),
        });
        if let Some(input) = input {
            std::thread::spawn(move || write(input, &lines));
        }
        if let Some(errors) = errors {
            let held = Arc::downgrade(&running);
            std::thread::spawn(move || {
                let mut errors = errors;
                let mut part = [0; 1024];
                while let Ok(read @ 1..) = errors.read(&mut part) {
                    let Some(running) = held.upgrade() else {
                        break;
                    };
                    let mut words = locked(&running.last_words);
                    words.extend_from_slice(&part[..read]);
                    let past = words.len().saturating_sub(LAST_WORDS);
                    words.drain(..past);
                }
            });
        }
        if let Some(output) = output {
            let held = Arc::downgrade(&running);
            std::thread::spawn(move || {
                let mut output = BufReader::new(output);
                let why = loop {
                    let mut line = Vec::new();
                    let read = output.by_ref().take(LINE_MOST).read_until(b'\n', &mut line);
                    if !matches!(read, Ok(1..)) {
                        break "ended";
                    }
                    if line.trim_ascii().is_empty() {
                        continue;
                    }
                    let Ok(said) = serde_json::from_slice::<Said>(&line) else {
                        break "sent a line that is no message";
                    };
                    let Some(running) = held.upgrade() else {
                        return;
                    };
                    match said.method {
                        Some(_) => hear(Some(said)),
                        None => running.answered(said),
                    }
                };
                if let Some(running) = held.upgrade() {
                    running.ends(why);
                }
                hear(None);
            });
        }
        Ok(running)
    }

    /// Give it `time` to end once its input has.
    pub(super) fn may_take(&self, time: Duration) {
        *locked(&self.to_end) = time;
    }

    fn answered(&self, said: Said) {
        let id = said.id.as_ref().and_then(Value::as_u64);
        let waiting = id.and_then(|id| locked(&self.state).waiting.remove(&id));
        if let Some(waiting) = waiting {
            let _ = waiting.send(match said.error {
                Some(error) => Err(error.into()),
                None => Ok(said.result.unwrap_or_default()),
            });
        }
    }

    fn ends(&self, why: &str) {
        // The last of it is read by another thread, which ends with the same process.
        std::thread::sleep(Duration::from_millis(50));
        let words = locked(&self.last_words);
        let words = String::from_utf8_lossy(&words);
        let why = match words.trim() {
            "" => format!("the plugin {} {why}", self.plugin),
            words => format!("the plugin {} {why}: {words}", self.plugin),
        };
        let mut state = locked(&self.state);
        state.over.get_or_insert(why);
        // Whoever waits hears it as a channel that closed.
        state.waiting.clear();
    }

    /// Why it is over, when it is.
    pub(super) fn over(&self) -> Option<String> {
        locked(&self.state).over.clone()
    }

    fn gone(&self) -> Error {
        let over = self.over();
        Error::Other(over.unwrap_or_else(|| format!("the plugin {} ended", self.plugin)))
    }

    /// Ask the program, and wait for as long as it takes.
    async fn ask(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.last.fetch_add(1, Ordering::Relaxed) + 1;
        let (tell, answer) = oneshot::channel();
        {
            let mut state = locked(&self.state);
            if state.over.is_some() {
                drop(state);
                return Err(self.gone());
            }
            state.waiting.insert(id, tell);
        }
        self.say(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        answer.await.unwrap_or_else(|_| Err(self.gone()))
    }

    pub(super) async fn call<A: Ask>(&self, ask: &A) -> Result<A::Reply> {
        let answer = self.ask(A::METHOD, json!(ask)).await?;
        read(answer).map_err(|error| {
            Error::Other(format!(
                "the plugin {} answered {} with {error}",
                self.plugin,
                A::METHOD
            ))
        })
    }

    pub(super) fn tell(&self, method: &str, params: &Value) {
        self.say(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    /// Answer the request `id` of the program.
    pub(super) fn answer(&self, id: &Value, answer: Result<Value>) {
        self.say(&match answer {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(error) => {
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": error.message()}})
            }
        });
    }

    fn say(&self, said: &Value) {
        if let Some(out) = &*locked(&self.out) {
            let _ = out.send(said.to_string());
        }
    }
}

fn read<T: DeserializeOwned>(value: Value) -> serde_json::Result<T> {
    serde_json::from_value(match value {
        // What has nothing to say is often left out.
        Value::Null => json!({}),
        value => value,
    })
}

fn write(mut input: ChildStdin, lines: &mpsc::Receiver<String>) {
    for mut line in lines {
        line.push('\n');
        if input.write_all(line.as_bytes()).is_err() {
            return;
        }
    }
}

#[async_trait]
impl CommandProgram for Running {
    async fn run(&self, run: RunCommand) -> Result<CommandDone> {
        self.call(&run).await
    }

    async fn hook(&self, run: RunHook) -> Result<HookAnswer> {
        self.call(&run).await
    }

    fn cancel(&self, call: u64) {
        self.tell(CANCEL, &json!(CancelCommand::new(call)));
    }
}

impl Drop for Running {
    /// End its input, and it with everything it started when it stays after that.
    fn drop(&mut self) {
        locked(&self.out).take();
        let Some(mut process) = locked(&self.process).take() else {
            return;
        };
        let give_up = Instant::now() + *locked(&self.to_end);
        std::thread::spawn(move || {
            while Instant::now() < give_up && matches!(process.try_wait(), Ok(None)) {
                std::thread::sleep(Duration::from_millis(10));
            }
            if let Ok(group) = i32::try_from(process.id()) {
                let _ = killpg(Pid::from_raw(group), Signal::SIGKILL);
            }
            let _ = process.wait();
        });
    }
}

#[cfg(test)]
mod tests;

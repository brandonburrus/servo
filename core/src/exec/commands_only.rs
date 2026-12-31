//! An executor for a session that has the commands of its host and no shell.
//!
//! It reads the line itself and hands the words to the session's dispatcher over its socket, as
//! the shim of a command does. No process is started here, and there is no code to start one, so
//! a mistake in what the permissions let through cannot reach a shell.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use servo_agent_sdk::{
    Error, ExecChild, Executor, ExecutorInfo, ExitStatus, InvokeParams, InvokeResult,
    METHOD_INVOKE, NetworkMode, NetworkPolicy, Notification, OutputParams, ProcessSignal,
    REQUEST_LIMIT, Refusal, Request, Response, Result, STDIN_LIMIT, SandboxPosture, Signal,
    SpawnSpec, VERSION,
};
use tokio::io::{
    AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, BufReader,
    DuplexStream,
};
use tokio::net::UnixStream;
use tokio::sync::watch;

use crate::permissions::{Literal, literal};

/// How this executor is called in reports. No `sandbox.mode` selects it.
const ID: &str = "commands";

const SUMMARY: &str = "no shell: only the commands of this session run, and no other program";

/// What waits between a command and the reader of its output.
const BUFFER: usize = 64 * 1024;

/// Runs a line that is one command of the session, and nothing else.
#[derive(Clone, Copy, Debug, Default)]
pub struct CommandsOnly;

impl CommandsOnly {
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl Executor for CommandsOnly {
    fn id(&self) -> &str {
        ID
    }

    fn info(&self) -> ExecutorInfo {
        ExecutorInfo::new(true, SUMMARY)
    }

    fn posture(&self) -> SandboxPosture {
        SandboxPosture::new(
            ID.to_owned(),
            true,
            true,
            SUMMARY.to_owned(),
            None,
            Vec::new(),
            Vec::new(),
            NetworkPolicy::default().with_mode(NetworkMode::Off),
            None,
            true,
            0,
        )
    }

    fn runs_programs(&self) -> bool {
        false
    }

    fn spawn(&self, spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        let line = match spec.args.as_slice() {
            [dash_c, line, ..] if dash_c == "-c" => line,
            _ => {
                return Err(Error::Invalid(
                    "this session has no shell and starts no program".to_owned(),
                ));
            }
        };
        let read = literal(line).ok_or_else(|| {
            Error::Invalid("this session has no shell, and the line is not one command".to_owned())
        })?;
        let call = Call::new(read, &spec)?;
        let (output, sink) = tokio::io::duplex(BUFFER);
        let (stop, stopped) = watch::channel(None);
        let (ended, status) = watch::channel(None);
        tokio::spawn(async move {
            let status = call.run(sink, stopped).await;
            let _ = ended.send(Some(status));
        });
        Ok(Box::new(Child {
            output: Some(output),
            status,
            stop: Arc::new(Stop(Mutex::new(Some(stop)))),
        }))
    }
}

/// One command on its way to the dispatcher.
struct Call {
    socket: PathBuf,
    request: String,
}

impl Call {
    fn new(read: Literal, spec: &SpawnSpec) -> Result<Self> {
        let given = |name: &str| {
            spec.env
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
                .ok_or_else(|| Error::Invalid(format!("the call was given no {name}")))
        };
        let mut words = read.words.into_iter();
        let mut params = InvokeParams::new(given("SERVO_TOKEN")?, words.next().unwrap_or_default());
        params.argv = words.collect();
        params.cwd = spec.cwd.display().to_string();
        params.env = spec.env.iter().cloned().collect();
        if let Some(stdin) = read.stdin.filter(|text| !text.is_empty()) {
            if stdin.len() > STDIN_LIMIT {
                return Err(too_long());
            }
            params.stdin_b64 = Some(BASE64.encode(stdin));
        }
        let mut request = serde_json::to_string(&Request {
            jsonrpc: VERSION.to_owned(),
            id: 1,
            method: METHOD_INVOKE.to_owned(),
            params,
        })
        .map_err(|error| Error::Invalid(format!("the call could not be written: {error}")))?;
        request.push('\n');
        if request.len() > REQUEST_LIMIT {
            return Err(too_long());
        }
        Ok(Self {
            socket: PathBuf::from(given("SERVO_SOCKET")?),
            request,
        })
    }

    /// Run it to its end, or until it is told to stop. The dispatcher stops a command whose
    /// caller hangs up.
    async fn run(
        self,
        mut sink: DuplexStream,
        mut stopped: watch::Receiver<Option<Signal>>,
    ) -> ExitStatus {
        let signal = async {
            match stopped.wait_for(Option::is_some).await {
                Ok(signal) => signal.unwrap_or(Signal::Kill),
                // Whoever could stop it let go of it.
                Err(_) => Signal::Kill,
            }
        };
        let code = tokio::select! {
            biased;
            signal = signal => return ExitStatus::new(None, Some(number(signal))),
            code = self.speak(&mut sink) => code,
        };
        let code = match code {
            Ok(code) => code,
            Err((code, problem)) => {
                let _ = sink.write_all(format!("{problem}\n").as_bytes()).await;
                code
            }
        };
        ExitStatus::new(Some(code), None)
    }

    async fn speak(&self, sink: &mut DuplexStream) -> std::result::Result<i32, (i32, String)> {
        let lost = |error: std::io::Error| {
            let code = Refusal::Busy.exit_code();
            (code, format!("the session could not be reached: {error}"))
        };
        let unreadable = |error: String| {
            let code = Refusal::Failed.exit_code();
            (
                code,
                format!("the session's answer was unreadable: {error}"),
            )
        };
        let mut socket = UnixStream::connect(&self.socket).await.map_err(lost)?;
        socket
            .write_all(self.request.as_bytes())
            .await
            .map_err(lost)?;
        let mut reader = BufReader::new(socket);
        loop {
            let mut frame = Vec::new();
            (&mut reader)
                .take(REQUEST_LIMIT as u64 + 1)
                .read_until(b'\n', &mut frame)
                .await
                .map_err(lost)?;
            if frame.is_empty() {
                return Err(lost(std::io::ErrorKind::UnexpectedEof.into()));
            }
            let value: serde_json::Value =
                serde_json::from_slice(&frame).map_err(|error| unreadable(error.to_string()))?;
            if value.get("method").is_some() {
                let output: Notification<OutputParams> =
                    serde_json::from_value(value).map_err(|error| unreadable(error.to_string()))?;
                let bytes = BASE64
                    .decode(&output.params.data_b64)
                    .map_err(|error| unreadable(error.to_string()))?;
                // Nobody reads on once the call has ended, and what is printed then is lost.
                let _ = sink.write_all(&bytes).await;
                continue;
            }
            let answer: Response<InvokeResult> =
                serde_json::from_value(value).map_err(|error| unreadable(error.to_string()))?;
            if let Some(error) = &answer.error {
                let code = answer.refusal().map_or(1, Refusal::exit_code);
                return Err((code, error.message.clone()));
            }
            return match answer.result {
                Some(result) => Ok(result.exit_code),
                None => Err(unreadable("it says nothing".to_owned())),
            };
        }
    }
}

fn too_long() -> Error {
    Error::Invalid("the line is too long for a command of this session".to_owned())
}

fn number(signal: Signal) -> i32 {
    match signal {
        Signal::Int => 2,
        Signal::Term => 15,
        _ => 9,
    }
}

/// Stops a command, from wherever it is told to.
struct Stop(Mutex<Option<watch::Sender<Option<Signal>>>>);

impl ProcessSignal for Stop {
    fn signal_group(&self, sig: Signal) -> Result<()> {
        let stop = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(stop) = stop.as_ref() {
            stop.send_modify(|told| {
                told.get_or_insert(sig);
            });
        }
        Ok(())
    }
}

struct Child {
    output: Option<DuplexStream>,
    status: watch::Receiver<Option<ExitStatus>>,
    stop: Arc<Stop>,
}

impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.stop.signal_group(Signal::Kill);
    }
}

#[async_trait]
impl ExecChild for Child {
    fn stdin(&mut self) -> Option<Box<dyn AsyncWrite + Send + Unpin>> {
        None
    }

    fn output(&mut self) -> Box<dyn AsyncRead + Send + Unpin> {
        match self.output.take() {
            Some(output) => Box::new(output),
            None => Box::new(tokio::io::empty()),
        }
    }

    fn signal_group(&self, sig: Signal) -> Result<()> {
        self.stop.signal_group(sig)
    }

    fn signal_handle(&self) -> Option<Arc<dyn ProcessSignal>> {
        Some(Arc::clone(&self.stop) as Arc<dyn ProcessSignal>)
    }

    async fn wait(&mut self) -> Result<ExitStatus> {
        let ended = self.status.wait_for(Option::is_some).await;
        let status = ended.ok().and_then(|status| *status);
        status.ok_or_else(|| Error::Process("the command broke down".to_owned()))
    }
}

#[cfg(test)]
mod tests;

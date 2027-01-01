//! Running the program of a hook: what it gets, and what it says.

use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::Value;
use servo_agent_plugin_sdk::{
    BASE_ENV, Confinement, Error, ExecChild, ProcessSignal, Result, Signal, SpawnSpec, Stdin,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::process::Command;

pub(crate) const OUTPUT_CAP: usize = 1024 * 1024;

#[cfg(unix)]
struct ProcessGroup {
    pgid: nix::unistd::Pid,
}

#[cfg(unix)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        let _ = nix::sys::signal::killpg(self.pgid, nix::sys::signal::Signal::SIGKILL);
    }
}

/// The only environment a command handler inherits: where the process lives
/// and how to find tools. Provider keys, proxies, session variables, and
/// anything else ambient stay out.
pub(crate) fn forwarded_env(
    vars: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    vars.into_iter()
        .filter(|(name, _)| name.to_str().is_some_and(|name| BASE_ENV.contains(&name)))
        .collect()
}

/// The program that a handler names: by its whole path, or by its name as the first of an
/// absolute folder in `path`. Another folder there would depend on where Servo was started.
pub(crate) fn program(named: &Path, path: Option<OsString>) -> Result<PathBuf> {
    if named.is_absolute() {
        return Ok(named.to_path_buf());
    }
    let path = path.unwrap_or_default();
    let mut there = std::env::split_paths(&path)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(named));
    there
        .find(|file| is_program(file))
        .ok_or_else(|| Error::Invalid(format!("there is no program {} on PATH", named.display())))
}

fn is_program(file: &Path) -> bool {
    let Ok(there) = file.metadata() else {
        return false;
    };
    #[cfg(unix)]
    let may_run = std::os::unix::fs::PermissionsExt::mode(&there.permissions()) & 0o111 != 0;
    #[cfg(not(unix))]
    let may_run = true;
    there.is_file() && may_run
}

/// What a program did with its question. Its exit code can say all there is to know, so
/// what went wrong beside it is the caller's to weigh.
pub(crate) struct Ran {
    pub(crate) code: Option<i32>,
    pub(crate) written: Result<()>,
    pub(crate) stdout: Result<Vec<u8>>,
    pub(crate) stderr: Result<Vec<u8>>,
}

/// Run `command` with [`BASE_ENV`] and the variables it was given, write `body` to it, and
/// wait for it. Dropping the future ends the program and whatever it started.
pub(crate) async fn ask(mut command: Command, body: &Value) -> Result<Ran> {
    let given: Vec<(OsString, OsString)> = command
        .as_std()
        .get_envs()
        .filter_map(|(name, value)| Some((name.to_owned(), value?.to_owned())))
        .collect();
    command
        .env_clear()
        .envs(forwarded_env(std::env::vars_os()))
        .envs(given)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command
        .spawn()
        .map_err(|error| Error::Invalid(format!("spawn failed: {error}")))?;
    #[cfg(unix)]
    let _process_group = child.id().map(|pid| ProcessGroup {
        pgid: nix::unistd::Pid::from_raw(pid as i32),
    });
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let ended = async {
        let status = child.wait().await;
        let status = status.map_err(|error| Error::Invalid(format!("process failed: {error}")))?;
        Ok(status.code())
    };
    converse(body, stdin, stdout, stderr, ended).await
}

/// Ends a confined program and what it started, when nobody waits for it any more.
struct Confined {
    child: Box<dyn ExecChild>,
    signal: Option<std::sync::Arc<dyn ProcessSignal>>,
}

impl Drop for Confined {
    fn drop(&mut self) {
        let _ = match &self.signal {
            Some(signal) => signal.signal_group(Signal::Kill),
            None => self.child.signal_group(Signal::Kill),
        };
    }
}

/// As [`ask`], with the program held to what the model's commands may do.
pub(crate) async fn ask_confined(
    confinement: &Confinement,
    spec: SpawnSpec,
    body: &Value,
) -> Result<Ran> {
    let started = confinement
        .clone()
        .with_env_of(|name| BASE_ENV.contains(&name))
        .spawn(spec.with_stdin(Stdin::Piped).with_errors_apart(true))
        .await;
    let child = started.map_err(|error| Error::Invalid(format!("spawn failed: {error}")))?;
    let signal = child.signal_handle();
    let mut confined = Confined { child, signal };
    let stdin = confined.child.stdin();
    let stdout = confined.child.output();
    let stderr = confined.child.errors();
    let ended = async {
        let status = confined.child.wait().await;
        let status = status.map_err(|error| Error::Invalid(format!("process failed: {error}")))?;
        Ok(status.code)
    };
    converse(body, stdin, Some(stdout), stderr, ended).await
}

/// Write `body` to a program and take in what it says until it has ended.
async fn converse(
    body: &Value,
    stdin: Option<impl AsyncWrite + Unpin>,
    stdout: Option<impl AsyncRead + Unpin>,
    stderr: Option<impl AsyncRead + Unpin>,
    ended: impl Future<Output = Result<Option<i32>>>,
) -> Result<Ran> {
    let bytes = serde_json::to_vec(body)
        .map_err(|error| Error::Invalid(format!("payload failed: {error}")))?;
    let written = async {
        let Some(mut stdin) = stdin else {
            return Ok(());
        };
        let sent = match stdin.write_all(&bytes).await {
            Ok(()) => stdin.shutdown().await,
            failed => failed,
        };
        match sent {
            // The handler stopped reading, which it may: whether Servo sees
            // that depends on timing, so its answer cannot depend on it.
            Err(error) if error.kind() != ErrorKind::BrokenPipe => {
                Err(Error::Invalid(format!("stdin write failed: {error}")))
            }
            _ => Ok(()),
        }
    };
    let (written, stdout, stderr, code) =
        tokio::join!(written, read_capped(stdout), read_capped(stderr), ended);
    Ok(Ran {
        code: code?,
        written,
        stdout,
        stderr,
    })
}

/// The failure of a program that ended with `code`.
pub(crate) fn failed(code: Option<i32>) -> Error {
    Error::Invalid(format!(
        "handler exited with status {}",
        code.map_or_else(|| "signal".to_owned(), |code| code.to_string())
    ))
}

/// Read a child pipe without keeping more than [`OUTPUT_CAP`] bytes, draining
/// the rest so an oversized handler cannot block on a full pipe.
async fn read_capped<R>(reader: Option<R>) -> Result<Vec<u8>>
where
    R: AsyncRead + Unpin,
{
    let Some(mut reader) = reader else {
        return Ok(Vec::new());
    };
    let mut kept = Vec::new();
    let mut overflow = false;
    let mut chunk = [0u8; 8192];
    loop {
        let read = reader
            .read(&mut chunk)
            .await
            .map_err(|error| Error::Invalid(format!("handler pipe failed: {error}")))?;
        if read == 0 {
            break;
        }
        if !overflow {
            if kept.len().saturating_add(read) > OUTPUT_CAP {
                overflow = true;
            } else {
                kept.extend_from_slice(&chunk[..read]);
            }
        }
    }
    if overflow {
        return Err(Error::Invalid("handler output exceeded 1 MiB".to_owned()));
    }
    Ok(kept)
}

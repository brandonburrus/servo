//! Running the program of a hook: what it gets, and what it says.

use std::ffi::OsString;
use std::io::ErrorKind;
use std::process::Stdio;

use serde_json::Value;
use servo_agent_sdk::{BASE_ENV, Error, Result};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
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
    let bytes = serde_json::to_vec(body)
        .map_err(|error| Error::Invalid(format!("payload failed: {error}")))?;
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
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
    let (written, stdout, stderr, status) = tokio::join!(
        written,
        read_capped(stdout),
        read_capped(stderr),
        child.wait()
    );
    let status = status.map_err(|error| Error::Invalid(format!("process failed: {error}")))?;
    Ok(Ran {
        code: status.code(),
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

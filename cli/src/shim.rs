//! The other name this binary answers to: a plugin command's shim.
//!
//! A session puts one symlink per hosted command on the shell's `PATH`, each
//! pointing at `servo`. Started under one of those names, `servo` is not the
//! harness any more: it forwards its arguments to the session that owns the socket
//! it was given, streams what comes back, and exits with the code it was handed.
//!
//! Nothing here is async. The whole program is a socket, one request, and some
//! writes to two file descriptors, and building a reactor to say that would put
//! the reactor's lifetime between the process and its exit code.
//!
//! Protocol: `spec/tech/protocols.md#dispatcher-protocol`.

use std::ffi::{OsStr, OsString};
use std::io::{self, BufRead as _, IsTerminal as _, Read as _, Write as _};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use crate::style;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use servo_agent_sdk::{
    InvokeParams, InvokeResult, METHOD_INVOKE, Notification, OutputParams, REQUEST_LIMIT, Request,
    Response, STDIN_LIMIT, Stream, VERSION,
};

/// The code a shim exits with when the session it belongs to cannot be reached.
///
/// `EX_UNAVAILABLE`: the command exists, but what would run it is not here.
pub(crate) const UNREACHABLE: u8 = 69;

/// The name this binary was started under as a session shim, or `None` when it
/// is the harness itself.
///
/// A shim runs only inside a session with `SERVO_SOCKET` set, under a name that
/// is an executable in the session's own `bin/`: the `PATH` entry spelled
/// `<SERVO_SESSION_ID>/bin`. A renamed or symlinked install elsewhere is the
/// harness and must not be mistaken for a shim just because its file name
/// differs from the program's own. The entry is looked for anywhere on `PATH`,
/// because a venv activation or a login shell puts directories ahead of it.
///
/// Directory identity is compared by file identity rather than canonical paths:
/// resolving a path component by component would read the metadata of the
/// protected `sessions/` directory above the session's own bin.
#[must_use]
pub(crate) fn invoked_as(argv0: &OsStr, program: &str) -> Option<String> {
    let socket = std::env::var_os("SERVO_SOCKET");
    let session = std::env::var_os("SERVO_SESSION_ID");
    let path = std::env::var_os("PATH");
    invoked_as_in(
        argv0,
        program,
        socket.as_deref(),
        session.as_deref(),
        path.as_deref(),
    )
}

fn invoked_as_in(
    argv0: &OsStr,
    program: &str,
    socket: Option<&OsStr>,
    session: Option<&OsStr>,
    path: Option<&OsStr>,
) -> Option<String> {
    socket.filter(|value| !value.is_empty())?;
    let session = session?;
    let bin = std::env::split_paths(path?).find(|entry| {
        entry.file_name() == Some(OsStr::new("bin"))
            && entry.parent().and_then(Path::file_name) == Some(session)
    })?;
    let requested = Path::new(argv0);
    let name = requested.file_name()?.to_str()?;
    if name == program {
        return None;
    }
    let candidate = if requested.components().count() > 1 {
        requested.to_path_buf()
    } else {
        bin.join(name)
    };
    let bin = std::fs::metadata(bin).ok()?;
    let parent = std::fs::metadata(candidate.parent()?).ok()?;
    if (bin.dev(), bin.ino()) != (parent.dev(), parent.ino()) {
        return None;
    }
    let metadata = std::fs::metadata(&candidate).ok()?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return None;
    }
    Some(name.to_owned())
}

/// A shim that could not hand back an exit code.
#[derive(Debug)]
pub(crate) struct ShimError {
    problem: String,
    code: u8,
}

impl ShimError {
    fn new(problem: impl Into<String>, code: u8) -> Self {
        Self {
            problem: problem.into(),
            code,
        }
    }

    /// The code the process should exit with.
    #[must_use]
    pub(crate) fn code(&self) -> u8 {
        self.code
    }

    /// What went wrong, without the program's name in front.
    pub(crate) fn problem(&self) -> &str {
        &self.problem
    }

    /// One line, the way a command reports its own failure.
    pub(crate) fn print(&self) {
        style::say(style::stderr(format_args!("servo: {}", self.problem)));
    }
}

/// Where a session's socket is and what opens it.
#[derive(Debug, Clone)]
pub(crate) struct Client {
    socket: PathBuf,
    token: String,
}

impl Client {
    /// The session this process was started in, from the variables it was given.
    pub(crate) fn from_env() -> Result<Self, ShimError> {
        let socket = std::env::var_os("SERVO_SOCKET").ok_or_else(|| {
            ShimError::new(
                "plugin command shims only work inside a servo session (SERVO_SOCKET is not set)",
                UNREACHABLE,
            )
        })?;
        let token = std::env::var("SERVO_TOKEN").map_err(|_| {
            ShimError::new(
                "the session did not give the command its token (SERVO_TOKEN is not set)",
                UNREACHABLE,
            )
        })?;
        Ok(Self {
            socket: PathBuf::from(socket),
            token,
        })
    }

    /// The token a request to this session carries.
    pub(crate) fn token(&self) -> &str {
        &self.token
    }

    /// Ask the session something about itself and wait for its one answer.
    ///
    /// `None` is a socket that is gone. A refused connection is an error instead,
    /// because macOS also refuses one when a live session's queue is full.
    pub(crate) fn ask<P, R>(&self, method: &str, params: P) -> Result<Option<R>, ShimError>
    where
        P: serde::Serialize,
        R: serde::de::DeserializeOwned,
    {
        let mut socket = match UnixStream::connect(&self.socket) {
            Ok(socket) => socket,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(self.unreachable(&error)),
        };
        let request = Request {
            jsonrpc: VERSION.to_owned(),
            id: 1,
            method: method.to_owned(),
            params,
        };
        let mut line = serde_json::to_string(&request).map_err(|error| {
            ShimError::new(format!("the request could not be built: {error}"), 1)
        })?;
        line.push('\n');
        socket
            .write_all(line.as_bytes())
            .and_then(|()| socket.flush())
            .map_err(|error| {
                ShimError::new(format!("the request was not sent: {error}"), UNREACHABLE)
            })?;
        let mut answer = Vec::new();
        io::BufReader::new(socket)
            .take(REQUEST_LIMIT as u64)
            .read_until(b'\n', &mut answer)
            .map_err(|error| {
                ShimError::new(
                    format!("the session stopped answering: {error}"),
                    UNREACHABLE,
                )
            })?;
        let answer: Response<R> = serde_json::from_slice(&answer).map_err(|error| {
            ShimError::new(
                format!("the session sent an unreadable answer: {error}"),
                UNREACHABLE,
            )
        })?;
        match (answer.error, answer.result) {
            (Some(error), _) => Err(ShimError::new(error.message, 1)),
            (None, Some(result)) => Ok(Some(result)),
            (None, None) => Err(ShimError::new(
                "the session answered with nothing",
                UNREACHABLE,
            )),
        }
    }

    fn unreachable(&self, error: &io::Error) -> ShimError {
        ShimError::new(
            format!(
                "session not reachable (SERVO_SOCKET={}, {error})",
                self.socket.display()
            ),
            UNREACHABLE,
        )
    }

    fn connect(&self) -> Result<UnixStream, ShimError> {
        UnixStream::connect(&self.socket).map_err(|error| self.unreachable(&error))
    }

    /// Ask the session to run `name`, streaming its output to this process's own.
    ///
    /// Returns the exit code the command earned, or why it never produced one.
    pub(crate) fn call(&self, name: &str, argv: &[String]) -> Result<i32, ShimError> {
        // A terminal is not read: the command would be handed nothing either way, and
        // waiting for an end-of-file that a person has no reason to type would hang a
        // command that asked for none.
        let stdin = io::stdin();
        self.call_reading((!stdin.is_terminal()).then(|| stdin.lock()), name, argv)
    }

    fn call_reading(
        &self,
        stdin: Option<impl io::Read>,
        name: &str,
        argv: &[String],
    ) -> Result<i32, ShimError> {
        let mut params = InvokeParams::new(&self.token, name);
        params.argv = argv.to_vec();
        // The session runs the command in the shim's directory rather than its
        // own: a plugin command behaves like any other command in a pipeline.
        // A directory the request cannot name would run the command somewhere
        // else, so it is refused here rather than replaced.
        params.cwd = std::env::current_dir()
            .map_err(|error| {
                ShimError::new(
                    format!(
                        "the working directory this command was started in is unavailable: {error}"
                    ),
                    1,
                )
            })?
            .to_str()
            .map(str::to_owned)
            .ok_or_else(|| {
                ShimError::new(
                    "the working directory this command was started in is not UTF-8",
                    1,
                )
            })?;
        params.env = session_env();

        // Arguments that are too large without stdin are refused before the
        // session is contacted, so a broken socket does not hide the refusal.
        build_request_line(&params)?;

        // A session that is gone says so at once, before a wait on a pipe that may never
        // close. The session gives a connection little time to send its request, and what
        // writes the pipe can take as long as it likes, so that one is opened after it.
        if let Some(stdin) = stdin {
            drop(self.connect()?);
            params.stdin_b64 = read_stdin(stdin)?.map(|bytes| BASE64.encode(bytes));
        }
        let line = build_request_line(&params)?;
        let mut socket = self.connect()?;

        socket
            .write_all(line.as_bytes())
            .and_then(|()| socket.flush())
            .map_err(|error| {
                ShimError::new(format!("the request was not sent: {error}"), UNREACHABLE)
            })?;

        let mut reader = io::BufReader::new(socket);
        let mut reply = None;
        loop {
            // One frame at a time, because a command's output can be arbitrarily
            // long: capping the connection would truncate it, and a script would
            // see the wrong answer rather than a failure.
            let mut frame = Vec::new();
            let read = (&mut reader)
                .take(REQUEST_LIMIT as u64 + 1)
                .read_until(b'\n', &mut frame);
            match read {
                Ok(0) => break,
                Ok(_) => {}
                Err(error) => {
                    return Err(ShimError::new(
                        format!("the session stopped answering: {error}"),
                        UNREACHABLE,
                    ));
                }
            }
            if frame.len() > REQUEST_LIMIT {
                return Err(ShimError::new(
                    "the session sent a frame over the limit this protocol carries",
                    UNREACHABLE,
                ));
            }
            if frame.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            let value: serde_json::Value = serde_json::from_slice(&frame).map_err(|error| {
                ShimError::new(
                    format!("the session sent something unreadable: {error}"),
                    UNREACHABLE,
                )
            })?;
            // A notification is output; the one frame that is not is the answer,
            // and it ends the connection.
            if value.get("method").is_some() {
                let frame: Notification<OutputParams> =
                    serde_json::from_value(value).map_err(|error| {
                        ShimError::new(
                            format!("the session sent unreadable output: {error}"),
                            UNREACHABLE,
                        )
                    })?;
                match write_output(&frame.params, name, &mut io::stdout(), &mut io::stderr()) {
                    Ok(()) => {}
                    // The reader is gone, as in `hello … | head -1`: whatever this
                    // command writes next has nowhere to go. Draining it would run
                    // the command to completion for a reader that already stopped,
                    // so the connection is dropped instead, which is what ends the
                    // invocation on the other side.
                    Err(Fault::Closed) => return Ok(0),
                    Err(Fault::Failed(error)) => {
                        return Err(ShimError::new(
                            format!("{name} output could not be written: {error}"),
                            1,
                        ));
                    }
                }
            } else {
                let response: Response<InvokeResult> =
                    serde_json::from_value(value).map_err(|error| {
                        ShimError::new(
                            format!("the session sent an unreadable answer: {error}"),
                            UNREACHABLE,
                        )
                    })?;
                reply = Some(response);
                break;
            }
        }
        let Some(reply) = reply else {
            return Err(ShimError::new(
                "the session closed the connection without answering",
                UNREACHABLE,
            ));
        };
        if let Some(error) = &reply.error {
            // The session names the refusal, and the class it falls in is the exit
            // code a shell expects for that kind of failure: 126 for a session that
            // would not run it, 127 for a name it does not host, 75 for one that is
            // closing.
            let code = reply.refusal().map_or(1, |refusal| refusal.exit_code());
            return Err(ShimError::new(
                error.message.clone(),
                u8::try_from(code).unwrap_or(1),
            ));
        }
        reply
            .result
            .map(|result| result.exit_code)
            .ok_or_else(|| ShimError::new("the session answered with nothing", UNREACHABLE))
    }
}

/// The caller's environment, forwarded for the session to filter.
///
/// The session keeps only `SERVO_*` and the names the invoked command's
/// allowlist grants, so sending everything here lets an allowlisted command
/// see the caller's value without trusting the shim to decide what is visible.
fn session_env() -> std::collections::BTreeMap<String, String> {
    from_env(std::env::vars_os())
}

/// The entries of `vars` the host may pass to an invoked command.
///
/// The whole environment is forwarded; the session filters it against the
/// command's allowlist and the `SERVO_*` names, so a caller cannot see a value
/// the command is not granted. Decoded lossily rather than with
/// `std::env::vars`, which panics on a value that is not UTF-8: the environment
/// here is the user's shell's, and a name or value is no more UTF-8 than any
/// other.
fn from_env(
    vars: impl IntoIterator<Item = (OsString, OsString)>,
) -> std::collections::BTreeMap<String, String> {
    vars.into_iter()
        .filter_map(|(key, value)| {
            let key = key.into_string().ok()?;
            Some((key, value.to_string_lossy().into_owned()))
        })
        .collect()
}

/// Serializes the invocation into the single newline-terminated request line,
/// refusing one the session would not read.
fn build_request_line(params: &InvokeParams) -> Result<String, ShimError> {
    let request = Request {
        jsonrpc: VERSION.to_owned(),
        id: 1,
        method: METHOD_INVOKE.to_owned(),
        params: params.clone(),
    };
    let mut line = serde_json::to_string(&request)
        .map_err(|error| ShimError::new(format!("the request could not be built: {error}"), 1))?;
    line.push('\n');
    if line.len() > REQUEST_LIMIT {
        // A request the session will not read is not a refusal it can answer,
        // so the arguments are refused here, where there is someone to tell.
        return Err(ShimError::new(
            format!("the arguments are over the {REQUEST_LIMIT} byte limit this protocol carries"),
            2,
        ));
    }
    Ok(line)
}

/// This process's standard input, when there is something to read.
fn read_stdin(stdin: impl io::Read) -> Result<Option<Vec<u8>>, ShimError> {
    let mut bytes = Vec::new();
    stdin
        .take(STDIN_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| ShimError::new(format!("stdin could not be read: {error}"), 1))?;
    if bytes.len() > STDIN_LIMIT {
        // 2 is what a command uses for misuse of its own arguments, and piping a
        // file into one is as close to that as this side can tell.
        return Err(ShimError::new(
            format!("stdin is over the {STDIN_LIMIT} byte limit this protocol carries"),
            2,
        ));
    }
    Ok((!bytes.is_empty()).then_some(bytes))
}

/// Why a command's output stopped reaching this process's streams.
#[derive(Debug)]
enum Fault {
    /// Nothing is reading that stream any more.
    Closed,
    /// The write failed for a reason of its own.
    Failed(io::Error),
}

/// Write one frame's bytes to the matching stream, as they arrive.
///
/// A command's output is streamed rather than collected so a long one behaves in
/// a pipeline the way any other command does, and so a reader that stops reading
/// stops the command rather than being handed the rest of its output.
fn write_output(
    output: &OutputParams,
    name: &str,
    stdout: &mut dyn io::Write,
    stderr: &mut dyn io::Write,
) -> Result<(), Fault> {
    let bytes = BASE64.decode(&output.data_b64).map_err(|error| {
        Fault::Failed(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{name} sent output that was not base64: {error}"),
        ))
    })?;
    let written = match output.stream {
        Stream::Stdout => stdout.write_all(&bytes).and_then(|()| stdout.flush()),
        Stream::Stderr => stderr.write_all(&bytes).and_then(|()| stderr.flush()),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unrecognized output stream",
        )),
    };
    written.map_err(|error| {
        if error.kind() == io::ErrorKind::BrokenPipe {
            Fault::Closed
        } else {
            Fault::Failed(error)
        }
    })
}

#[cfg(test)]
mod tests;

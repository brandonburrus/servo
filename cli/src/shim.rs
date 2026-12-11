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
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use servo_protocol::{
    InvokeParams, InvokeResult, METHOD_INVOKE, Notification, OutputParams, REQUEST_LIMIT, Request,
    Response, STDIN_LIMIT, Stream, VERSION,
};

/// The code a shim exits with when the session it belongs to cannot be reached.
///
/// `EX_UNAVAILABLE`: the command exists, but what would run it is not here.
pub(crate) const UNREACHABLE: u8 = 69;

/// The name this binary was started under, or `None` when that name is `servo`'s
/// own.
///
/// The session's shims are symlinks to this executable, so `argv[0]` is the only
/// thing that says which command was asked for.
#[must_use]
pub(crate) fn invoked_as(argv0: &OsStr) -> Option<String> {
    let name = Path::new(argv0).file_name()?.to_str()?;
    if name == "servo" {
        None
    } else {
        Some(name.to_owned())
    }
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

    /// One line, the way a command reports its own failure.
    pub(crate) fn print(&self) {
        eprintln!("servo: {}", self.problem);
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

    /// The session this process is hosting: a dispatcher and the token it minted.
    pub(crate) fn of(dispatcher: &servo_core::Dispatcher) -> Self {
        Self {
            socket: dispatcher.socket().to_path_buf(),
            token: dispatcher.token().to_owned(),
        }
    }

    /// Ask the session to run `name`, streaming its output to this process's own.
    ///
    /// Returns the exit code the command earned, or why it never produced one.
    pub(crate) fn call(&self, name: &str, argv: &[String]) -> Result<i32, ShimError> {
        let stdin = read_stdin()?;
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
        params.stdin_b64 = stdin.map(|bytes| BASE64.encode(bytes));

        let request = Request {
            jsonrpc: VERSION.to_owned(),
            id: 1,
            method: METHOD_INVOKE.to_owned(),
            params,
        };
        let mut line = serde_json::to_string(&request).map_err(|error| {
            ShimError::new(format!("the request could not be built: {error}"), 1)
        })?;
        line.push('\n');
        if line.len() > REQUEST_LIMIT {
            // A request the session will not read is not a refusal it can answer,
            // so the arguments are refused here, where there is someone to tell.
            return Err(ShimError::new(
                format!(
                    "the arguments are over the {REQUEST_LIMIT} byte limit this protocol carries"
                ),
                2,
            ));
        }

        let mut socket = UnixStream::connect(&self.socket).map_err(|error| {
            ShimError::new(
                format!(
                    "session not reachable (SERVO_SOCKET={}, {error})",
                    self.socket.display()
                ),
                UNREACHABLE,
            )
        })?;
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

/// The environment a command is told about: `SERVO_*` only.
///
/// Everything else is the session's, and sending it would let one command see
/// variables it was never given.
fn session_env() -> std::collections::BTreeMap<String, String> {
    from_env(std::env::vars_os())
}

/// The `SERVO_*` entries of `vars`.
///
/// Decoded lossily rather than with `std::env::vars`, which panics on a value
/// that is not UTF-8: the environment here is the user's shell's, and a `SERVO_`
/// variable is no more UTF-8 than any other.
fn from_env(
    vars: impl IntoIterator<Item = (OsString, OsString)>,
) -> std::collections::BTreeMap<String, String> {
    vars.into_iter()
        .filter_map(|(key, value)| {
            let key = key.into_string().ok()?;
            key.starts_with("SERVO_")
                .then(|| (key, value.to_string_lossy().into_owned()))
        })
        .collect()
}

/// This process's standard input, when there is something to read.
///
/// A terminal is not read: the command would be handed nothing either way, and
/// waiting for an end-of-file that a person has no reason to type would hang a
/// command that asked for none.
fn read_stdin() -> Result<Option<Vec<u8>>, ShimError> {
    let stdin = io::stdin();
    if stdin.is_terminal() {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    stdin
        .lock()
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
mod tests {
    use super::*;

    #[test]
    fn the_binary_knows_its_own_name() {
        assert_eq!(invoked_as(OsStr::new("/usr/local/bin/servo")), None);
        assert_eq!(
            invoked_as(OsStr::new("/home/me/.servo/sessions/01/bin/hello")).as_deref(),
            Some("hello")
        );
        assert_eq!(invoked_as(OsStr::new("servo")), None);
    }

    /// A writer that fails every write with `kind`, so the two ways a write can
    /// fail are told apart without a real pipe.
    struct Broken(io::ErrorKind);

    impl io::Write for Broken {
        fn write(&mut self, _bytes: &[u8]) -> io::Result<usize> {
            Err(io::Error::from(self.0))
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::from(self.0))
        }
    }

    fn chunk(stream: Stream, text: &str) -> OutputParams {
        OutputParams {
            stream,
            data_b64: BASE64.encode(text),
        }
    }

    /// A reader that stopped reading is not this command's failure, and it is not
    /// something to carry on past: nothing this command writes next can be read.
    #[test]
    fn output_nobody_reads_stops_the_command_instead_of_draining_it() {
        let mut stdout = Broken(io::ErrorKind::BrokenPipe);
        let mut stderr = Broken(io::ErrorKind::BrokenPipe);
        let fault = write_output(
            &chunk(Stream::Stdout, "hello\n"),
            "hello",
            &mut stdout,
            &mut stderr,
        );
        assert!(matches!(fault, Err(Fault::Closed)), "{fault:?}");
    }

    #[test]
    fn a_write_that_failed_for_another_reason_is_reported() {
        let mut stdout = Broken(io::ErrorKind::StorageFull);
        let mut stderr = Broken(io::ErrorKind::StorageFull);
        let fault = write_output(
            &chunk(Stream::Stderr, "hello\n"),
            "hello",
            &mut stdout,
            &mut stderr,
        );
        assert!(matches!(fault, Err(Fault::Failed(_))), "{fault:?}");
    }

    #[test]
    fn output_arrives_on_the_stream_it_was_sent_on() {
        let (mut out_bytes, mut err_bytes) = (Vec::new(), Vec::new());
        let result = write_output(
            &chunk(Stream::Stdout, "to stdout\n"),
            "hello",
            &mut out_bytes,
            &mut err_bytes,
        );
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(out_bytes, b"to stdout\n");
        assert!(err_bytes.is_empty(), "{err_bytes:?}");
    }

    #[test]
    fn only_the_session_variables_are_sent_and_none_of_them_have_to_be_utf8() {
        use std::os::unix::ffi::OsStringExt as _;

        let vars = from_env([
            (OsString::from("PATH"), OsString::from("/usr/bin")),
            (
                OsString::from("SERVO_TOKEN"),
                OsString::from_vec(b"tok\xff".to_vec()),
            ),
            (
                OsString::from_vec(b"SERVO_\xff".to_vec()),
                OsString::from("x"),
            ),
        ]);
        assert_eq!(
            vars.get("SERVO_TOKEN").map(String::as_str),
            Some("tok\u{fffd}"),
            "a session variable is sent even when its value is not text"
        );
        assert_eq!(vars.len(), 1, "nothing else is sent, and nothing panics");
    }
}

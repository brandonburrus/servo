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
/// is an executable in the first directory on `PATH`: the session's `bin/`,
/// which a session prepends to its `PATH`. A renamed or symlinked install
/// elsewhere is the harness and must not be mistaken for a shim just because
/// its file name differs from the program's own.
///
/// Directory identity is compared by file identity rather than canonical paths:
/// resolving a path component by component would read the metadata of the
/// protected `sessions/` directory above the session's own bin.
#[must_use]
pub(crate) fn invoked_as(argv0: &OsStr, program: &str) -> Option<String> {
    let socket = std::env::var_os("SERVO_SOCKET");
    let path = std::env::var_os("PATH");
    invoked_as_in(argv0, program, socket.as_deref(), path.as_deref())
}

fn invoked_as_in(
    argv0: &OsStr,
    program: &str,
    socket: Option<&OsStr>,
    path: Option<&OsStr>,
) -> Option<String> {
    socket.filter(|value| !value.is_empty())?;
    let bin = std::env::split_paths(path?).next()?;
    if bin.as_os_str().is_empty() {
        return None;
    }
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

    /// One line, the way a command reports its own failure.
    pub(crate) fn print(&self) {
        eprintln!("{}", style::stderr(format_args!("servo: {}", self.problem)));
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
    use servo_agent_sdk::{METHOD_OUTPUT, Refusal, RpcError};

    #[test]
    fn the_binary_knows_its_own_name() {
        assert_eq!(
            invoked_as(OsStr::new("/usr/local/bin/servo"), "servo"),
            None
        );
        assert_eq!(invoked_as(OsStr::new("servo"), "servo"), None);
        assert_eq!(
            invoked_as(OsStr::new("/tmp/hello"), "servo"),
            None,
            "outside a session every name is the harness"
        );
    }

    /// A test build named something else is still the harness under its own name.
    #[test]
    fn the_expected_program_name_is_not_read_as_a_command() {
        let dir = tempfile::tempdir().expect("temp dir");
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).expect("bin dir");
        let fixture = bin.join("servo-fixture");
        std::fs::write(&fixture, b"").expect("fixture");
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755))
            .expect("executable fixture");
        let hello = bin.join("hello");
        std::fs::write(&hello, b"").expect("command");
        std::fs::set_permissions(&hello, std::fs::Permissions::from_mode(0o755))
            .expect("executable command");
        let path = std::env::join_paths([&bin]).expect("joined PATH");
        let socket = Some(OsStr::new("/run/servo-501/session.sock"));
        assert_eq!(
            invoked_as_in(fixture.as_os_str(), "servo-fixture", socket, Some(&path)),
            None
        );
        assert_eq!(
            invoked_as_in(hello.as_os_str(), "servo-fixture", socket, Some(&path)).as_deref(),
            Some("hello")
        );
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

    /// The answer the session sends once the command has run.
    fn answer(exit_code: i32) -> String {
        serde_json::to_string(&Response {
            jsonrpc: VERSION.to_owned(),
            id: 1,
            result: Some(InvokeResult { exit_code }),
            error: None,
        })
        .expect("an answer serializes")
    }

    /// One `command.output` frame.
    fn output(stream: Stream, text: &str) -> String {
        serde_json::to_string(&Notification {
            jsonrpc: VERSION.to_owned(),
            method: METHOD_OUTPUT.to_owned(),
            params: chunk(stream, text),
        })
        .expect("output serializes")
    }

    /// A session on the other end of a socket: it reads one invocation, answers
    /// with `frames` one line each, and hangs up.
    ///
    /// The request comes back over the channel so a test can check what the shim
    /// sent without a second socket.
    fn session(
        frames: Vec<String>,
    ) -> (
        tempfile::TempDir,
        Client,
        std::sync::mpsc::Receiver<Request<InvokeParams>>,
    ) {
        use std::os::unix::net::UnixListener;
        use std::sync::mpsc;

        let dir = tempfile::tempdir().expect("temp dir");
        let socket = dir.path().join("dispatch.sock");
        let listener = UnixListener::bind(&socket).expect("bind the session's socket");
        let (sent, received) = mpsc::channel();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("the shim connects");
            let mut reader = io::BufReader::new(stream.try_clone().expect("clone the stream"));
            let mut line = String::new();
            reader.read_line(&mut line).expect("the request line");
            let request: Request<InvokeParams> =
                serde_json::from_str(&line).expect("a request arrives");
            sent.send(request).expect("hand the request to the test");
            let mut stream = stream;
            for frame in frames {
                stream.write_all(frame.as_bytes()).expect("write a frame");
                stream.write_all(b"\n").expect("end the frame");
            }
            stream.flush().expect("flush");
        });
        (
            dir,
            Client {
                socket,
                token: "the session's token".to_owned(),
            },
            received,
        )
    }

    /// The whole point of the shim: the code the command earned is the code the
    /// shell sees, and the request names what the person typed.
    #[test]
    fn the_shim_answers_with_the_code_the_child_returned() {
        let (_dir, client, sent) = session(vec![answer(5)]);
        let code = client
            .call("hello", &["--loud".to_owned()])
            .expect("the session answered");
        assert_eq!(code, 5);

        let request = sent.recv().expect("the invocation");
        assert_eq!(request.method, METHOD_INVOKE);
        assert_eq!(request.params.token, "the session's token");
        assert_eq!(request.params.name, "hello");
        assert_eq!(request.params.argv, ["--loud"]);
        assert!(
            Path::new(&request.params.cwd).is_absolute(),
            "the command runs where the shim was started: {}",
            request.params.cwd
        );
    }

    /// Output is streamed before the answer rather than collected, and the answer
    /// still decides the exit code.
    #[test]
    fn output_that_arrives_before_the_answer_does_not_change_the_exit_code() {
        let (_dir, client, _sent) = session(vec![
            output(Stream::Stdout, "hello\n"),
            output(Stream::Stderr, "a warning\n"),
            answer(0),
        ]);
        assert_eq!(client.call("hello", &[]).expect("the session answered"), 0);
    }

    /// The session writes one frame per line and this side scans for the answer:
    /// a blank line is not one.
    #[test]
    fn a_blank_frame_is_not_the_answer() {
        let (_dir, client, _sent) = session(vec![String::new(), "   \t".to_owned(), answer(3)]);
        assert_eq!(client.call("hello", &[]).expect("the session answered"), 3);
    }

    /// A session that stops writing without answering is unreachable, not a
    /// command that succeeded with no code.
    #[test]
    fn a_session_that_hangs_up_without_answering_is_unreachable() {
        let (_dir, client, _sent) = session(Vec::new());
        let error = client.call("hello", &[]).expect_err("no answer");
        assert_eq!(error.code(), UNREACHABLE);
        assert!(
            error.problem.contains("without answering"),
            "{}",
            error.problem
        );
    }

    #[test]
    fn a_frame_the_shim_cannot_read_is_unreachable() {
        let (_dir, client, _sent) = session(vec!["{ this is not json".to_owned()]);
        let error = client.call("hello", &[]).expect_err("an unreadable frame");
        assert_eq!(error.code(), UNREACHABLE);
        assert!(error.problem.contains("unreadable"), "{}", error.problem);
    }

    /// The limit on a frame is the protocol's, and it holds on what the session
    /// sends as much as on what the shim does: a reader that buffered whatever
    /// arrived would hand a command an unbounded line.
    #[test]
    fn a_frame_over_the_limit_is_refused_rather_than_read() {
        let (_dir, client, _sent) = session(vec!["x".repeat(REQUEST_LIMIT + 1)]);
        let error = client
            .call("hello", &[])
            .expect_err("a frame over the limit");
        assert_eq!(error.code(), UNREACHABLE);
        assert!(
            error.problem.contains("over the limit"),
            "{}",
            error.problem
        );
    }

    /// An answer that is not an answer names what went wrong rather than reading
    /// as a session that said nothing.
    #[test]
    fn an_answer_the_shim_cannot_read_is_unreachable() {
        let (_dir, client, _sent) = session(vec![
            r#"{"jsonrpc":"2.0","id":1,"result":"zero"}"#.to_owned(),
        ]);
        let error = client.call("hello", &[]).expect_err("an unreadable answer");
        assert_eq!(error.code(), UNREACHABLE);
        assert!(
            error.problem.contains("unreadable answer"),
            "{}",
            error.problem
        );
    }

    /// A method frame that is not a `command.output` is not output, and is not
    /// silently dropped either.
    #[test]
    fn a_notification_the_shim_cannot_read_is_unreachable() {
        let (_dir, client, _sent) = session(vec![
            r#"{"jsonrpc":"2.0","method":"command.output","params":{"stream":"nowhere"}}"#
                .to_owned(),
        ]);
        let error = client
            .call("hello", &[])
            .expect_err("an unreadable notification");
        assert_eq!(error.code(), UNREACHABLE);
        assert!(
            error.problem.contains("unreadable output"),
            "{}",
            error.problem
        );
    }

    /// The refusal the session names is the class of failure, and that class is
    /// what a shell expects to branch on.
    #[test]
    fn a_refusal_names_the_exit_code_a_shell_expects() {
        for (refusal, code) in [
            (Refusal::Unauthorized, 126),
            (Refusal::UnknownCommand, 127),
            (Refusal::Busy, 75),
            (Refusal::Failed, 1),
        ] {
            let reply = serde_json::to_string(&Response::<InvokeResult> {
                jsonrpc: VERSION.to_owned(),
                id: 1,
                result: None,
                error: Some(RpcError::new(refusal, format!("{refusal} was refused"))),
            })
            .expect("a refusal serializes");
            let (_dir, client, _sent) = session(vec![reply]);
            let error = client
                .call("hello", &[])
                .expect_err("a refusal is not an answer");
            assert_eq!(error.code(), u8::try_from(code).expect("a small code"));
            assert!(
                error.problem.contains("was refused"),
                "the session's own words reach stderr: {}",
                error.problem
            );
        }
    }

    /// A code this protocol does not reserve is still a failure, and a failure is
    /// not allowed to look like success.
    #[test]
    fn an_error_with_no_reserved_code_still_fails() {
        let (_dir, client, _sent) = session(vec![
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":1234,"message":"something else"}}"#
                .to_owned(),
        ]);
        assert_eq!(client.call("hello", &[]).expect_err("an error").code(), 1);
    }

    #[test]
    fn an_answer_with_neither_a_result_nor_an_error_is_unreachable() {
        let (_dir, client, _sent) = session(vec![r#"{"jsonrpc":"2.0","id":1}"#.to_owned()]);
        let error = client
            .call("hello", &[])
            .expect_err("nothing to answer with");
        assert_eq!(error.code(), UNREACHABLE);
        assert!(
            error.problem.contains("answered with nothing"),
            "{}",
            error.problem
        );
    }

    #[test]
    fn a_session_that_is_not_there_is_unreachable() {
        let dir = tempfile::tempdir().expect("temp dir");
        let client = Client {
            socket: dir.path().join("no-such-socket"),
            token: "the session's token".to_owned(),
        };
        let error = client
            .call("hello", &[])
            .expect_err("nothing to connect to");
        assert_eq!(error.code(), UNREACHABLE);
        assert!(
            error.problem.contains("session not reachable"),
            "{}",
            error.problem
        );
    }

    /// A request the session will not read is refused here, where there is
    /// someone to tell, and nothing is written to a socket nobody reads.
    #[test]
    fn arguments_over_the_request_limit_are_refused_before_anything_is_sent() {
        let dir = tempfile::tempdir().expect("temp dir");
        let client = Client {
            // Not a socket at all: connecting would be the next failure, and this
            // test is about never getting there.
            socket: dir.path().join("no-such-socket"),
            token: "the session's token".to_owned(),
        };
        let huge = vec!["x".repeat(REQUEST_LIMIT)];
        let error = client.call("hello", &huge).expect_err("too big to send");
        assert_eq!(error.code(), 2, "{}", error.problem);
    }

    #[test]
    fn output_that_is_not_base64_is_a_write_that_failed() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let fault = write_output(
            &OutputParams {
                stream: Stream::Stdout,
                data_b64: "not base64 at all".to_owned(),
            },
            "hello",
            &mut out,
            &mut err,
        );
        match fault {
            Err(Fault::Failed(error)) => {
                assert!(
                    error.to_string().contains("not base64"),
                    "the command is named: {error}"
                );
            }
            other => panic!("{other:?}"),
        }
    }

    /// A shim is an executable in the session's bin directory, which the
    /// session puts first on `PATH`, and only runs when `SERVO_SOCKET` is set.
    /// A renamed or symlinked install elsewhere is the harness itself.
    #[test]
    fn a_shim_is_a_command_in_the_sessions_bin_directory() {
        use std::os::unix::ffi::OsStringExt as _;

        let dir = tempfile::tempdir().expect("temp dir");
        let bin = dir.path().join("bin");
        let other = dir.path().join("other");
        std::fs::create_dir_all(&bin).expect("bin dir");
        std::fs::create_dir_all(&other).expect("other dir");
        let hello = bin.join("hello");
        std::fs::write(&hello, b"").expect("command");
        std::fs::set_permissions(&hello, std::fs::Permissions::from_mode(0o755))
            .expect("executable command");
        let sv = other.join("sv");
        std::fs::write(&sv, b"").expect("renamed install");
        std::fs::set_permissions(&sv, std::fs::Permissions::from_mode(0o755))
            .expect("executable install");
        let servo_nightly = other.join("servo-nightly");
        std::os::unix::fs::symlink(&sv, &servo_nightly).expect("symlinked install");
        let not_executable = bin.join("not-executable");
        std::fs::write(&not_executable, b"").expect("file");
        let alias = dir.path().join("bin-alias");
        std::os::unix::fs::symlink(&bin, &alias).expect("bin alias");
        let path = std::env::join_paths([&alias, Path::new("/usr/bin")]).expect("joined PATH");
        let socket = Some(OsStr::new("/run/servo-501/session.sock"));

        assert_eq!(
            invoked_as_in(OsStr::new("hello"), "servo", socket, Some(&path)),
            Some("hello".to_owned()),
            "a bare command name resolves in the session bin directory"
        );
        assert_eq!(
            invoked_as_in(hello.as_os_str(), "servo", socket, Some(&path)),
            Some("hello".to_owned()),
            "an absolute path to the session command is the shim too"
        );
        assert_eq!(
            invoked_as_in(
                alias.join("hello").as_os_str(),
                "servo",
                socket,
                Some(&path)
            ),
            Some("hello".to_owned()),
            "the session bin directory may be reached through an alias"
        );
        assert_eq!(
            invoked_as_in(sv.as_os_str(), "servo", socket, Some(&path)),
            None,
            "a renamed install outside the session bin directory is the harness"
        );
        assert_eq!(
            invoked_as_in(servo_nightly.as_os_str(), "servo", socket, Some(&path)),
            None,
            "a symlinked install outside the session bin directory is the harness"
        );
        assert_eq!(
            invoked_as_in(OsStr::new("sv"), "servo", socket, Some(&path)),
            None,
            "a bare name is a shim only if it is in the session bin directory"
        );
        assert_eq!(
            invoked_as_in(OsStr::new("not-executable"), "servo", socket, Some(&path)),
            None,
            "a file that is not executable cannot be a command"
        );
        assert_eq!(
            invoked_as_in(OsStr::new("servo"), "servo", socket, Some(&path)),
            None,
            "the harness's own name is never a shim"
        );
        assert_eq!(
            invoked_as_in(OsStr::new("hello"), "servo", None, Some(&path)),
            None,
            "without SERVO_SOCKET the process is the harness"
        );
        assert_eq!(
            invoked_as_in(
                OsStr::new("hello"),
                "servo",
                Some(OsStr::new("")),
                Some(&path)
            ),
            None,
            "an empty SERVO_SOCKET names no session"
        );
        assert_eq!(
            invoked_as_in(OsStr::new("/"), "servo", socket, Some(&path)),
            None,
            "no file name to read"
        );
        assert_eq!(
            invoked_as_in(
                &OsString::from_vec(b"/bin/h\xffello".to_vec()),
                "servo",
                socket,
                Some(&path)
            ),
            None,
            "a name that is not text names no command"
        );
    }

    #[test]
    fn the_caller_environment_is_forwarded_and_a_non_utf8_value_survives_lossily() {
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
        assert_eq!(
            vars.get("PATH").map(String::as_str),
            Some("/usr/bin"),
            "the caller's environment is forwarded for the session to filter"
        );
        assert_eq!(
            vars.len(),
            2,
            "a non-UTF-8 name is not sent, and nothing panics"
        );
    }
}

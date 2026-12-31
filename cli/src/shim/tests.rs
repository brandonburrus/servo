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

const SESSION: &str = "01J0SESSION";

fn session_id() -> Option<&'static OsStr> {
    Some(OsStr::new(SESSION))
}

/// A test build named something else is still the harness under its own name.
#[test]
fn the_expected_program_name_is_not_read_as_a_command() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bin = dir.path().join(SESSION).join("bin");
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
        invoked_as_in(
            fixture.as_os_str(),
            "servo-fixture",
            socket,
            session_id(),
            Some(&path)
        ),
        None
    );
    assert_eq!(
        invoked_as_in(
            hello.as_os_str(),
            "servo-fixture",
            socket,
            session_id(),
            Some(&path)
        )
        .as_deref(),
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
    OutputParams::new(stream, BASE64.encode(text))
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
        result: Some(InvokeResult::new(exit_code)),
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
        // One that looks whether the session is there leaves without a word.
        let (stream, line) = loop {
            let (stream, _) = listener.accept().expect("the shim connects");
            let mut reader = io::BufReader::new(stream.try_clone().expect("clone the stream"));
            let mut line = String::new();
            reader.read_line(&mut line).expect("the request line");
            if !line.is_empty() {
                break (stream, line);
            }
        };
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
        r#"{"jsonrpc":"2.0","method":"command.output","params":{"stream":"nowhere"}}"#.to_owned(),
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
        r#"{"jsonrpc":"2.0","id":1,"error":{"code":1234,"message":"something else"}}"#.to_owned(),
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

/// A socket that is gone is told apart from one that refuses, which may be a live
/// session with a full queue.
#[test]
fn a_session_request_is_skipped_only_when_the_socket_is_gone() {
    let dir = tempfile::tempdir().expect("temp dir");
    let asked = |socket: PathBuf| {
        let client = Client {
            socket,
            token: "the session's token".to_owned(),
        };
        client.ask::<_, ()>("secret.resolved", ())
    };

    assert!(matches!(asked(dir.path().join("gone")), Ok(None)));

    let refusing = dir.path().join("refusing");
    drop(std::os::unix::net::UnixListener::bind(&refusing).expect("a socket"));
    let error = asked(refusing).expect_err("nothing was told");
    assert!(
        error.problem().contains("not reachable"),
        "{}",
        error.problem()
    );
}

#[test]
fn output_that_is_not_base64_is_a_write_that_failed() {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let fault = write_output(
        &OutputParams::new(Stream::Stdout, "not base64 at all".to_owned()),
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
    let bin = dir.path().join(SESSION).join("bin");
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
    let alias = dir.path().join("alias").join(SESSION).join("bin");
    std::fs::create_dir_all(alias.parent().expect("alias parent")).expect("alias parent");
    std::os::unix::fs::symlink(&bin, &alias).expect("bin alias");
    let path = std::env::join_paths([&alias, Path::new("/usr/bin")]).expect("joined PATH");
    let socket = Some(OsStr::new("/run/servo-501/session.sock"));

    assert_eq!(
        invoked_as_in(
            OsStr::new("hello"),
            "servo",
            socket,
            session_id(),
            Some(&path)
        ),
        Some("hello".to_owned()),
        "a bare command name resolves in the session bin directory"
    );
    assert_eq!(
        invoked_as_in(
            hello.as_os_str(),
            "servo",
            socket,
            session_id(),
            Some(&path)
        ),
        Some("hello".to_owned()),
        "an absolute path to the session command is the shim too"
    );
    assert_eq!(
        invoked_as_in(
            alias.join("hello").as_os_str(),
            "servo",
            socket,
            session_id(),
            Some(&path)
        ),
        Some("hello".to_owned()),
        "the session bin directory may be reached through an alias"
    );
    assert_eq!(
        invoked_as_in(sv.as_os_str(), "servo", socket, session_id(), Some(&path)),
        None,
        "a renamed install outside the session bin directory is the harness"
    );
    assert_eq!(
        invoked_as_in(
            servo_nightly.as_os_str(),
            "servo",
            socket,
            session_id(),
            Some(&path)
        ),
        None,
        "a symlinked install outside the session bin directory is the harness"
    );
    assert_eq!(
        invoked_as_in(OsStr::new("sv"), "servo", socket, session_id(), Some(&path)),
        None,
        "a bare name is a shim only if it is in the session bin directory"
    );
    assert_eq!(
        invoked_as_in(
            OsStr::new("not-executable"),
            "servo",
            socket,
            session_id(),
            Some(&path)
        ),
        None,
        "a file that is not executable cannot be a command"
    );
    assert_eq!(
        invoked_as_in(
            OsStr::new("servo"),
            "servo",
            socket,
            session_id(),
            Some(&path)
        ),
        None,
        "the harness's own name is never a shim"
    );
    assert_eq!(
        invoked_as_in(
            OsStr::new("hello"),
            "servo",
            None,
            session_id(),
            Some(&path)
        ),
        None,
        "without SERVO_SOCKET the process is the harness"
    );
    assert_eq!(
        invoked_as_in(
            OsStr::new("hello"),
            "servo",
            Some(OsStr::new("")),
            session_id(),
            Some(&path)
        ),
        None,
        "an empty SERVO_SOCKET names no session"
    );
    assert_eq!(
        invoked_as_in(OsStr::new("/"), "servo", socket, session_id(), Some(&path)),
        None,
        "no file name to read"
    );
    assert_eq!(
        invoked_as_in(
            &OsString::from_vec(b"/bin/h\xffello".to_vec()),
            "servo",
            socket,
            session_id(),
            Some(&path)
        ),
        None,
        "a name that is not text names no command"
    );
}

/// A venv activation or a login shell puts directories ahead of the session's
/// `bin/`, and the shim is still the shim.
#[test]
fn the_sessions_bin_is_found_wherever_it_sits_on_path() {
    let dir = tempfile::tempdir().expect("temp dir");
    let venv = dir.path().join("venv").join("bin");
    let bin = dir.path().join(SESSION).join("bin");
    let other = dir.path().join("01J0OTHER").join("bin");
    for directory in [&venv, &bin, &other] {
        std::fs::create_dir_all(directory).expect("directory");
    }
    for command in [bin.join("hello"), other.join("elsewhere")] {
        std::fs::write(&command, b"").expect("command");
        std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o755))
            .expect("executable command");
    }
    let path = std::env::join_paths([&venv, &other, &bin]).expect("joined PATH");
    let socket = Some(OsStr::new("/run/servo-501/session.sock"));

    assert_eq!(
        invoked_as_in(
            OsStr::new("hello"),
            "servo",
            socket,
            session_id(),
            Some(&path)
        )
        .as_deref(),
        Some("hello"),
        "directories ahead on PATH do not hide the session's commands"
    );
    assert_eq!(
        invoked_as_in(
            OsStr::new("elsewhere"),
            "servo",
            socket,
            session_id(),
            Some(&path)
        ),
        None,
        "another session's bin holds none of this session's shims"
    );
    assert_eq!(
        invoked_as_in(OsStr::new("hello"), "servo", socket, None, Some(&path)),
        None,
        "without SERVO_SESSION_ID no directory is the session's"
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

/// The session gives a connection only a moment to send its request, and what writes the
/// pipe may need longer.
#[test]
fn no_connection_waits_for_what_the_pipe_brings() {
    struct Slow(std::sync::mpsc::Receiver<Vec<u8>>);

    impl io::Read for Slow {
        fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
            let bytes = self.0.recv().unwrap_or_default();
            into[..bytes.len()].copy_from_slice(&bytes);
            Ok(bytes.len())
        }
    }

    let dir = tempfile::tempdir().expect("temp dir");
    let socket = dir.path().join("session.sock");
    let listener = std::os::unix::net::UnixListener::bind(&socket).expect("bound");
    let shim = Client {
        socket,
        token: "token".to_owned(),
    };
    let (pipe, slow) = std::sync::mpsc::channel();
    let caller = std::thread::spawn(move || shim.call_reading(Some(Slow(slow)), "echo", &[]));

    let (mut looked, _) = listener.accept().expect("it looks for the session");
    let mut sent = Vec::new();
    looked.read_to_end(&mut sent).expect("and leaves again");
    assert_eq!(sent, b"");
    pipe.send(b"late".to_vec()).expect("it waits for the pipe");
    drop(pipe);

    let (request, _) = listener.accept().expect("the request");
    let mut line = String::new();
    let mut request = io::BufReader::new(request);
    request.read_line(&mut line).expect("the line");
    let line: Request<InvokeParams> = serde_json::from_str(&line).expect("a request");
    let stdin = line.params.stdin_b64.expect("the input");
    assert_eq!(BASE64.decode(stdin).expect("base64"), b"late");
    drop(request);
    let gone = caller.join().expect("no panic").expect_err("no answer");
    assert!(gone.problem().contains("without answering"), "{gone:?}");
}

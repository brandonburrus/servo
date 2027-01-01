use async_trait::async_trait;
use servo_agent_plugin_sdk::EventPayload;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::atomic::AtomicUsize;

use servo_agent_plugin_sdk::{ApprovalPolicy, ApprovalReport};
use servo_agent_plugin_sdk::{CommittedPayload, Event, SessionId, SessionOps, SessionRef};
use servo_agent_plugin_sdk::{Invocation, Registry, Result, Spawned};
use tokio::io::AsyncReadExt as _;
use tokio::sync::Notify;

mod checkpoint;

use super::*;
use crate::attention::tests::Heard;
use crate::config::OnAskDetached;
use crate::events::{DiscardEvents, EventSink, Fanout};
use crate::session::nobody_at;

struct Echo;

#[async_trait::async_trait]
impl Command for Echo {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("echo", "say what it is given", "echo [text]...")
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        use tokio::io::AsyncWriteExt as _;
        let mut line = invocation.argv.join(" ");
        if let Some(stdin) = &invocation.stdin {
            line.push(' ');
            line.push_str(&String::from_utf8_lossy(stdin));
        }
        io.stdout().write_all(line.as_bytes()).await.unwrap();
        io.stderr().write_all(b"done").await.unwrap();
        Ok(0)
    }
}

struct Boom;

#[async_trait::async_trait]
impl Command for Boom {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("boom", "always fails", "boom")
    }

    async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> Result<i32> {
        Err(servo_agent_plugin_sdk::Error::Other("it broke".to_owned()))
    }
}

struct Panics;

#[async_trait::async_trait]
impl Command for Panics {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("panics", "panics", "panics")
    }

    async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> Result<i32> {
        panic!("a plugin bug is not the session's problem");
    }
}

/// Says where it was started, then closes its own output, which is how a
/// command that is done early tells the shim there is nothing more coming.
struct Here;

#[async_trait::async_trait]
impl Command for Here {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("here", "says where it runs", "here")
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        use tokio::io::AsyncWriteExt as _;
        let cwd = invocation.cwd.display().to_string();
        io.stdout().write_all(cwd.as_bytes()).await.unwrap();
        io.stdout().flush().await.unwrap();
        io.stdout().shutdown().await.unwrap();
        Ok(0)
    }
}

/// A command that runs until something stops it, having first said it
/// started.
struct Blocks(Arc<Notify>);

#[async_trait::async_trait]
impl Command for Blocks {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("blocks", "runs until it is stopped", "blocks")
    }

    async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> Result<i32> {
        self.0.notify_one();
        std::future::pending().await
    }
}

/// A command that blocks its own thread, which no encoding of the contract
/// forbids and no runtime can stop: the only thing that can be asked of one
/// is that it does not take the session's runtime with it.
struct Sleeps {
    long: Duration,
    /// Said from inside the command, so a test can wait for it to be blocking
    /// rather than for it to have been admitted: the place is claimed before
    /// the invocation is spawned, and a shutdown that reaches one which never
    /// ran ends without ever waiting.
    started: Arc<Notify>,
}

impl Sleeps {
    fn new(long: Duration) -> Sleeps {
        Sleeps {
            long,
            started: Arc::new(Notify::new()),
        }
    }

    fn started(&self) -> Arc<Notify> {
        Arc::clone(&self.started)
    }
}

#[async_trait::async_trait]
impl Command for Sleeps {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("sleeps", "blocks its own thread", "sleeps")
    }

    async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> Result<i32> {
        self.started.notify_one();
        std::thread::sleep(self.long);
        Ok(0)
    }
}

/// A sink that cannot write, which is the one thing a call must not paper
/// over: the record is how the invocation is known to have happened.
struct Failing;

impl EventSink for Failing {
    fn write(&self, _event: Event) -> std::io::Result<()> {
        Err(std::io::Error::from(std::io::ErrorKind::StorageFull))
    }
}

/// Which session the running task is inside, which is what a full handle reads to
/// refuse an ask of that session from in here.
fn in_scope() -> String {
    crate::child::EXECUTING
        .try_with(ToString::to_string)
        .unwrap_or_else(|_| "none".to_owned())
}

/// Writes which session was in scope while it ran, once it has been handed one.
struct Probe;

#[async_trait::async_trait]
impl Command for Probe {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("probe", "asks the session it runs in", "probe")
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        if invocation.session.is_none() {
            return Err(servo_agent_plugin_sdk::Error::Other(
                "no session hosted".to_owned(),
            ));
        }
        use tokio::io::AsyncWriteExt as _;
        io.stdout().write_all(in_scope().as_bytes()).await.unwrap();
        Ok(0)
    }
}

/// Answers with the session the command it was asked from runs inside, or
/// `none` when no session was in scope.
struct Scoped(SessionId);

#[async_trait::async_trait]
#[async_trait]
impl SessionRef for Scoped {
    fn id(&self) -> SessionId {
        self.0.clone()
    }

    fn depth(&self) -> u8 {
        0
    }
}

#[async_trait]
impl SessionOps for Scoped {
    async fn spawn(&self, _spec: servo_agent_plugin_sdk::ChildSpec) -> Result<Spawned> {
        Err(servo_agent_plugin_sdk::Error::Other(
            "this test drives nothing".to_owned(),
        ))
    }
}

pub(crate) fn registered(commands: Vec<Arc<dyn Command>>) -> Vec<RegisteredCommand> {
    let mut registry = Registry::new("test_plugin");
    for command in commands {
        registry.command(command);
    }
    registry.into_contributions().commands().to_vec()
}

fn dispatcher(commands: Vec<Arc<dyn Command>>) -> (tempfile::TempDir, Dispatcher) {
    let home = tempfile::tempdir().expect("temp dir");
    let bin = home.path().join("bin");
    let dispatcher = Dispatcher::start(
        Some(SessionId::from("01J0000000000000000000000A")),
        Some(bin),
        &registered(commands),
        Emitter::new(Arc::new(DiscardEvents)),
        None,
    )
    .expect("a dispatcher starts");
    (home, dispatcher)
}

/// A dispatcher can serve the socket without installing shims, so a session
/// with no scripts on `PATH` still takes the call.
#[tokio::test]
async fn a_dispatcher_without_a_bin_dir_still_serves_the_socket() {
    let dir = tempfile::tempdir().expect("temp dir");
    let dispatcher = Dispatcher::start(
        None,
        None,
        &registered(vec![Arc::new(Echo)]),
        Emitter::new(Arc::new(DiscardEvents)),
        None,
    )
    .expect("a dispatcher starts");
    assert!(dispatcher.bin().is_none());
    assert!(
        !dispatcher.shell_env().iter().any(|(key, _)| key == "PATH"),
        "nothing is prepended when there is nowhere to put shims"
    );
    let frames = call(&dispatcher, "echo", &["hi"], &no_call(&dispatcher)).await;
    assert_eq!(exit_of(&frames), 0);
    assert_eq!(
        outputs(&frames),
        vec![
            ("stdout".to_owned(), "hi".to_owned()),
            ("stderr".to_owned(), "done".to_owned()),
        ]
    );
    assert!(dir.path().exists());
}

/// The token of a process that belongs to no call.
pub(crate) fn no_call(dispatcher: &Dispatcher) -> String {
    let env = dispatcher.shell_env();
    let token = env.into_iter().find(|(name, _)| name == TOKEN_ENV);
    token.expect("the shell is wired").1
}

/// A shim, as the CLI's client speaks to the socket. Returns the frames the
/// connection answered with.
pub(crate) async fn call(
    dispatcher: &Dispatcher,
    name: &str,
    argv: &[&str],
    token: &str,
) -> Vec<serde_json::Value> {
    call_with(dispatcher, name, argv, token, None).await
}

async fn call_with(
    dispatcher: &Dispatcher,
    name: &str,
    argv: &[&str],
    token: &str,
    stdin: Option<&[u8]>,
) -> Vec<serde_json::Value> {
    let stream = UnixStream::connect(dispatcher.socket())
        .await
        .expect("the socket is listening");
    let mut params = InvokeParams::new(token, name);
    params.argv = argv.iter().map(|arg| (*arg).to_owned()).collect();
    params.cwd = "/tmp".to_owned();
    params.stdin_b64 = stdin.map(|bytes| BASE64.encode(bytes));
    let request = Request {
        jsonrpc: VERSION.to_owned(),
        id: 7,
        method: METHOD_INVOKE.to_owned(),
        params,
    };
    let mut line = serde_json::to_string(&request).unwrap();
    line.push('\n');
    let (mut read, mut write) = stream.into_split();
    write.write_all(line.as_bytes()).await.unwrap();
    let mut text = String::new();
    read.read_to_string(&mut text).await.unwrap();
    text.lines()
        .map(|line| serde_json::from_str(line).expect("every line is a frame"))
        .collect()
}

/// [`call`] from code that cannot await, such as a reload's commit callback:
/// what came back within `patience`, or `None` when nothing answered.
pub(crate) fn call_blocking(
    socket: &Path,
    name: &str,
    token: &str,
    patience: Duration,
) -> Option<String> {
    use std::io::{Read as _, Write as _};

    let mut stream = std::os::unix::net::UnixStream::connect(socket).expect("the socket is bound");
    stream
        .set_read_timeout(Some(patience))
        .expect("a read timeout");
    let line = request_line(invoke_params(name, token));
    writeln!(stream, "{line}").expect("the request is written");
    let mut reply = String::new();
    stream.read_to_string(&mut reply).ok().map(|_| reply)
}

fn invoke_params(name: &str, token: &str) -> InvokeParams {
    let mut params = InvokeParams::new(token, name);
    params.cwd = "/tmp".to_owned();
    params
}

fn request_line(params: InvokeParams) -> String {
    serde_json::to_string(&Request {
        jsonrpc: VERSION.to_owned(),
        id: 7,
        method: METHOD_INVOKE.to_owned(),
        params,
    })
    .expect("a request")
}

/// Writes one line to the socket and reads whatever comes back, so a test can
/// say something the helper above would never build.
async fn raw(dispatcher: &Dispatcher, line: &str) -> String {
    let stream = UnixStream::connect(dispatcher.socket())
        .await
        .expect("the socket is listening");
    let (mut read, mut write) = stream.into_split();
    write
        .write_all(format!("{line}\n").as_bytes())
        .await
        .expect("write");
    let mut text = String::new();
    read.read_to_string(&mut text).await.expect("read");
    text
}

/// What one refusal says, from the reply a connection answered with.
fn refusal(text: &str) -> String {
    let line = text
        .lines()
        .next()
        .unwrap_or_else(|| panic!("no frame in {text:?}"));
    let frame: serde_json::Value = serde_json::from_str(line).expect("a frame");
    frame["error"]["message"]
        .as_str()
        .unwrap_or_else(|| panic!("no refusal in {text:?}"))
        .to_owned()
}

fn outputs(frames: &[serde_json::Value]) -> Vec<(String, String)> {
    frames
        .iter()
        .filter(|frame| frame["method"] == METHOD_OUTPUT)
        .map(|frame| {
            let stream = frame["params"]["stream"].as_str().unwrap().to_owned();
            let data = frame["params"]["data_b64"].as_str().unwrap();
            let bytes = BASE64.decode(data).unwrap();
            (stream, String::from_utf8(bytes).unwrap())
        })
        .collect()
}

fn exit_of(frames: &[serde_json::Value]) -> i32 {
    frames
        .last()
        .and_then(|frame| frame["result"]["exit_code"].as_i64())
        .map_or_else(
            || panic!("no result: {frames:?}"),
            |code| i32::try_from(code).unwrap(),
        )
}

/// A command runs in the task of the session that hosts it, with that session
/// in scope, so a handle naming it can refuse to be asked from inside its own
/// command. The session in scope is the handle's, not the id the dispatcher was
/// started with, which is only a name for the socket.
#[tokio::test]
async fn a_command_runs_with_its_own_session_in_scope() {
    let home = tempfile::tempdir().expect("temp dir");
    let hosted = SessionId::from("01J0000000000000000000000B");
    let dispatcher = Dispatcher::start(
        Some(SessionId::from("01J0000000000000000000000A")),
        Some(home.path().join("bin")),
        &registered(vec![Arc::new(Probe)]),
        Emitter::new(Arc::new(DiscardEvents)),
        Some(Arc::new(Scoped(hosted.clone()))),
    )
    .expect("a dispatcher starts");
    let frames = call(&dispatcher, "probe", &[], &no_call(&dispatcher)).await;
    assert_eq!(exit_of(&frames), 0, "{frames:?}");
    assert_eq!(
        outputs(&frames),
        vec![("stdout".to_owned(), hosted.to_string())],
        "{frames:?}"
    );
}

struct PatternRedactor;

impl servo_agent_plugin_sdk::Redactor for PatternRedactor {
    fn id(&self) -> &'static str {
        "test-redactor"
    }

    fn redact(&self, text: &str, _known: &[String]) -> servo_agent_plugin_sdk::Redaction {
        servo_agent_plugin_sdk::Redaction::new(
            text.replace("pattern-secret", "[redacted]"),
            usize::from(text.contains("pattern-secret")),
        )
    }
}

#[tokio::test]
async fn an_invocation_is_recorded_redacted_while_the_command_runs_its_real_arguments() {
    let fanout = Fanout::new(
        Arc::new(DiscardEvents),
        Arc::new(DiscardEvents),
        8,
        Vec::new(),
    );
    let dispatcher = Dispatcher::start(
        Some(SessionId::from("01J0000000000000000000000A")),
        None,
        &registered(vec![Arc::new(Echo)]),
        Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>),
        None,
    )
    .expect("a dispatcher starts");
    dispatcher.set_redaction(crate::plugins::RedactionBoundary::new(
        Some(Arc::new(PatternRedactor)),
        None,
    ));
    let frames = call(
        &dispatcher,
        "echo",
        &["prefix-pattern-secret-suffix"],
        &no_call(&dispatcher),
    )
    .await;
    assert_eq!(exit_of(&frames), 0);
    assert_eq!(
        outputs(&frames)[0].1,
        "prefix-pattern-secret-suffix",
        "the command sees the unredacted argument"
    );
    let invoked = fanout
        .committed()
        .into_iter()
        .find_map(|event| match event.payload {
            EventPayload::CommandInvoked { argv, .. } => Some(argv),
            _ => None,
        })
        .expect("the invocation is recorded");
    assert_eq!(invoked, vec!["prefix-[redacted]-suffix".to_owned()]);
}

/// A shim outlives the `bash` call that started it, so a command can still
/// be running when the session closes. Stopping it is what lets it record
/// its own completion: the writer goes immediately after, and a
/// `command.finished` written then would be rejected.
#[tokio::test]
async fn a_close_stops_the_commands_that_are_still_running_and_records_them() {
    let fanout = Fanout::new(
        Arc::new(DiscardEvents),
        Arc::new(DiscardEvents),
        8,
        Vec::new(),
    );
    let entered = Arc::new(Notify::new());
    let dir = tempfile::tempdir().expect("temp dir");
    let dispatcher = Arc::new(
        Dispatcher::start(
            Some(SessionId::from("01J0000000000000000000000C")),
            Some(dir.path().join("bin")),
            &registered(vec![Arc::new(Blocks(Arc::clone(&entered)))]),
            Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>),
            None,
        )
        .expect("a dispatcher starts"),
    );
    let token = no_call(&dispatcher);
    let calling = {
        let dispatcher = Arc::clone(&dispatcher);
        tokio::spawn(async move { call(&dispatcher, "blocks", &[], &token).await })
    };
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .expect("the command starts");

    tokio::time::timeout(Duration::from_secs(5), dispatcher.shutdown())
        .await
        .expect("the shutdown does not wait out its grace on a command it stopped")
        .expect("every command it stopped recorded its completion");

    let finished: Vec<_> = fanout
        .committed()
        .into_iter()
        .filter_map(|event| match event.payload {
            EventPayload::CommandFinished {
                invocation_id,
                exit_code,
                ..
            } => Some((invocation_id, exit_code)),
            _ => None,
        })
        .collect();
    assert_eq!(
        finished.len(),
        1,
        "the stopped invocation recorded exactly one completion"
    );
    assert_eq!(finished[0].1, 1, "a stopped invocation failed");

    let frames = tokio::time::timeout(Duration::from_secs(5), calling)
        .await
        .expect("the connection is answered")
        .expect("the shim task did not panic");
    assert!(
        frames.iter().any(|frame| frame["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("cancelled"))),
        "the shim is told the invocation was stopped: {frames:?}"
    );
}

/// A command that blocks its thread cannot be stopped, but it must not stop
/// the runtime supervising the session either: the deadline a close runs
/// under and the watcher that answers ctrl-c are futures on that runtime, and
/// a command parked on it would make both unreachable.
#[tokio::test]
async fn a_command_that_blocks_its_thread_leaves_the_session_runtime_running() {
    let fanout = Fanout::new(
        Arc::new(DiscardEvents),
        Arc::new(DiscardEvents),
        8,
        Vec::new(),
    );
    let dir = tempfile::tempdir().expect("temp dir");
    let dispatcher = Arc::new(
        Dispatcher::start(
            Some(SessionId::from("01J0000000000000000000000D")),
            Some(dir.path().join("bin")),
            &registered(vec![Arc::new(Sleeps::new(Duration::from_secs(1)))]),
            Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>),
            None,
        )
        .expect("a dispatcher starts"),
    );
    let token = no_call(&dispatcher);
    // Started from before the call so the measurement spans the moment the
    // command begins blocking, whichever turn it reaches that on.
    let began = Instant::now();
    let calling = {
        let dispatcher = Arc::clone(&dispatcher);
        tokio::spawn(async move { call(&dispatcher, "sleeps", &[], &token).await })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        began.elapsed() < Duration::from_millis(500),
        "a blocked command parked this runtime: {:?}",
        began.elapsed()
    );

    let frames = tokio::time::timeout(Duration::from_secs(5), calling)
        .await
        .expect("the connection is answered")
        .expect("the shim task did not panic");
    assert_eq!(exit_of(&frames), 0, "{frames:?}");
}

/// A command that ignores its cancellation is waited on for the grace period
/// and no longer: the close reports how many invocations it left without a
/// completion, and refuses the next one rather than admitting a command into
/// a session that is going away.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shutdown_that_cannot_stop_a_command_says_so_and_takes_no_more() {
    let dir = tempfile::tempdir().expect("temp dir");
    let sleeps = Arc::new(Sleeps::new(SHUTDOWN_GRACE + Duration::from_secs(1)));
    let started = sleeps.started();
    let dispatcher = Arc::new(
        Dispatcher::start(
            Some(SessionId::from("01J0000000000000000000000E")),
            Some(dir.path().join("bin")),
            &registered(vec![sleeps]),
            Emitter::new(Arc::new(DiscardEvents)),
            None,
        )
        .expect("a dispatcher starts"),
    );
    let token = no_call(&dispatcher);
    let calling = {
        let dispatcher = Arc::clone(&dispatcher);
        tokio::spawn(async move { call(&dispatcher, "sleeps", &[], &token).await })
    };
    // The place is claimed before the command is spawned, so this is the
    // invocation being in flight rather than the command being reached.
    tokio::time::timeout(Duration::from_secs(5), async {
        while dispatcher.running.unrecorded() == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the invocation is admitted");
    // And blocking, not merely admitted: the place is claimed before the
    // invocation is spawned, so a shutdown can reach a call that never ran and
    // finish without waiting at all.
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("the command is blocking its thread");
    assert!(
        !dispatcher.closed.load(Ordering::SeqCst),
        "the dispatcher is open before the shutdown begins"
    );

    let began = Instant::now();
    let closing = tokio::time::timeout(
        SHUTDOWN_GRACE + Duration::from_secs(3),
        dispatcher.shutdown(),
    )
    .await
    .expect("the close returns on its own deadline, not when the command does");
    let waited = began.elapsed();
    assert!(
        waited >= SHUTDOWN_GRACE,
        "a command that would not stop is given its grace: {waited:?}"
    );
    assert!(
        waited < SHUTDOWN_GRACE + Duration::from_secs(2),
        "and no longer than that: {waited:?}"
    );
    let error = closing.expect_err("a log cut short is reported, not passed over");
    let message = error.to_string();
    assert!(
        message.contains("1 command(s) were still running"),
        "the close says how many it left: {message}"
    );
    assert!(
        dispatcher.running.enter().is_none(),
        "a session that is closing admits nothing more"
    );
    calling.abort();
}

/// The check against a closed dispatcher and the record of what is running
/// are one decision, not two: an invocation admitted after a shutdown had
/// taken the map for empty would run on with its completion rejected.
#[tokio::test]
async fn an_invocation_admitted_before_it_is_spawned_still_holds_the_close() {
    let running = Running::new();
    // Admitted, and not spawned yet: the place is in the map with no task
    // behind it, which is the window a shutdown has to see.
    let admitted = running.enter().expect("nothing has closed yet");
    assert_eq!(running.unrecorded(), 1);

    running.stop();
    assert!(
        running.enter().is_none(),
        "nothing is admitted once the door has closed"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(50), running.quiet())
            .await
            .is_err(),
        "an invocation that was admitted is still waited for"
    );

    drop(admitted);
    tokio::time::timeout(Duration::from_secs(5), running.quiet())
        .await
        .expect("the wait ends when the last admission is let go");
}

#[tokio::test]
async fn an_invocation_gets_the_exit_code_and_both_streams() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let token = no_call(&dispatcher);
    let frames = call(&dispatcher, "echo", &["hi"], &token).await;
    assert_eq!(
        outputs(&frames),
        vec![
            ("stdout".to_owned(), "hi".to_owned()),
            ("stderr".to_owned(), "done".to_owned()),
        ]
    );
    assert_eq!(exit_of(&frames), 0);
}

/// A command whose start could not be recorded does not run: the log would
/// show a call that announced itself and never began, which is worse than a
/// refusal the caller can report.
#[tokio::test]
async fn an_unrecorded_call_is_refused_before_the_command_runs() {
    let home = tempfile::tempdir().expect("temp dir");
    let dispatcher = Dispatcher::start(
        Some(SessionId::from("01J0000000000000000000000A")),
        None,
        &registered(vec![Arc::new(Echo)]),
        Emitter::new(Arc::new(Failing)),
        None,
    )
    .expect("a dispatcher starts");
    let token = no_call(&dispatcher);
    let frames = call(&dispatcher, "echo", &["hi"], &token).await;

    assert_eq!(frames.len(), 1, "a refusal, and no output: {frames:?}");
    assert_eq!(frames[0]["error"]["code"], Refusal::Failed.code());
    let message = frames[0]["error"]["message"].as_str().unwrap();
    assert!(message.contains("could not be recorded"), "{message}");
    assert!(home.path().exists());
}

#[tokio::test]
async fn stdin_reaches_the_command() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let token = no_call(&dispatcher);
    let frames = call_with(&dispatcher, "echo", &["a"], &token, Some(b"piped")).await;
    assert_eq!(outputs(&frames)[0].1, "a piped");
}

/// The host answers `--help` from the spec, so the plugin never runs.
#[tokio::test]
async fn help_comes_from_the_spec_and_exits_zero() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let token = no_call(&dispatcher);
    let frames = call(&dispatcher, "echo", &["--help"], &token).await;
    assert_eq!(
        outputs(&frames),
        vec![("stdout".to_owned(), "echo [text]...\n".to_owned())]
    );
    assert_eq!(exit_of(&frames), 0);
    let frames = call(&dispatcher, "echo", &["-h"], &token).await;
    assert_eq!(exit_of(&frames), 0);
}

/// A command with a subcommand whose help the spec has. Its `invoke` says what it was
/// given, as `Live`'s does.
struct Verbs;

#[async_trait::async_trait]
impl Command for Verbs {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("verbs", "has a subcommand", "verbs start")
            .with_subcommand("start", "verbs start <task>")
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        use tokio::io::AsyncWriteExt as _;
        let line = format!("invoked:{}", invocation.argv.join(" "));
        io.stdout().write_all(line.as_bytes()).await.unwrap();
        Ok(0)
    }
}

#[tokio::test]
async fn help_of_a_subcommand_comes_from_the_spec_and_runs_nothing() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Verbs)]);
    let token = no_call(&dispatcher);
    for flag in ["--help", "-h"] {
        let frames = call(&dispatcher, "verbs", &["start", flag], &token).await;
        assert_eq!(exit_of(&frames), 0, "{flag}: {frames:?}");
        assert_eq!(
            outputs(&frames),
            vec![("stdout".to_owned(), "verbs start <task>\n".to_owned())],
            "{flag}"
        );
    }
    for argv in [&["stop", "--help"][..], &["start", "--", "npm", "--help"]] {
        let frames = call(&dispatcher, "verbs", argv, &token).await;
        assert_eq!(
            stdout_of(&frames),
            format!("invoked:{}", argv.join(" ")),
            "the command's own arguments"
        );
    }
}

#[tokio::test]
async fn a_wrong_token_is_refused_with_126() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let frames = call(&dispatcher, "echo", &["hi"], "not-the-token").await;
    assert_eq!(frames[0]["error"]["code"], -32001);
    assert_eq!(frames.len(), 1, "no output for a refused request");
}

/// The token is checked before the rest of the line is decoded, so a request
/// that cannot be read as an invocation is still refused as unauthorized.
#[tokio::test]
async fn an_unauthorized_request_is_refused_before_its_parameters_are_decoded() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let line = format!(
        r#"{{"jsonrpc":"2.0","id":7,"method":"{METHOD_INVOKE}","params":{{"token":"not-the-token","name":"echo","argv":"not-an-array"}}}}"#
    );
    let answer = raw(&dispatcher, &line).await;
    let frame: serde_json::Value = serde_json::from_str(answer.trim()).expect("a frame");
    assert_eq!(frame["error"]["code"], -32001, "{answer}");
    assert!(
        refusal(&answer).contains("token does not match"),
        "{answer}"
    );
}

#[tokio::test]
async fn an_unknown_command_is_refused_with_127() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let token = no_call(&dispatcher);
    let frames = call(&dispatcher, "nope", &[], &token).await;
    assert_eq!(frames[0]["error"]["code"], -32002);
}

#[tokio::test]
async fn a_plugin_error_is_refused_with_its_message() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Boom)]);
    let token = no_call(&dispatcher);
    let frames = call(&dispatcher, "boom", &[], &token).await;
    assert_eq!(frames[0]["error"]["code"], -32003);
    assert_eq!(frames[0]["error"]["message"], "it broke");
}

/// A plugin that panics fails its own invocation: the session keeps its
/// socket and answers the next shim.
#[tokio::test]
async fn a_panicking_command_does_not_take_the_socket_with_it() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Panics), Arc::new(Echo)]);
    let token = no_call(&dispatcher);
    let frames = call(&dispatcher, "panics", &[], &token).await;
    assert_eq!(frames[0]["error"]["code"], -32003);
    assert_eq!(frames[0]["error"]["message"], "the command panicked");
    let frames = call(&dispatcher, "echo", &["still here"], &token).await;
    assert_eq!(exit_of(&frames), 0);
}

/// A command that never returns is still a command: stopping it needs a
/// reason, and a shim that disconnected is one — nothing will read the answer.
#[tokio::test]
async fn a_command_whose_shim_disconnects_is_stopped() {
    let started = Arc::new(Notify::new());
    let stopped = Arc::new(AtomicBool::new(false));
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Hangs(
        Arc::clone(&started),
        Arc::clone(&stopped),
    ))]);
    let mut params = InvokeParams::new(no_call(&dispatcher), "hangs");
    params.cwd = "/tmp".to_owned();
    let request = Request {
        jsonrpc: VERSION.to_owned(),
        id: 7,
        method: METHOD_INVOKE.to_owned(),
        params,
    };
    let mut line = serde_json::to_string(&request).unwrap();
    line.push('\n');
    let mut stream = UnixStream::connect(dispatcher.socket()).await.unwrap();
    stream.write_all(line.as_bytes()).await.unwrap();
    started.notified().await;
    assert!(!stopped.load(Ordering::SeqCst), "the command is running");
    drop(stream);
    tokio::time::timeout(COMMAND_CANCEL_GRACE + Duration::from_secs(1), async {
        while !stopped.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the command was left running after its shim went away");
}

/// The commands a test's events say finished, by exit code.
fn finished_codes(fanout: &Fanout) -> Vec<i32> {
    fanout
        .committed()
        .into_iter()
        .filter_map(|event| match event.payload {
            EventPayload::CommandFinished { exit_code, .. } => Some(exit_code),
            _ => None,
        })
        .collect()
}

/// A dispatcher whose events a test can read back.
fn recorded(commands: Vec<Arc<dyn Command>>) -> (Arc<Fanout>, Arc<Dispatcher>) {
    let fanout = Fanout::new(
        Arc::new(DiscardEvents),
        Arc::new(DiscardEvents),
        8,
        Vec::new(),
    );
    let dispatcher = Dispatcher::start(
        Some(SessionId::from("01J0000000000000000000000A")),
        None,
        &registered(commands),
        Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>),
        None,
    )
    .expect("a dispatcher starts");
    (fanout, Arc::new(dispatcher))
}

/// An interrupted call stops the command it invoked even while the shim is
/// still connected: a shim that ignores SIGINT, or one in the background,
/// never hangs up, and a child turn the command waits on would outlive the
/// interrupt.
#[tokio::test]
async fn a_command_whose_call_is_interrupted_is_stopped_while_its_shim_stays_connected() {
    let started = Arc::new(Notify::new());
    let stopped = Arc::new(AtomicBool::new(false));
    let (fanout, dispatcher) = recorded(vec![Arc::new(Hangs(
        Arc::clone(&started),
        Arc::clone(&stopped),
    ))]);
    let cancel = CancellationToken::new();
    let _scope = CallScope::for_owner(&dispatcher, &CallId::from("call_1"), &cancel);
    let token = call_token(&_scope);
    // `call` keeps its end of the connection open until the answer is read,
    // so the shim never hangs up here.
    let calling = {
        let dispatcher = Arc::clone(&dispatcher);
        tokio::spawn(async move { call(&dispatcher, "hangs", &[], &token).await })
    };
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("the command starts");

    cancel.cancel();

    let frames = tokio::time::timeout(Duration::from_secs(5), calling)
        .await
        .expect("the interrupted call stops the command and answers the shim")
        .expect("the shim task did not panic");
    assert!(stopped.load(Ordering::SeqCst), "the command was dropped");
    assert_eq!(
        frames.len(),
        1,
        "the shim gets one answer and nothing after it: {frames:?}"
    );
    assert_eq!(
        frames[0]["error"]["message"], "the call was interrupted",
        "the shim is told why it was stopped: {frames:?}"
    );
    assert_eq!(
        finished_codes(&fanout),
        vec![1],
        "the stopped invocation recorded one failed completion"
    );
}

/// Runs until it is released, having first said it started.
struct Gated {
    started: Arc<Notify>,
    release: Arc<Notify>,
}

#[async_trait::async_trait]
impl Command for Gated {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("gated", "runs until it is released", "gated")
    }

    async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> Result<i32> {
        self.started.notify_one();
        self.release.notified().await;
        Ok(0)
    }
}

/// An invocation from outside any call has no call to be interrupted by: the
/// token of a call that ended before it arrived does not stop it.
#[tokio::test]
async fn an_invocation_outside_any_call_runs_to_its_end_whatever_is_cancelled() {
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (fanout, dispatcher) = recorded(vec![Arc::new(Gated {
        started: Arc::clone(&started),
        release: Arc::clone(&release),
    })]);
    let cancel = CancellationToken::new();
    drop(CallScope::for_owner(
        &dispatcher,
        &CallId::from("call_1"),
        &cancel,
    ));
    let token = no_call(&dispatcher);
    let calling = {
        let dispatcher = Arc::clone(&dispatcher);
        tokio::spawn(async move { call(&dispatcher, "gated", &[], &token).await })
    };
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("the command starts");

    cancel.cancel();
    // Room for a dispatcher that wrongly watched the token to act on it
    // before the command is let go.
    tokio::time::sleep(Duration::from_millis(50)).await;
    release.notify_one();

    let frames = tokio::time::timeout(Duration::from_secs(5), calling)
        .await
        .expect("the command answers once released")
        .expect("the shim task did not panic");
    assert_eq!(exit_of(&frames), 0, "the command ran to its own end");
    assert_eq!(finished_codes(&fanout), vec![0]);
}

/// A call interrupted after its command already answered changes nothing: the
/// invocation is over, and its record keeps the code it ended with.
#[tokio::test]
async fn a_call_interrupted_after_its_command_finished_keeps_the_commands_exit_code() {
    let (fanout, dispatcher) = recorded(vec![Arc::new(Echo)]);
    let cancel = CancellationToken::new();
    let _scope = CallScope::for_owner(&dispatcher, &CallId::from("call_1"), &cancel);
    let frames = call(&dispatcher, "echo", &["hi"], &call_token(&_scope)).await;
    assert_eq!(exit_of(&frames), 0);

    cancel.cancel();
    // Room for anything still watching the token to act on it.
    tokio::time::sleep(Duration::from_millis(50)).await;

    assert_eq!(
        finished_codes(&fanout),
        vec![0],
        "the one completion recorded is the command's own"
    );
}

/// A command left running past its call belongs to the turn it was invoked in:
/// a later call's interrupt is not its interrupt, even though that call is the
/// one in progress when it arrives.
#[tokio::test]
async fn a_command_that_outlives_its_call_survives_a_later_calls_interrupt() {
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (fanout, dispatcher) = recorded(vec![Arc::new(Gated {
        started: Arc::clone(&started),
        release: Arc::clone(&release),
    })]);
    let first = CallScope::for_owner(
        &dispatcher,
        &CallId::from("call_1"),
        &CancellationToken::new(),
    );
    let token = call_token(&first);
    let calling = {
        let dispatcher = Arc::clone(&dispatcher);
        tokio::spawn(async move { call(&dispatcher, "gated", &[], &token).await })
    };
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("the command starts");
    drop(first);
    let later = CancellationToken::new();
    let _second = CallScope::for_owner(&dispatcher, &CallId::from("call_2"), &later);

    later.cancel();
    // Room for a dispatcher that wrongly read the token of the call in progress
    // to act on it before the command is let go.
    tokio::time::sleep(Duration::from_millis(50)).await;
    release.notify_one();

    let frames = tokio::time::timeout(Duration::from_secs(5), calling)
        .await
        .expect("the command answers once released")
        .expect("the shim task did not panic");
    assert_eq!(exit_of(&frames), 0, "the command ran to its own end");
    assert_eq!(finished_codes(&fanout), vec![0]);
}

/// The turn that invoked a command is still the one that stops it after the
/// call has ended, whichever call is in progress by then.
#[tokio::test]
async fn a_command_that_outlives_its_call_is_stopped_by_that_calls_interrupt() {
    let started = Arc::new(Notify::new());
    let stopped = Arc::new(AtomicBool::new(false));
    let (fanout, dispatcher) = recorded(vec![Arc::new(Hangs(
        Arc::clone(&started),
        Arc::clone(&stopped),
    ))]);
    let own = CancellationToken::new();
    let first = CallScope::for_owner(&dispatcher, &CallId::from("call_1"), &own);
    let token = call_token(&first);
    let calling = {
        let dispatcher = Arc::clone(&dispatcher);
        tokio::spawn(async move { call(&dispatcher, "hangs", &[], &token).await })
    };
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("the command starts");
    drop(first);
    let _second = CallScope::for_owner(
        &dispatcher,
        &CallId::from("call_2"),
        &CancellationToken::new(),
    );

    own.cancel();

    let frames = tokio::time::timeout(Duration::from_secs(5), calling)
        .await
        .expect("the interrupt of the call that invoked it stops the command")
        .expect("the shim task did not panic");
    assert!(stopped.load(Ordering::SeqCst), "the command was dropped");
    assert_eq!(
        frames.len(),
        1,
        "the shim gets one answer and nothing after it: {frames:?}"
    );
    assert_eq!(frames[0]["error"]["message"], "the call was interrupted");
    assert_eq!(finished_codes(&fanout), vec![1]);
}

/// A command that honours its cancellation token gets to stop its own work
/// before the host gives up on it, and its exit is still recorded as failed.
struct Cooperates {
    started: Arc<Notify>,
    stopped: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl Command for Cooperates {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("cooperates", "stops when told", "cooperates")
    }

    async fn invoke(&self, invocation: Invocation, _io: CommandIo) -> Result<i32> {
        self.started.notify_one();
        invocation.cancel.cancelled().await;
        self.stopped.store(true, Ordering::SeqCst);
        Ok(7)
    }
}

#[tokio::test]
async fn a_cancelled_call_signals_the_command_before_aborting_it() {
    let started = Arc::new(Notify::new());
    let stopped = Arc::new(AtomicBool::new(false));
    let (fanout, dispatcher) = recorded(vec![Arc::new(Cooperates {
        started: Arc::clone(&started),
        stopped: Arc::clone(&stopped),
    })]);
    let cancel = CancellationToken::new();
    let _scope = CallScope::for_owner(&dispatcher, &CallId::from("call_1"), &cancel);
    let token = call_token(&_scope);
    let calling = {
        let dispatcher = Arc::clone(&dispatcher);
        tokio::spawn(async move { call(&dispatcher, "cooperates", &[], &token).await })
    };
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("the command starts");
    let began = Instant::now();
    cancel.cancel();
    let frames = tokio::time::timeout(Duration::from_secs(5), calling)
        .await
        .expect("the command is stopped")
        .expect("the shim task did not panic");
    assert!(stopped.load(Ordering::SeqCst), "the command saw its token");
    assert!(
        began.elapsed() < COMMAND_CANCEL_GRACE,
        "the command stopped cooperatively without waiting out the grace"
    );
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["error"]["message"], "the call was interrupted");
    assert_eq!(
        finished_codes(&fanout),
        vec![1],
        "the interrupted command records failure even if it returned its own code"
    );
}

#[tokio::test]
async fn closing_signals_running_commands_before_aborting_them() {
    let started = Arc::new(Notify::new());
    let stopped = Arc::new(AtomicBool::new(false));
    let fanout = Fanout::new(
        Arc::new(DiscardEvents),
        Arc::new(DiscardEvents),
        8,
        Vec::new(),
    );
    let dispatcher = Arc::new(
        Dispatcher::start(
            Some(SessionId::from("01J0000000000000000000000F")),
            None,
            &registered(vec![Arc::new(Cooperates {
                started: Arc::clone(&started),
                stopped: Arc::clone(&stopped),
            })]),
            Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>),
            None,
        )
        .expect("a dispatcher starts"),
    );
    let token = no_call(&dispatcher);
    let calling = {
        let dispatcher = Arc::clone(&dispatcher);
        tokio::spawn(async move { call(&dispatcher, "cooperates", &[], &token).await })
    };
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("the command starts");
    let began = Instant::now();
    tokio::time::timeout(Duration::from_secs(5), dispatcher.shutdown())
        .await
        .expect("a close does not wait for a cooperative command")
        .expect("the cooperative command recorded its completion");
    assert!(stopped.load(Ordering::SeqCst), "the command saw its token");
    assert!(began.elapsed() < SHUTDOWN_GRACE);
    assert_eq!(finished_codes(&fanout), vec![1]);
    let frames = tokio::time::timeout(Duration::from_secs(5), calling)
        .await
        .expect("the connection is answered")
        .expect("the shim task did not panic");
    assert!(
        frames
            .iter()
            .any(|frame| frame["error"]["message"] == "the invocation was cancelled"),
        "{frames:?}"
    );
}

/// A call interrupted before its command reached the dispatcher leaves the
/// command nothing to run for: it is stopped as it starts, not left until the
/// next interrupt that will never come.
#[tokio::test]
async fn a_command_invoked_by_an_already_interrupted_call_is_stopped_at_once() {
    let started = Arc::new(Notify::new());
    let stopped = Arc::new(AtomicBool::new(false));
    let (fanout, dispatcher) = recorded(vec![Arc::new(Hangs(
        Arc::clone(&started),
        Arc::clone(&stopped),
    ))]);
    let cancel = CancellationToken::new();
    cancel.cancel();
    let _scope = CallScope::for_owner(&dispatcher, &CallId::from("call_1"), &cancel);

    let frames = tokio::time::timeout(
        Duration::from_secs(5),
        call(&dispatcher, "hangs", &[], &call_token(&_scope)),
    )
    .await
    .expect("a command whose call is already interrupted does not run on");

    assert_eq!(
        frames.len(),
        1,
        "the shim gets one answer and nothing after it: {frames:?}"
    );
    assert_eq!(frames[0]["error"]["message"], "the call was interrupted");
    assert_eq!(finished_codes(&fanout), vec![1]);
    assert!(
        tokio::time::timeout(Duration::from_millis(50), started.notified())
            .await
            .is_err(),
        "the already interrupted command was never started"
    );
}

/// Anything the shim could get wrong comes back as one refusal naming its id,
/// so the client reports a protocol problem instead of hanging on a read.
#[tokio::test]
async fn a_request_that_is_not_an_invocation_is_refused_as_malformed() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let stream = UnixStream::connect(dispatcher.socket()).await.unwrap();
    let (mut read, mut write) = stream.into_split();
    let mut line = serde_json::json!({
        "jsonrpc": VERSION,
        "id": 4,
        "method": "command.list",
        "params": {},
    })
    .to_string();
    line.push('\n');
    write.write_all(line.as_bytes()).await.unwrap();
    let mut text = String::new();
    read.read_to_string(&mut text).await.unwrap();
    let answer: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(answer["id"], 4);
    assert_eq!(answer["error"]["code"], -32600);
}

/// A connection that sends nothing gets nothing, and does not wedge the
/// listener.
#[tokio::test]
async fn an_empty_connection_is_closed_without_a_frame() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let stream = UnixStream::connect(dispatcher.socket()).await.unwrap();
    let (mut read, write) = stream.into_split();
    drop(write);
    let mut text = String::new();
    read.read_to_string(&mut text).await.unwrap();
    assert!(text.is_empty(), "{text}");
}

/// A client that connects and says nothing holds a connection only until the
/// first-line timeout: it does not keep a task waiting forever.
#[tokio::test(start_paused = true)]
async fn a_connection_that_sends_nothing_is_closed_after_the_timeout() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let stream = UnixStream::connect(dispatcher.socket()).await.unwrap();
    let (mut read, write) = stream.into_split();
    let mut text = String::new();
    tokio::time::timeout(
        FIRST_LINE_TIMEOUT + Duration::from_secs(1),
        read.read_to_string(&mut text),
    )
    .await
    .expect("the connection closes after the first-line timeout")
    .expect("read");
    assert!(text.is_empty(), "{text}");
    drop(write);
}

/// A shutdown stops a connection still waiting for its request line too:
/// closing the session must not leave a shim task behind for the timeout.
#[tokio::test]
async fn a_shutdown_aborts_a_connection_waiting_on_a_request_line() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let stream = UnixStream::connect(dispatcher.socket()).await.unwrap();
    let (mut read, _write) = stream.into_split();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let tracked = dispatcher
                .connections
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .tasks
                .len();
            if tracked > 0 {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the dispatcher accepts the connection");

    tokio::time::timeout(Duration::from_secs(2), dispatcher.shutdown())
        .await
        .expect("the shutdown does not wait out the first-line timeout")
        .expect("the dispatcher shuts down");
    let mut text = String::new();
    tokio::time::timeout(Duration::from_secs(1), read.read_to_string(&mut text))
        .await
        .expect("the connection is closed with the dispatcher")
        .expect("read");
    assert!(text.is_empty(), "{text}");
}

/// A client that opens more connections than the dispatcher serves cannot shut
/// the others out: the one that has said nothing longest is closed to make room.
#[tokio::test]
async fn an_idle_connection_gives_way_to_one_over_the_cap() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let mut idle = Vec::with_capacity(MAX_CONNECTIONS);
    for _ in 0..MAX_CONNECTIONS {
        idle.push(
            UnixStream::connect(dispatcher.socket())
                .await
                .expect("the socket is listening"),
        );
    }
    // Let the listener accept every connection before asking for one more.
    tokio::time::sleep(Duration::from_millis(100)).await;

    let line = request_line(invoke_params("echo", &no_call(&dispatcher)));
    let text = tokio::time::timeout(Duration::from_secs(2), raw(&dispatcher, line.trim()))
        .await
        .expect("the connection over the cap is answered");
    assert!(!text.is_empty(), "the dispatcher answered");

    let mut left = String::new();
    let mut first = idle.remove(0);
    tokio::time::timeout(Duration::from_secs(1), first.read_to_string(&mut left))
        .await
        .expect("the oldest idle connection is closed")
        .expect("read");
    assert!(left.is_empty(), "{left}");
}

/// A child is built inside a command, so the runtime that is ambient while it
/// is built is the invocation's: four workers a command that blocks its thread
/// can hold. The socket has to be read by the runtime the session handed over
/// instead, so a dispatcher built while that other runtime is stalled is still
/// answered.
#[test]
fn a_dispatcher_is_read_by_the_runtime_it_was_given() {
    // Never driven once the build returns: a task spawned here makes no
    // progress, which is the blocked invocation runtime.
    let stalled = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    let session = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a runtime");
    let dispatcher = stalled
        .block_on(async {
            Dispatcher::start_on(
                Some(session.handle().clone()),
                None,
                None,
                &registered(vec![Arc::new(Echo)]),
                Emitter::new(Arc::new(DiscardEvents)),
                None,
            )
        })
        .expect("a dispatcher starts");

    let answered = session.block_on(async {
        let stream = UnixStream::connect(dispatcher.socket()).await.unwrap();
        let (mut read, mut write) = stream.into_split();
        let mut line = serde_json::json!({
            "jsonrpc": VERSION,
            "id": 4,
            "method": "command.list",
            "params": {},
        })
        .to_string();
        line.push('\n');
        write.write_all(line.as_bytes()).await.unwrap();
        let mut text = String::new();
        tokio::time::timeout(Duration::from_secs(10), read.read_to_string(&mut text))
            .await
            .expect("the socket is served")
            .unwrap();
        text
    });
    assert!(answered.contains("-32600"), "{answered}");
}

#[tokio::test]
async fn the_socket_is_owner_only_and_named_for_the_session() {
    let (home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let mode = std::fs::metadata(dispatcher.socket())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    assert!(dispatcher.socket().to_str().unwrap().ends_with(".sock"));
    let bin_mode = std::fs::metadata(dispatcher.bin().unwrap())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(bin_mode, 0o700);
    assert!(home.path().exists());
}

/// A start that fails after the bind leaves no socket behind. The dispatcher
/// is never constructed, so nothing else would unlink it, and the next start
/// would find a socket the session does not serve.
#[tokio::test]
async fn a_start_that_cannot_install_its_shims_leaves_no_socket() {
    let home = tempfile::tempdir().expect("temp dir");
    let blocker = home.path().join("not-a-directory");
    std::fs::write(&blocker, b"").unwrap();
    let socket = home.path().join("session.sock");
    let started = Dispatcher::start_at(
        socket.clone(),
        Some(SessionId::from("01J0000000000000000000000A")),
        Some(blocker.join("bin")),
        &registered(vec![Arc::new(Echo)]),
        Emitter::new(Arc::new(DiscardEvents)),
        None,
    );
    assert!(
        started.is_err(),
        "a bin directory under a file cannot be made"
    );
    assert!(!socket.exists(), "{}", socket.display());
}

/// `/tmp` is where any user can answer for this one: a directory named for
/// this session's uid that another user can write to is refused before
/// anything is bound inside it.
#[tokio::test]
async fn a_runtime_directory_anyone_can_write_to_is_refused() {
    let home = tempfile::tempdir().expect("temp dir");
    let shared = home.path().join("servo-shared");
    std::fs::create_dir(&shared).unwrap();
    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o777)).unwrap();
    let socket = shared.join("session.sock");
    let started = Dispatcher::start_at(
        socket.clone(),
        None,
        None,
        &registered(vec![Arc::new(Echo)]),
        Emitter::new(Arc::new(DiscardEvents)),
        None,
    );
    let error = started.expect_err("a shared directory is refused");
    assert!(error.to_string().contains("not private"), "{error}");
    assert!(!socket.exists(), "nothing was bound in it");

    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o700)).unwrap();
    let ours = Dispatcher::start_at(
        socket.clone(),
        None,
        None,
        &registered(vec![Arc::new(Echo)]),
        Emitter::new(Arc::new(DiscardEvents)),
        None,
    );
    assert!(ours.is_ok(), "the same directory, private, is used");
}

/// A command already waiting for room is woken and failed when the
/// connection closes under it, rather than waiting for a reader that is gone.
#[tokio::test]
async fn closing_the_connection_wakes_a_command_waiting_for_room() {
    let (frames, _queued) = mpsc::unbounded_channel();
    let output = Arc::new(Output::new());
    let channel = Channel {
        frames,
        output: Arc::clone(&output),
        stream: Stream::Stdout,
    };
    let bytes = vec![b'x'; OUTPUT_BUFFER * 2];
    let channel = tokio::spawn(async move {
        let mut channel = channel;
        channel.write_all(&bytes).await
    });

    // Nothing drains the queue, so the second half of the write is parked on
    // room that will never come back.
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    while output.lock().queued < OUTPUT_BUFFER {
        assert!(Instant::now() < deadline, "the queue never filled");
        tokio::task::yield_now().await;
    }
    assert!(!channel.is_finished(), "the write waited for room");

    output.close();
    let error = tokio::time::timeout(std::time::Duration::from_secs(10), channel)
        .await
        .expect("the write is woken")
        .expect("the write task finishes")
        .expect_err("a closed connection has nowhere to write");
    assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
}

/// A shim naming another protocol version, or none, is not speaking this
/// socket's protocol. The field defaults to `2.0` for a reader that already
/// trusts its peer; here the default would run a command under a contract the
/// shim never agreed to.
#[test]
fn a_request_for_another_protocol_version_is_refused() {
    let params = r#""params":{"token":"t","name":"hello","argv":[]}"#;
    for line in [
        format!(r#"{{"jsonrpc":"1.0","id":7,"method":"command.invoke",{params}}}"#),
        format!(r#"{{"id":7,"method":"command.invoke",{params}}}"#),
        format!(r#"{{"jsonrpc":2.0,"id":7,"method":"command.invoke",{params}}}"#),
    ] {
        match parse(&line) {
            Parsed::Malformed(id, reason) => {
                assert_eq!(id, 7, "{line}");
                assert!(reason.contains("JSON-RPC"), "{reason}");
            }
            other => panic!("{line} parsed as {}", matches!(other, Parsed::Request(..))),
        }
    }
}

/// The version this socket does speak is answered, so the check above is not
/// passing everything.
#[test]
fn a_request_for_this_protocol_version_is_answered() {
    let line = format!(
        r#"{{"jsonrpc":"{VERSION}","id":7,"method":"command.invoke","params":{{"token":"t","name":"hello","argv":[]}}}}"#
    );
    assert!(matches!(parse(&line), Parsed::Request(7, _)));
}

/// A command that writes its output a byte at a time is bounded by the frame
/// count, not by the byte budget: the bytes are not what makes the queue
/// expensive, the notifications the reader has to parse are.
#[tokio::test]
async fn one_byte_writes_are_bounded_by_the_frame_count() {
    let (frames, queued) = mpsc::unbounded_channel();
    let output = Arc::new(Output::new());
    let channel = Channel {
        frames,
        output: Arc::clone(&output),
        stream: Stream::Stdout,
    };
    let writer = tokio::spawn(async move {
        let mut channel = channel;
        for _ in 0..OUTPUT_FRAMES * 2 {
            channel.write_all(b"x").await?;
        }
        Ok::<(), io::Error>(())
    });

    // Nothing drains the queue, so the writer parks once it has queued as many
    // notifications as the count allows, with the byte budget nowhere near full.
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    while output.lock().frames < OUTPUT_FRAMES {
        assert!(Instant::now() < deadline, "the queue never filled");
        tokio::task::yield_now().await;
    }
    assert!(!writer.is_finished(), "the write waited for room");
    assert!(
        output.lock().queued < OUTPUT_BUFFER,
        "the frame count stopped it, not the byte budget"
    );
    assert_eq!(queued.len(), OUTPUT_FRAMES);

    output.close();
    let error = tokio::time::timeout(std::time::Duration::from_secs(10), writer)
        .await
        .expect("the write is woken")
        .expect("the write task finishes")
        .expect_err("a closed connection has nowhere to write");
    assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
}

/// A command whose shim goes away while the queue is full is failed rather
/// than parked: nothing will ever give its room back.
#[tokio::test]
async fn a_command_whose_shim_is_gone_is_failed_instead_of_waiting() {
    let (ours, theirs) = UnixStream::pair().expect("a socket pair");
    let (_read, write) = ours.into_split();
    // The shim exits before it reads anything.
    drop(theirs);
    let (frames, queued) = mpsc::unbounded_channel();
    let output = Arc::new(Output::new());
    let writer = tokio::spawn(write_frames(queued, write, Arc::clone(&output)));
    let channel = Channel {
        frames,
        output: Arc::clone(&output),
        stream: Stream::Stdout,
    };
    let bytes = vec![b'x'; OUTPUT_BUFFER * 2];
    let mut channel = channel;
    let write = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        channel.write_all(&bytes),
    )
    .await
    .expect("the write is failed, not left waiting");
    let error = write.expect_err("there is nowhere for the output to go");
    assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    assert!(output.lock().closed, "the connection is marked closed");
    writer.await.expect("the writer finishes");
}

#[tokio::test]
async fn every_command_gets_a_shim_that_points_at_servo() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo), Arc::new(Boom)]);
    let exe = std::env::current_exe().unwrap();
    for name in ["echo", "boom"] {
        let link = dispatcher.bin().unwrap().join(name);
        assert_eq!(std::fs::read_link(&link).unwrap(), exe, "{name}");
    }
    let env = dispatcher.shell_env();
    let path = env
        .iter()
        .find(|(key, _)| key == "PATH")
        .map(|(_, value)| value.clone())
        .unwrap();
    assert!(path.starts_with(&dispatcher.bin().unwrap().display().to_string()));
    assert!(env.iter().any(|(key, _)| key == "SERVO_SOCKET"));
    assert!(env.iter().any(|(key, _)| key == "SERVO_TOKEN"));
    assert!(env.iter().any(|(key, _)| key == "SERVO_SESSION_ID"));
}

/// One directory in the parent's `PATH` whose name is not UTF-8 must not cost the
/// session the directories around it: `sh` and `git` live in those.
#[test]
fn a_path_with_a_non_utf8_entry_keeps_the_others() {
    use std::os::unix::ffi::OsStrExt as _;

    let inherited = OsStr::from_bytes(b"/usr/bin:/n\xfft/bin:/bin");
    let path = path_with(Path::new("/run/bin"), Some(inherited));
    assert!(path.starts_with("/run/bin:/usr/bin:"), "{path}");
    assert!(path.ends_with(":/bin"), "{path}");
}

/// A parent with no `PATH` still has interpreters on this machine, and the
/// session's shell starts `bash` by name. A path of only the shim directory
/// would make every `bash` call fail at the exec.
#[test]
fn a_session_without_a_parent_path_still_finds_its_interpreter() {
    assert_eq!(
        path_with(Path::new("/run/bin"), None),
        "/run/bin:/usr/bin:/bin"
    );
    assert_eq!(
        path_with(Path::new("/run/bin"), Some(OsStr::new(""))),
        "/run/bin:/usr/bin:/bin"
    );
}

/// A session that ends takes its socket with it, so a stale `SERVO_SOCKET`
/// names a path that is not there rather than a socket someone else owns.
#[tokio::test]
async fn dropping_the_dispatcher_unlinks_the_socket() {
    let socket = {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
        let socket = dispatcher.socket().to_path_buf();
        assert!(socket.exists());
        socket
    };
    assert!(!socket.exists(), "{}", socket.display());
}

/// Never returns, and says so when its future is dropped.
struct Hangs(Arc<Notify>, Arc<AtomicBool>);

struct Stopped(Arc<AtomicBool>);

impl Drop for Stopped {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[async_trait::async_trait]
impl Command for Hangs {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("hangs", "never returns", "hangs")
    }

    async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> Result<i32> {
        let _stopped = Stopped(Arc::clone(&self.1));
        self.0.notify_one();
        std::future::pending::<()>().await;
        Ok(0)
    }
}

/// The counter the dispatcher's own tests share: a plugin that records how
/// many times it ran, so a spec change cannot quietly run it twice.
static RUNS: AtomicUsize = AtomicUsize::new(0);

struct Counts;

#[async_trait::async_trait]
impl Command for Counts {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("counts", "counts runs", "counts")
    }

    async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> Result<i32> {
        RUNS.fetch_add(1, Ordering::SeqCst);
        Ok(0)
    }
}

/// What a command's `help` does when the host asks it.
enum Helps {
    /// Writes its run-time help to stdout and exits 0.
    Writes,
    /// Writes to stderr and exits with the given code.
    Exits(i32),
    /// Fails, as a server that cannot be reached would.
    Fails,
    /// Panics.
    Panics,
    /// Asks the session it runs in and writes whether that session was in scope.
    AsksSession,
    /// Answers `Ok(None)` outright, leaving the help to the spec.
    Declines,
}

/// A command whose `help` is answered at run time. Its `invoke` says what it
/// was given, so a call that reached it is told apart from one that did not.
struct Live(Helps);

#[async_trait::async_trait]
impl Command for Live {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("live", "help known at run time", "live <tool> [args]")
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        use tokio::io::AsyncWriteExt as _;
        let line = format!("invoked:{}", invocation.argv.join(" "));
        io.stdout().write_all(line.as_bytes()).await.unwrap();
        Ok(0)
    }

    async fn help(&self, invocation: Invocation, mut io: CommandIo) -> Result<Option<i32>> {
        use tokio::io::AsyncWriteExt as _;
        match self.0 {
            Helps::Writes => {
                io.stdout()
                    .write_all(b"tools: search, fetch\n")
                    .await
                    .unwrap();
                Ok(Some(0))
            }
            Helps::Exits(code) => {
                io.stderr()
                    .write_all(b"the server is down\n")
                    .await
                    .unwrap();
                Ok(Some(code))
            }
            Helps::Fails => Err(servo_agent_plugin_sdk::Error::Other(
                "the server could not be reached".to_owned(),
            )),
            Helps::Panics => panic!("a help that crashes is the plugin's bug"),
            Helps::AsksSession => {
                assert!(invocation.session.is_some(), "a session hosts it");
                io.stdout().write_all(in_scope().as_bytes()).await.unwrap();
                Ok(Some(0))
            }
            Helps::Declines => Ok(None),
        }
    }
}

/// A command that writes faster than its shim reads waits for room instead of
/// queuing without bound: one command whose reader stopped must not take the
/// session's memory with it.
#[tokio::test]
async fn a_command_waits_for_room_when_its_output_is_not_read() {
    let (ours, theirs) = UnixStream::pair().expect("a socket pair");
    let (_read, write) = ours.into_split();
    let (frames, queued) = mpsc::unbounded_channel();
    let output = Arc::new(Output::new());
    let writer = tokio::spawn(write_frames(queued, write, Arc::clone(&output)));
    let channel = Channel {
        frames,
        output: Arc::clone(&output),
        stream: Stream::Stdout,
    };
    let bytes = vec![b'x'; OUTPUT_BUFFER * 2];
    let expected = bytes.len();
    let write = tokio::spawn(async move {
        let mut channel = channel;
        channel.write_all(&bytes).await.map(|()| expected)
    });

    // Nothing is reading `theirs`, so the queue fills and stops there.
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    while output.lock().queued < OUTPUT_BUFFER {
        assert!(Instant::now() < deadline, "the queue never filled");
        tokio::task::yield_now().await;
    }
    assert!(
        !write.is_finished(),
        "a command with more to write waits for room"
    );

    let read = tokio::spawn(async move {
        let mut theirs = theirs;
        let mut buf = vec![0u8; 64 * 1024];
        let mut total = 0;
        loop {
            match theirs.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(bytes) => total += bytes,
            }
        }
        total
    });
    let written = write.await.expect("the write finishes");
    assert_eq!(written.expect("every byte is written"), expected);
    writer.await.expect("the writer finishes");
    // Base64 and the frame around it make the wire longer than the output.
    assert!(read.await.expect("the reader finishes") >= OUTPUT_BUFFER * 2);
}

#[tokio::test]
async fn help_does_not_run_the_command() {
    RUNS.store(0, Ordering::SeqCst);
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Counts)]);
    let token = no_call(&dispatcher);
    let _ = call(&dispatcher, "counts", &["--help"], &token).await;
    assert_eq!(RUNS.load(Ordering::SeqCst), 0);
    let _ = call(&dispatcher, "counts", &[], &token).await;
    assert_eq!(RUNS.load(Ordering::SeqCst), 1);
}

/// A call in flight is what a shutdown can name, and dropping it is what says
/// no call is running any more.
#[tokio::test]
async fn a_call_in_flight_is_what_a_shutdown_can_name() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let dispatcher = Arc::new(dispatcher);
    let scope = CallScope::for_owner(
        &dispatcher,
        &CallId::from("call_1"),
        &CancellationToken::new(),
    );
    assert!(
        format!("{scope:?}").contains("call_1"),
        "a call that is running says which one: {scope:?}"
    );
    assert!(
        format!("{dispatcher:?}").contains("01J0000000000000000000000A"),
        "and the session can say where its commands arrive: {dispatcher:?}"
    );
    drop(scope);
    assert!(
        dispatcher.running_call(&CallId::from("call_1")).is_none(),
        "dropping the scope is what says the call is over"
    );
}

/// A dispatcher says where its commands arrive, which ones it hosts, and which
/// of those names it takes from something a person already has on `PATH`.
#[tokio::test]
async fn a_dispatcher_says_where_it_listens_and_what_it_hosts() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    assert_eq!(
        dispatcher
            .socket()
            .extension()
            .and_then(std::ffi::OsStr::to_str),
        Some("sock"),
        "the shims connect to a socket named per session"
    );
    assert_eq!(no_call(&dispatcher).len(), 64, "a 256-bit token, as hex");
    assert_eq!(dispatcher.commands(), ["echo".to_owned()]);
    let bin = dispatcher.bin().expect("a session with shims");
    assert_eq!(
        bin.read_dir().expect("read the shims").count(),
        1,
        "one symlink per hosted command"
    );

    // `echo` is a name this machine already answers to, so replacing it inside
    // the session is worth saying out loud.
    let warnings = dispatcher.warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].message.contains("echo"), "{warnings:?}");
    assert!(warnings[0].message.contains("shadows"), "{warnings:?}");
    assert!(!warnings[0].hint.is_empty());

    let env = dispatcher.shell_env();
    let path = env
        .iter()
        .find(|(key, _)| key == "PATH")
        .map(|(_, value)| value.as_str())
        .expect("the shell is told where the shims are");
    assert!(path.starts_with(bin.to_str().expect("utf-8")), "{path}");
    assert!(
        env.iter().any(|(key, _)| key == "SERVO_TOKEN"),
        "and how to be believed: {env:?}"
    );
}

/// A line this socket cannot read as a request is answered with nothing at
/// all: the shim is not speaking the protocol and nothing it gets back would
/// be understood either.
#[tokio::test]
async fn a_line_that_is_not_a_request_is_answered_with_nothing() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    assert!(
        raw(&dispatcher, "not json at all").await.is_empty(),
        "nothing to answer, so nothing is sent"
    );
    assert!(
        raw(
            &dispatcher,
            r#"{"jsonrpc":"2.0","method":"command.invoke"}"#
        )
        .await
        .is_empty(),
        "a request with no id cannot be answered either"
    );
}

/// A request that names another protocol, another method, or params that are
/// not a `command.invoke` is refused with the reason, so the shim's own
/// version of the contract is what gets fixed.
#[tokio::test]
async fn a_request_that_is_not_this_protocol_is_refused_with_the_reason() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let params = invoke_params("echo", &no_call(&dispatcher));
    let body = request_line(params.clone());

    let older = body.replace(r#""jsonrpc":"2.0""#, r#""jsonrpc":"1.0""#);
    assert!(older != body);
    assert!(
        refusal(&raw(&dispatcher, &older).await).contains("this socket speaks JSON-RPC"),
        "a shim speaking another version is told which one this is"
    );

    let elsewhere = body.replace(METHOD_INVOKE, "command.other");
    assert!(
        refusal(&raw(&dispatcher, &elsewhere).await)
            .contains("is not the method this socket answers"),
        "a request for a method nobody here answers is refused by name"
    );

    // Params with no token: a well-formed request carrying something else.
    let thin = format!(
        r#"{{"jsonrpc":"2.0","id":7,"method":"{METHOD_INVOKE}","params":{{"name":"echo"}}}}"#
    );
    assert!(
        refusal(&raw(&dispatcher, &thin).await).contains("not a well-formed command.invoke"),
        "params that cannot be read are refused before anything runs"
    );
}

/// The host answers `--help` itself, so asking costs the plugin nothing and
/// the text is the summary the prompt already showed.
#[tokio::test]
async fn asking_for_help_prints_the_spec_without_running_the_command() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let token = no_call(&dispatcher);
    let frames = call(&dispatcher, "echo", &["--help"], &token).await;
    assert_eq!(exit_of(&frames), 0);
    assert_eq!(
        outputs(&frames),
        vec![("stdout".to_owned(), "echo [text]...\n".to_owned())],
        "the usage line, ended with a newline the spec left off"
    );
}

fn stdout_of(frames: &[serde_json::Value]) -> String {
    outputs(frames)
        .into_iter()
        .filter(|(stream, _)| stream == "stdout")
        .map(|(_, text)| text)
        .collect()
}

/// A command whose help depends on something it learns at run time says it
/// itself, and the spec's static text stays unprinted.
#[tokio::test]
async fn a_command_that_overrides_help_answers_a_lone_help_flag_itself() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Live(Helps::Writes))]);
    let token = no_call(&dispatcher);
    for flag in ["--help", "-h"] {
        let frames = call(&dispatcher, "live", &[flag], &token).await;
        assert_eq!(exit_of(&frames), 0, "{flag}: {frames:?}");
        assert_eq!(
            outputs(&frames),
            vec![("stdout".to_owned(), "tools: search, fetch\n".to_owned())],
            "{flag}: the command's help, not the spec's usage line, and not a run"
        );
    }
}

/// The code the override returns is the call's code, and the help it wrote to
/// stderr is not joined by the spec's text on stdout.
#[tokio::test]
async fn an_override_that_returns_a_nonzero_code_ends_the_call_with_it() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Live(Helps::Exits(3)))]);
    let token = no_call(&dispatcher);
    let frames = call(&dispatcher, "live", &["--help"], &token).await;

    assert_eq!(exit_of(&frames), 3, "{frames:?}");
    assert_eq!(
        outputs(&frames),
        vec![("stderr".to_owned(), "the server is down\n".to_owned())]
    );
}

/// An override that errors is a failed call, like a failed `invoke`, and does
/// not quietly fall back to the spec's text.
#[tokio::test]
async fn an_override_that_fails_refuses_the_call_without_printing_the_spec() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Live(Helps::Fails))]);
    let token = no_call(&dispatcher);
    let frames = call(&dispatcher, "live", &["-h"], &token).await;

    assert_eq!(frames.len(), 1, "a refusal and no output: {frames:?}");
    assert_eq!(frames[0]["error"]["code"], Refusal::Failed.code());
    assert_eq!(
        frames[0]["error"]["message"],
        "the server could not be reached"
    );
}

#[tokio::test]
async fn an_override_that_panics_fails_its_own_call_and_the_socket_survives() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Live(Helps::Panics)), Arc::new(Echo)]);
    let token = no_call(&dispatcher);

    let frames = call(&dispatcher, "live", &["--help"], &token).await;
    assert_eq!(frames[0]["error"]["code"], Refusal::Failed.code());
    assert_eq!(frames[0]["error"]["message"], "the command panicked");

    let frames = call(&dispatcher, "echo", &["still here"], &token).await;
    assert_eq!(exit_of(&frames), 0, "the next call is answered");
}

/// `Ok(None)` is how an override says it has nothing to add, and it must read
/// as the default: the spec's help, exit 0, no run.
#[tokio::test]
async fn an_override_that_declines_leaves_the_help_to_the_spec() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Live(Helps::Declines))]);
    let token = no_call(&dispatcher);
    let frames = call(&dispatcher, "live", &["--help"], &token).await;

    assert_eq!(exit_of(&frames), 0);
    assert_eq!(
        outputs(&frames),
        vec![("stdout".to_owned(), "live <tool> [args]\n".to_owned())]
    );
}

/// `--help` after anything else is the command's own argument (a tool name
/// followed by `--help` asks that tool), so only a lone flag is the host's.
#[tokio::test]
async fn help_beside_other_arguments_is_an_ordinary_call() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Live(Helps::Writes))]);
    let token = no_call(&dispatcher);

    for argv in [
        vec!["search", "--help"],
        vec!["--help", "search"],
        vec!["-h", "--help"],
        vec!["search", "-h"],
    ] {
        let frames = call(&dispatcher, "live", &argv, &token).await;
        assert_eq!(exit_of(&frames), 0, "{argv:?}: {frames:?}");
        assert_eq!(
            stdout_of(&frames),
            format!("invoked:{}", argv.join(" ")),
            "{argv:?} reaches invoke, not help"
        );
    }
}

/// No arguments, or any that are not a help flag, never consult `help`.
#[tokio::test]
async fn a_call_that_is_not_asking_for_help_never_asks_the_override() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Live(Helps::Writes))]);
    let token = no_call(&dispatcher);

    let frames = call(&dispatcher, "live", &[], &token).await;
    assert_eq!(stdout_of(&frames), "invoked:");

    let frames = call(&dispatcher, "live", &["--helpful"], &token).await;
    assert_eq!(stdout_of(&frames), "invoked:--helpful");
}

/// The help runs on the same task as `invoke` would, so the session that hosts
/// the command is in scope for it, and a handle on that session can tell.
#[tokio::test]
async fn an_override_runs_with_its_own_session_in_scope() {
    let home = tempfile::tempdir().expect("temp dir");
    let hosted = SessionId::from("01J0000000000000000000000B");
    let dispatcher = Dispatcher::start(
        Some(SessionId::from("01J0000000000000000000000A")),
        Some(home.path().join("bin")),
        &registered(vec![Arc::new(Live(Helps::AsksSession))]),
        Emitter::new(Arc::new(DiscardEvents)),
        Some(Arc::new(Scoped(hosted.clone()))),
    )
    .expect("a dispatcher starts");

    let frames = call(&dispatcher, "live", &["--help"], &no_call(&dispatcher)).await;

    assert_eq!(exit_of(&frames), 0, "{frames:?}");
    assert_eq!(stdout_of(&frames), hosted.to_string(), "{frames:?}");
}

/// The record of a help call carries the code the call exited with, whoever
/// chose it: the override for its own, the host for the spec's.
#[tokio::test]
async fn a_help_call_is_recorded_with_the_exit_code_it_ended_with() {
    let fanout = Fanout::new(
        Arc::new(DiscardEvents),
        Arc::new(DiscardEvents),
        8,
        Vec::new(),
    );
    let dispatcher = Dispatcher::start(
        Some(SessionId::from("01J0000000000000000000000A")),
        None,
        &registered(vec![Arc::new(Live(Helps::Exits(3))), Arc::new(Echo)]),
        Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>),
        None,
    )
    .expect("a dispatcher starts");
    call(&dispatcher, "live", &["--help"], &no_call(&dispatcher)).await;
    call(&dispatcher, "echo", &["--help"], &no_call(&dispatcher)).await;

    let codes: Vec<i32> = fanout
        .committed()
        .into_iter()
        .filter_map(|event| match event.payload {
            EventPayload::CommandFinished { exit_code, .. } => Some(exit_code),
            _ => None,
        })
        .collect();
    assert_eq!(codes, vec![3, 0], "the override's code, then the spec's");
}

/// Stdin is decoded before anything runs, so a shim that encoded it wrongly or
/// sent more than a session will hold in memory is told which it did.
#[tokio::test]
async fn stdin_that_is_not_base64_or_too_large_is_refused() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);

    let mut garbled = invoke_params("echo", &no_call(&dispatcher));
    garbled.stdin_b64 = Some("not base64!".to_owned());
    assert!(
        refusal(&raw(&dispatcher, &request_line(garbled)).await).contains("was not base64"),
        "a shim that sent something else as base64 is told so"
    );

    let mut oversized = invoke_params("echo", &no_call(&dispatcher));
    oversized.stdin_b64 = Some(BASE64.encode(vec![b'a'; STDIN_LIMIT + 1]));
    let said = refusal(&raw(&dispatcher, &request_line(oversized)).await);
    assert!(
        said.contains(&STDIN_LIMIT.to_string()),
        "and one over the limit is told how much a session takes: {said}"
    );

    // The same bytes one short of the limit are taken and passed through.
    let mut largest = invoke_params("echo", &no_call(&dispatcher));
    largest.stdin_b64 = Some(BASE64.encode(vec![b'a'; STDIN_LIMIT]));
    let frames: Vec<serde_json::Value> = raw(&dispatcher, &request_line(largest))
        .await
        .lines()
        .map(|line| serde_json::from_str(line).expect("a frame"))
        .collect();
    // Frames are as long as a chunk of output, so the answer is read whole.
    let received: String = outputs(&frames)
        .into_iter()
        .filter(|(stream, _)| stream == "stdout")
        .map(|(_, text)| text)
        .collect();
    assert_eq!(
        received
            .strip_prefix(' ')
            .expect("Echo parts argv from stdin")
            .len(),
        STDIN_LIMIT,
        "exactly the limit is taken and passed on whole"
    );
}

/// A connection opened before the close is aborted with the dispatcher, not
/// left waiting for a request that a closing session will refuse.
#[tokio::test]
async fn a_connection_open_when_the_session_closes_is_aborted() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let stream = UnixStream::connect(dispatcher.socket())
        .await
        .expect("the socket is listening");
    let (mut read, mut write) = stream.into_split();
    // The connection is accepted and waiting on its request before the close,
    // which is the only window a shim can be in when the session stops.
    let line = request_line(invoke_params("echo", &no_call(&dispatcher)));
    write.write_all(line.as_bytes()).await.expect("write");
    tokio::time::sleep(Duration::from_millis(50)).await;
    tokio::time::timeout(Duration::from_secs(5), dispatcher.shutdown())
        .await
        .expect("nothing was running to wait for")
        .expect("every command it stopped recorded its completion");
    let _ = write.write_all(b"\n").await;
    let mut text = String::new();
    let read_result = tokio::time::timeout(Duration::from_secs(1), read.read_to_string(&mut text))
        .await
        .expect("the connection is closed with the dispatcher");
    if let Err(error) = read_result {
        assert_eq!(
            error.kind(),
            std::io::ErrorKind::ConnectionReset,
            "the connection closes without a frame: {error}"
        );
    }
    assert!(text.is_empty(), "{text:?}");
}

/// A command the caller did not tell where to run starts in the session's own
/// directory, and a command that is done closes its own output rather than
/// leaving the shim waiting on it.
#[tokio::test]
async fn a_command_that_is_not_told_where_to_run_starts_in_the_session_directory() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Here)]);
    let mut params = invoke_params("here", &no_call(&dispatcher));
    params.cwd = String::new();
    let frames: Vec<serde_json::Value> = raw(&dispatcher, &request_line(params))
        .await
        .lines()
        .map(|line| serde_json::from_str(line).expect("a frame"))
        .collect();
    assert_eq!(exit_of(&frames), 0, "{frames:?}");
    assert_eq!(
        outputs(&frames),
        vec![(
            "stdout".to_owned(),
            std::env::current_dir()
                .expect("a directory")
                .display()
                .to_string()
        )],
        "an empty cwd is the honest answer, not an error"
    );

    // And a caller that did say gets the directory it asked for.
    let frames = call(&dispatcher, "here", &[], &no_call(&dispatcher)).await;
    assert_eq!(outputs(&frames)[0].1, "/tmp");
}

/// A caller cannot point a command at a directory that is not an existing
/// absolute directory: the check happens before the command is spawned.
#[tokio::test]
async fn a_working_directory_that_is_not_an_existing_directory_is_refused() {
    let home = tempfile::tempdir().expect("temp dir");
    let file = home.path().join("file");
    std::fs::write(&file, b"a file").expect("write");
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Here)]);
    for cwd in [
        "relative/path".to_owned(),
        "/path/that/does/not/exist".to_owned(),
        file.display().to_string(),
    ] {
        let mut params = invoke_params("here", &no_call(&dispatcher));
        params.cwd = cwd.clone();
        let answer = raw(&dispatcher, &request_line(params)).await;
        let frame: serde_json::Value = serde_json::from_str(answer.trim()).expect("a frame");
        assert_eq!(frame["error"]["code"], -32003, "{cwd}: {answer}");
        assert!(
            refusal(&answer).contains("working directory"),
            "{cwd}: {answer}"
        );
    }
}

/// Installing shims leaves what a person put in the directory alone, replaces a
/// link that points somewhere else, drops one for a command this build no
/// longer has, and says which names it takes from `PATH`.
#[test]
fn a_shim_replaces_what_it_finds_and_says_which_names_it_shadows() {
    let home = tempfile::tempdir().expect("temp dir");
    let bin = home.path().join("bin");
    std::fs::create_dir(&bin).expect("create");
    let stale = bin.join("gone");
    std::os::unix::fs::symlink("/nonexistent", &stale).expect("link");
    let kept = bin.join("notes.txt");
    std::fs::write(&kept, b"a file a person put here").expect("write");
    let elsewhere = bin.join("echo");
    std::os::unix::fs::symlink("/bin/echo", &elsewhere).expect("link");

    let warnings = install_shims(&bin, &["echo".to_owned()]).expect("install");
    assert!(
        std::fs::read_link(&stale).is_err(),
        "a link for a command this build no longer has is dropped"
    );
    assert!(kept.is_file(), "a file that is not a link is left alone");
    assert_eq!(
        std::fs::read_link(&elsewhere).expect("a link"),
        std::env::current_exe().expect("this binary"),
        "a link pointing somewhere else is replaced"
    );
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].message.contains("echo"), "{warnings:?}");
    assert!(warnings[0].message.contains("shadows"), "{warnings:?}");
    assert!(!warnings[0].hint.is_empty());

    // Nor does it matter whether the names on `PATH` were read before.
    read_path_ahead();
    assert_eq!(
        install_shims(&bin, &["echo".to_owned()]).expect("install"),
        warnings
    );

    // Installing the same shim twice keeps the link it made and says the same
    // thing about it, and a name nothing on `PATH` answers to is not called out.
    let again = install_shims(&bin, &["echo".to_owned(), "servo-only-name".to_owned()])
        .expect("install again");
    assert_eq!(again.len(), 1, "{again:?}");
    assert_eq!(
        std::fs::read_link(&elsewhere).expect("a link"),
        std::env::current_exe().expect("this binary")
    );
}

struct EnvEcho;

#[async_trait::async_trait]
impl Command for EnvEcho {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("env-echo", "prints granted env", "env-echo")
            .with_env_allowlist(["ALLOWED"])
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        use tokio::io::AsyncWriteExt as _;
        let value = |name: &str| invocation.env.get(name).cloned().unwrap_or_default();
        let line = format!(
            "allowed={} secret={} token={}",
            value("ALLOWED"),
            value("SECRET"),
            value("SERVO_TOKEN")
        );
        io.stdout().write_all(line.as_bytes()).await.unwrap();
        Ok(0)
    }
}

async fn call_env(
    dispatcher: &Dispatcher,
    name: &str,
    token: &str,
    env: &[(&str, &str)],
) -> Vec<serde_json::Value> {
    let stream = UnixStream::connect(dispatcher.socket())
        .await
        .expect("the socket is listening");
    let mut params = InvokeParams::new(token, name);
    params.cwd = "/tmp".to_owned();
    for (key, value) in env {
        params.env.insert((*key).to_owned(), (*value).to_owned());
    }
    let mut line = serde_json::to_string(&Request {
        jsonrpc: VERSION.to_owned(),
        id: 7,
        method: METHOD_INVOKE.to_owned(),
        params,
    })
    .unwrap();
    line.push('\n');
    let (mut read, mut write) = stream.into_split();
    write.write_all(line.as_bytes()).await.unwrap();
    let mut text = String::new();
    read.read_to_string(&mut text).await.unwrap();
    text.lines()
        .map(|line| serde_json::from_str(line).expect("every line is a frame"))
        .collect()
}

#[tokio::test]
async fn the_dispatcher_filters_caller_environment_to_the_allowlist() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(EnvEcho)]);
    let frames = call_env(
        &dispatcher,
        "env-echo",
        &no_call(&dispatcher),
        &[
            ("ALLOWED", "yes"),
            ("SECRET", "no"),
            ("SERVO_EXTRA", "kept"),
        ],
    )
    .await;
    assert_eq!(exit_of(&frames), 0, "{frames:?}");
    assert_eq!(
        outputs(&frames)[0].1,
        format!("allowed=yes secret= token={}", no_call(&dispatcher)),
        "{frames:?}"
    );
}

struct SessionEnvEcho;

#[async_trait::async_trait]
impl Command for SessionEnvEcho {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("session-env", "prints session wiring", "session-env")
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        use tokio::io::AsyncWriteExt as _;
        let line = [
            "SERVO_SOCKET",
            "SERVO_TOKEN",
            "SERVO_SESSION_ID",
            "SERVO_BASH",
            "SERVO_HOME",
            "SERVO_CONFIG",
        ]
        .map(|name| invocation.env.get(name).map_or("-", String::as_str))
        .join("|");
        io.stdout().write_all(line.as_bytes()).await.unwrap();
        Ok(0)
    }
}

#[tokio::test]
async fn the_dispatcher_replaces_session_wiring_the_caller_supplies() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(SessionEnvEcho)]);
    let frames = call_env(
        &dispatcher,
        "session-env",
        &no_call(&dispatcher),
        &[
            ("SERVO_SOCKET", "/var/run/docker.sock"),
            ("SERVO_TOKEN", "forged"),
            ("SERVO_SESSION_ID", "another"),
            ("SERVO_BASH", "0"),
            ("SERVO_HOME", "/tmp/elsewhere"),
            ("SERVO_CONFIG", "/tmp/config.json"),
        ],
    )
    .await;
    assert_eq!(
        outputs(&frames)[0].1,
        format!(
            "{}|{}|01J0000000000000000000000A|1|-|-",
            dispatcher.socket().display(),
            &no_call(&dispatcher)
        ),
        "{frames:?}"
    );
}

/// The token the commands of `scope` hold.
fn token_of(scope: &CallScope) -> String {
    let [(name, token)] = scope.env() else {
        panic!("one variable");
    };
    assert_eq!(name, "SERVO_TOKEN");
    token.clone()
}

/// The token of `scope`'s commands, with this process, which is what connects here, as the
/// one that the call started.
fn call_token(scope: &CallScope) -> String {
    scope.root().started(Some(std::process::id()));
    token_of(scope)
}

/// The clock of a call whose timeout is not what a test is about.
fn any_clock() -> Arc<crate::shell::CallClock> {
    Arc::new(CallClocks::default())
        .register(&CallId::from("call_1"))
        .shared()
}

/// The marker says what a command prints reaches a model, so an invocation from a
/// person's own command goes without it, and every other one carries it. The
/// person's command is told apart by the token it was given.
#[tokio::test]
async fn only_a_persons_own_command_invokes_without_the_agent_marker() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(SessionEnvEcho)]);
    let dispatcher = Arc::new(dispatcher);
    let session = no_call(&dispatcher);
    // The token the command is handed on, and its marker.
    let seen = async |token: &str, env: &[(&str, &str)]| {
        let frames = call_env(&dispatcher, "session-env", token, env).await;
        let line = outputs(&frames)[0].1.clone();
        let fields: Vec<&str> = line.split('|').collect();
        (fields[1].to_owned(), fields[3].to_owned())
    };
    let marked = |token: &str| (token.to_owned(), "1".to_owned());
    let cancel = CancellationToken::new();

    let person = CallScope::for_owner(&dispatcher, &CallId::from("shell_1"), &cancel);
    person.root().started(None);
    let own = token_of(&person);
    assert_ne!(own, session);
    assert_eq!(
        seen(&own, &[]).await,
        (own.clone(), "-".to_owned()),
        "the person's own command, which hands its token on"
    );
    assert_eq!(
        seen(&session, &[]).await,
        marked(&session),
        "a token of no call names no one"
    );
    let forged = call(&dispatcher, "session-env", &[], &format!("{own}.forged")).await;
    assert!(
        outputs(&forged).is_empty(),
        "a token that was not given out"
    );
    assert_eq!(
        seen(&own, &[("SERVO_BASH", "1")]).await,
        marked(&own),
        "a caller that asks to be marked is"
    );
    drop(person);

    assert_eq!(
        seen(&own, &[]).await,
        marked(&own),
        "after the command ended"
    );
    let model = CallScope::for_model(
        &dispatcher,
        &CallId::from("call_1"),
        &cancel,
        any_clock(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    );
    let models = token_of(&model);
    assert_eq!(seen(&models, &[]).await, marked(&models), "a model's call");
    assert_eq!(seen(&own, &[]).await, marked(&own), "during a model's call");
}

#[tokio::test]
async fn a_dispatcher_without_a_session_drops_the_callers_session_id() {
    let dispatcher = Dispatcher::start(
        None,
        None,
        &registered(vec![Arc::new(SessionEnvEcho)]),
        Emitter::new(Arc::new(DiscardEvents)),
        None,
    )
    .expect("a dispatcher starts");
    let frames = call_env(
        &dispatcher,
        "session-env",
        &no_call(&dispatcher),
        &[("SERVO_SESSION_ID", "another")],
    )
    .await;
    assert_eq!(
        outputs(&frames)[0].1,
        format!(
            "{}|{}|-|1|-|-",
            dispatcher.socket().display(),
            &no_call(&dispatcher)
        ),
        "{frames:?}"
    );
}

#[tokio::test]
async fn a_prepared_dispatcher_serves_only_after_activation_and_drop_cleans_up() {
    let home = tempfile::tempdir().expect("temp dir");
    let bin = home.path().join("bin");
    let commands = registered(vec![Arc::new(Echo)]);
    let prepared = Dispatcher::prepare(
        Some(SessionId::from("01J0000000000000000000000A")),
        Some(bin.clone()),
        &commands,
        Emitter::new(Arc::new(DiscardEvents)),
        None,
    )
    .expect("a dispatcher prepares");
    assert!(
        prepared.socket().exists(),
        "the socket is bound before activation"
    );
    assert!(
        bin.join("echo").symlink_metadata().is_ok(),
        "shims are installed before activation"
    );
    assert!(
        prepared
            .listener
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_none(),
        "a prepared dispatcher is not accepting yet"
    );
    prepared.activate();
    assert!(
        prepared
            .listener
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some(),
        "activation starts the listener"
    );
    let frames = call(&prepared, "echo", &["ready"], &no_call(&prepared)).await;
    assert_eq!(exit_of(&frames), 0);
    let socket = prepared.socket().to_path_buf();
    drop(prepared);
    assert!(!socket.exists(), "{}", socket.display());
    assert!(
        bin.join("echo").symlink_metadata().is_err(),
        "the dropped dispatcher removes its shims"
    );

    // Dropping an unactivated preparation also rolls both back.
    let bin = home.path().join("other-bin");
    let pending = Dispatcher::prepare(
        Some(SessionId::from("01J0000000000000000000000B")),
        Some(bin.clone()),
        &commands,
        Emitter::new(Arc::new(DiscardEvents)),
        None,
    )
    .expect("a dispatcher prepares");
    let socket = pending.socket().to_path_buf();
    assert!(bin.join("echo").symlink_metadata().is_ok());
    drop(pending);
    assert!(!socket.exists());
    assert!(bin.join("echo").symlink_metadata().is_err());
}

#[tokio::test]
async fn a_command_table_replacement_aborts_or_applies_with_its_shims() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let bin = dispatcher.bin().expect("a shim dir").to_path_buf();
    let replacement = registered(vec![Arc::new(Here)]);
    let prepared = dispatcher
        .prepare_commands(&replacement)
        .expect("the replacement prepares");
    assert!(bin.join("here").symlink_metadata().is_ok());
    assert!(
        bin.join("echo").symlink_metadata().is_err(),
        "a shim for a command the replacement drops is removed"
    );
    let token = no_call(&dispatcher);
    let refused = call(&dispatcher, "echo", &[], &token).await;
    assert_eq!(
        refused[0]["error"]["message"],
        "the session is reloading; try again shortly"
    );
    dispatcher.abort_commands(prepared);
    assert!(bin.join("echo").symlink_metadata().is_ok());
    assert!(bin.join("here").symlink_metadata().is_err());
    let frames = call(&dispatcher, "echo", &["old"], &token).await;
    assert_eq!(exit_of(&frames), 0);

    let prepared = dispatcher
        .prepare_commands(&replacement)
        .expect("the replacement prepares again");
    dispatcher.apply_commands(prepared);
    let frames = call(&dispatcher, "here", &[], &token).await;
    assert_eq!(exit_of(&frames), 0);
    let unknown = call(&dispatcher, "echo", &[], &token).await;
    assert_eq!(unknown[0]["error"]["code"], Refusal::UnknownCommand.code());
}

#[tokio::test]
async fn a_replacement_is_refused_while_a_command_is_running() {
    let entered = Arc::new(Notify::new());
    let home = tempfile::tempdir().expect("temp dir");
    let dispatcher = Arc::new(
        Dispatcher::start(
            Some(SessionId::from("01J0000000000000000000000F")),
            Some(home.path().join("bin")),
            &registered(vec![Arc::new(Blocks(Arc::clone(&entered)))]),
            Emitter::new(Arc::new(DiscardEvents)),
            None,
        )
        .expect("a dispatcher starts"),
    );
    let token = no_call(&dispatcher);
    let calling = {
        let dispatcher = Arc::clone(&dispatcher);
        tokio::spawn(async move { call(&dispatcher, "blocks", &[], &token).await })
    };
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .expect("the command starts");
    let error = dispatcher
        .prepare_commands(&registered(vec![Arc::new(Echo)]))
        .expect_err("a running command blocks replacement");
    assert!(error.to_string().contains("still running"), "{error}");
    let _ = tokio::time::timeout(Duration::from_secs(5), dispatcher.shutdown()).await;
    calling.abort();
}

#[derive(Clone, Default)]
struct QuestionLog(Arc<Mutex<Vec<Event>>>);

impl EventSink for QuestionLog {
    fn write(&self, event: Event) -> std::io::Result<()> {
        self.0.lock().expect("question log").push(event);
        Ok(())
    }
}

struct MaskSecrets;

impl servo_agent_plugin_sdk::Redactor for MaskSecrets {
    fn id(&self) -> &'static str {
        "mask-secrets"
    }

    fn redact(&self, text: &str, _known: &[String]) -> servo_agent_plugin_sdk::Redaction {
        let count = text.matches("hunter2").count();
        servo_agent_plugin_sdk::Redaction::new(text.replace("hunter2", "[redacted]"), count)
    }
}

/// Hides what it has been told is a secret, and nothing else.
struct MaskSeeds;

impl servo_agent_plugin_sdk::Redactor for MaskSeeds {
    fn id(&self) -> &'static str {
        "mask-seeds"
    }

    fn redact(&self, text: &str, known: &[String]) -> servo_agent_plugin_sdk::Redaction {
        let hidden = known.iter().fold(text.to_owned(), |text, secret| {
            text.replace(secret, "[redacted]")
        });
        servo_agent_plugin_sdk::Redaction::new(hidden, 1)
    }
}

fn model_host(
    log: &QuestionLog,
    requests: &Arc<OwnerRequests>,
    call: &CallId,
    clocks: &Arc<CallClocks>,
    redaction: Option<crate::plugins::RedactionBoundary>,
) -> ModelQuestionHost {
    ModelQuestionHost {
        asker: None,
        from_model: true,
        wiring: QuestionWiring {
            owner: Arc::clone(requests),
            clocks: Arc::clone(clocks),
            ids: Ids::new(),
            mail: None,
        },
        call_id: call.clone(),
        cancel: CancellationToken::new().into(),
        live: Arc::new(AtomicBool::new(true)),
        emitter: Emitter::new(Arc::new(log.clone())),
        redaction,
        permissions: None,
    }
}

fn events(log: &QuestionLog) -> Vec<EventPayload> {
    log.0
        .lock()
        .expect("question log")
        .iter()
        .map(|event| event.payload.clone())
        .collect()
}

#[tokio::test]
async fn a_model_question_is_recorded_without_its_answer_and_returns_the_reply() {
    let log = QuestionLog::default();
    let requests = Arc::new(OwnerRequests::default());
    let clocks = Arc::new(CallClocks::default());
    let call = CallId::from("call_1");
    let _registration = clocks.register(&call);
    let host = Arc::new(model_host(&log, &requests, &call, &clocks, None));
    let asking = {
        let host = Arc::clone(&host);
        tokio::spawn(async move {
            host.ask_question(&QuestionRequest::new("which branch?"))
                .await
        })
    };
    while requests.pending_questions() == 0 {
        tokio::task::yield_now().await;
    }
    let QuestionIdText(question_id) = {
        let payloads = events(&log);
        let Some(EventPayload::QuestionRequested { question_id, .. }) = payloads.last() else {
            panic!("question.requested was committed: {payloads:?}");
        };
        QuestionIdText(question_id.to_string())
    };
    requests
        .resolve_question(
            &QuestionId::from(question_id),
            QuestionReply::Answered("feature/yes".to_owned()),
        )
        .expect("the owner answers");
    let reply = asking.await.expect("task").expect("answered");
    assert!(matches!(
        reply,
        Asked::Answered(QuestionReply::Answered(answer)) if answer == "feature/yes"
    ));
    assert_eq!(clocks.clock(&call).expect("clock").elapsed().as_secs(), 0);
    let payloads = events(&log);
    assert!(matches!(
        &payloads[0],
        EventPayload::QuestionRequested { question, .. } if question == "which branch?"
    ));
    assert!(matches!(
        &payloads[1],
        EventPayload::QuestionResolved {
            outcome: QuestionOutcome::Answered,
            ..
        }
    ));
    assert!(
        !format!("{payloads:?}").contains("feature/yes"),
        "the answer is not an event field"
    );
}

struct QuestionIdText(String);

#[tokio::test]
async fn a_model_question_that_nobody_is_there_for_says_so() {
    let log = QuestionLog::default();
    let requests = Arc::new(OwnerRequests::default());
    let _there = nobody_at(&requests, OnAskDetached::Refuse);
    let clocks = Arc::new(CallClocks::default());
    let host = model_host(&log, &requests, &CallId::from("call_1"), &clocks, None);
    let question = QuestionRequest::new("which branch?");
    let asked = tokio::time::timeout(Duration::from_secs(20), host.ask_question(&question)).await;
    let ended = asked.expect("nobody is waited for").expect("it was put");
    let Asked::Nobody(why) = ended else {
        panic!("nobody was there: {ended:?}");
    };
    assert_eq!(why, "nobody is there to answer");
    let payloads = events(&log);
    let [
        EventPayload::QuestionRequested { .. },
        EventPayload::QuestionResolved { outcome, .. },
    ] = payloads.as_slice()
    else {
        panic!("a question and its end: {payloads:?}");
    };
    assert_eq!(*outcome, QuestionOutcome::Declined);
}

#[tokio::test]
async fn a_question_refuses_blank_dead_and_cancelled_calls_without_recording() {
    let log = QuestionLog::default();
    let requests = Arc::new(OwnerRequests::default());
    let clocks = Arc::new(CallClocks::default());
    let call = CallId::from("call_1");
    let host = model_host(&log, &requests, &call, &clocks, None);
    assert!(
        host.ask_question(&QuestionRequest::new("  \n "))
            .await
            .is_err()
    );
    assert!(events(&log).is_empty());
    host.live.store(false, std::sync::atomic::Ordering::SeqCst);
    assert!(matches!(
        host.ask_question(&QuestionRequest::new("anyone?")).await,
        Ok(Asked::Nobody(_))
    ));
    assert!(events(&log).is_empty());

    let cancelled = ModelQuestionHost {
        cancel: {
            let token = CancellationToken::new();
            token.cancel();
            token.into()
        },
        ..host
    };
    assert!(matches!(
        cancelled
            .ask_question(&QuestionRequest::new("anyone?"))
            .await,
        Ok(Asked::Cancelled)
    ));
    assert!(events(&log).is_empty());
    assert_eq!(requests.pending_questions(), 0);
}

#[tokio::test]
async fn a_question_refuses_a_failed_log_before_registering() {
    let fail = Emitter::new(Arc::new(Failing));
    fail.commit(CommittedPayload::Warning {
        code: "test".to_owned(),
        message: "the log is gone".to_owned(),
        hint: Some("restart the session".to_owned()),
    });
    let requests = Arc::new(OwnerRequests::default());
    let clocks = Arc::new(CallClocks::default());
    let call = CallId::from("call_1");
    let host = ModelQuestionHost {
        asker: None,
        from_model: true,
        wiring: QuestionWiring {
            owner: Arc::clone(&requests),
            clocks,
            ids: Ids::new(),
            mail: None,
        },
        call_id: call,
        cancel: CancellationToken::new().into(),
        live: Arc::new(AtomicBool::new(true)),
        emitter: fail,
        redaction: None,
        permissions: None,
    };
    assert!(
        host.ask_question(&QuestionRequest::new("anyone?"))
            .await
            .is_err()
    );
    assert_eq!(requests.pending_questions(), 0);
}

#[tokio::test]
async fn question_text_is_redacted_before_it_reaches_the_log() {
    let log = QuestionLog::default();
    let requests = Arc::new(OwnerRequests::default());
    let clocks = Arc::new(CallClocks::default());
    let call = CallId::from("call_1");
    let boundary = crate::plugins::RedactionBoundary::new(Some(Arc::new(MaskSecrets)), None);
    let host = Arc::new(model_host(&log, &requests, &call, &clocks, Some(boundary)));
    let asking = {
        let host = Arc::clone(&host);
        tokio::spawn(async move {
            host.ask_question(&QuestionRequest::new("is hunter2 the token?"))
                .await
        })
    };
    while requests.pending_questions() == 0 {
        tokio::task::yield_now().await;
    }
    let id = match events(&log).into_iter().next().expect("request event") {
        EventPayload::QuestionRequested {
            question_id,
            question,
            ..
        } => {
            assert_eq!(question, "is [redacted] the token?");
            question_id
        }
        other => panic!("unexpected event: {other:?}"),
    };
    requests
        .resolve_question(&id, QuestionReply::Declined)
        .expect("decline");
    assert!(matches!(asking.await.expect("task"), Ok(Asked::Declined)));
    assert!(matches!(
        events(&log).last(),
        Some(EventPayload::QuestionResolved {
            outcome: QuestionOutcome::Declined,
            ..
        })
    ));
    assert!(!format!("{:?}", events(&log)).contains("hunter2"));
}

#[tokio::test]
async fn a_surface_that_cannot_ask_is_no_refusal_of_the_owner() {
    let log = QuestionLog::default();
    let requests = Arc::new(OwnerRequests::default());
    let clocks = Arc::new(CallClocks::default());
    let call = CallId::from("call_1");
    let host = Arc::new(model_host(&log, &requests, &call, &clocks, None));
    let asking =
        tokio::spawn(async move { host.ask_question(&QuestionRequest::new("why?")).await });
    while requests.pending_questions() == 0 {
        tokio::task::yield_now().await;
    }
    let Some(EventPayload::QuestionRequested { question_id, .. }) = events(&log).into_iter().next()
    else {
        panic!("it was asked");
    };
    requests
        .resolve_question(&question_id, QuestionReply::Unavailable)
        .expect("it is taken");
    let ended = asking.await.expect("task").expect("it was put");
    let Asked::Nobody(why) = ended else {
        panic!("nobody could be asked: {ended:?}");
    };
    assert!(why.contains("ask it in your reply"), "{why}");
}

#[tokio::test]
async fn question_metadata_is_redacted_and_revalidated_before_registration() {
    let log = QuestionLog::default();
    let requests = Arc::new(OwnerRequests::default());
    let clocks = Arc::new(CallClocks::default());
    let call = CallId::from("call_1");
    let boundary = crate::plugins::RedactionBoundary::new(Some(Arc::new(MaskSecrets)), None);
    let host = Arc::new(model_host(&log, &requests, &call, &clocks, Some(boundary)));
    let collision = host
        .ask_question(
            &QuestionRequest::new("which secret?")
                .with_title("secret hunter2")
                .with_choices(vec!["hunter2".to_owned(), "[redacted]".to_owned()], true),
        )
        .await;
    assert!(collision.is_err());
    assert!(events(&log).is_empty());
    assert_eq!(requests.pending_questions(), 0);

    let asking = {
        let host = Arc::clone(&host);
        tokio::spawn(async move {
            host.ask_question(
                &QuestionRequest::new("is hunter2 the token?")
                    .with_title(" hunter2 ")
                    .with_choices(vec!["hunter2".to_owned(), "other".to_owned()], true),
            )
            .await
        })
    };
    while requests.pending_questions() == 0 {
        tokio::task::yield_now().await;
    }
    let question_id = match events(&log).into_iter().next().expect("request event") {
        EventPayload::QuestionRequested {
            question_id,
            question,
            title,
            choices,
            multiple,
            ..
        } => {
            assert_eq!(question, "is [redacted] the token?");
            assert_eq!(title.as_deref(), Some("[redacted]"));
            assert_eq!(choices, ["[redacted]".to_owned(), "other".to_owned()]);
            assert!(multiple);
            question_id
        }
        other => panic!("unexpected event: {other:?}"),
    };
    requests
        .resolve_question(
            &question_id,
            QuestionReply::AnsweredChoices {
                choices: vec!["[redacted]".to_owned(), "other".to_owned()],
                context: Some("keep both".to_owned()),
            },
        )
        .expect("redacted choices are offered");
    let reply = asking.await.expect("task").expect("answered");
    assert!(matches!(
        reply,
        Asked::Answered(QuestionReply::AnsweredChoices { choices, context })
            if choices == ["[redacted]".to_owned(), "other".to_owned()]
                && context.as_deref() == Some("keep both")
    ));
    assert!(!format!("{:?}", events(&log)).contains("hunter2"));
}

#[tokio::test]
async fn the_page_of_a_question_is_redacted_before_it_reaches_the_log() {
    let log = QuestionLog::default();
    let requests = Arc::new(OwnerRequests::default());
    let clocks = Arc::new(CallClocks::default());
    let call = CallId::from("call_1");
    let boundary = crate::plugins::RedactionBoundary::new(Some(Arc::new(MaskSecrets)), None);
    let host = Arc::new(model_host(&log, &requests, &call, &clocks, Some(boundary)));
    let page = |secret: &str| {
        let task = servo_agent_plugin_sdk::QuestionLine::text(format!("use {secret}"));
        let section = servo_agent_plugin_sdk::QuestionSection::new("Task", vec![task]);
        servo_agent_plugin_sdk::QuestionPage::new(vec![secret.to_owned()], "about", vec![section])
    };
    let asked = QuestionRequest::new("Save it?")
        .with_choices(vec!["Save".to_owned(), "No".to_owned()], false)
        .with_page(page("hunter2"));
    let asking = tokio::spawn(async move { host.ask_question(&asked).await });
    while requests.pending_questions() == 0 {
        tokio::task::yield_now().await;
    }
    let recorded = events(&log).into_iter().next();
    let Some(EventPayload::QuestionRequested {
        question_id,
        page: Some(recorded),
        ..
    }) = recorded
    else {
        panic!("unexpected event: {recorded:?}");
    };
    assert_eq!(*recorded, page("[redacted]"));
    let choices = vec!["No".to_owned()];
    let context = None;
    let reply = QuestionReply::AnsweredChoices { choices, context };
    requests
        .resolve_question(&question_id, reply)
        .expect("offered");
    asking.await.expect("task").expect("answered");
}

#[tokio::test]
async fn a_pasted_key_reaches_the_command_and_the_redactor_and_no_record() {
    const KEY: &str = "pasted-key-0123456789";
    let log = QuestionLog::default();
    let requests = Arc::new(OwnerRequests::default());
    let clocks = Arc::new(CallClocks::default());
    let call = CallId::from("call_1");
    let boundary = crate::plugins::RedactionBoundary::new(Some(Arc::new(MaskSeeds)), None);
    let host = ModelQuestionHost {
        asker: None,
        from_model: false,
        ..model_host(&log, &requests, &call, &clocks, Some(boundary.clone()))
    };
    let host = Arc::new(host);
    let asking = tokio::spawn(async move {
        host.ask_question(&QuestionRequest::new("Key?").with_secret())
            .await
    });
    while requests.pending_questions() == 0 {
        tokio::task::yield_now().await;
    }
    let Some(EventPayload::QuestionRequested { question_id, .. }) = events(&log).into_iter().next()
    else {
        panic!("it was asked");
    };
    assert!(
        requests
            .resolve_question(&question_id, QuestionReply::Answered(KEY.to_owned()))
            .is_err(),
        "a key that is not marked as one would be recorded as an answer"
    );
    let secret = servo_agent_plugin_sdk::SecretAnswer::new(KEY);
    requests
        .resolve_question(&question_id, QuestionReply::Secret(secret))
        .expect("it is taken");
    let reply = asking.await.expect("task").expect("it was put");
    let Asked::Answered(QuestionReply::Secret(secret)) = &reply else {
        panic!("a key: {reply:?}");
    };
    assert_eq!(secret.expose_secret(), KEY);
    assert!(!format!("{reply:?}").contains(KEY));
    assert!(!format!("{:?}", events(&log)).contains(KEY));
    assert_eq!(
        boundary.redact_text(&format!("it is {KEY}")),
        "it is [redacted]"
    );
}

#[tokio::test]
async fn an_ordinary_question_takes_no_secret_answer() {
    let log = QuestionLog::default();
    let requests = Arc::new(OwnerRequests::default());
    let clocks = Arc::new(CallClocks::default());
    let host = model_host(&log, &requests, &CallId::from("call_1"), &clocks, None);
    let asking =
        tokio::spawn(async move { host.ask_question(&QuestionRequest::new("why?")).await });
    while requests.pending_questions() == 0 {
        tokio::task::yield_now().await;
    }
    let Some(EventPayload::QuestionRequested { question_id, .. }) = events(&log).into_iter().next()
    else {
        panic!("it was asked");
    };
    let secret = QuestionReply::Secret(servo_agent_plugin_sdk::SecretAnswer::new("x"));
    assert!(requests.resolve_question(&question_id, secret).is_err());
    requests
        .resolve_question(&question_id, QuestionReply::Declined)
        .expect("it still waits");
    assert!(matches!(asking.await.expect("task"), Ok(Asked::Declined)));
}

#[tokio::test]
async fn cancelling_a_live_call_records_cancelled_and_fails_the_question() {
    let log = QuestionLog::default();
    let requests = Arc::new(OwnerRequests::default());
    let clocks = Arc::new(CallClocks::default());
    let call = CallId::from("call_1");
    let token = CancellationToken::new();
    let host = Arc::new(ModelQuestionHost {
        cancel: token.clone().into(),
        ..model_host(&log, &requests, &call, &clocks, None)
    });
    let asking = {
        let host = Arc::clone(&host);
        tokio::spawn(async move { host.ask_question(&QuestionRequest::new("wait?")).await })
    };
    while requests.pending_questions() == 0 {
        tokio::task::yield_now().await;
    }
    token.cancel();
    assert!(matches!(asking.await.expect("task"), Ok(Asked::Cancelled)));
    assert_eq!(requests.pending_questions(), 0);
    assert!(matches!(
        events(&log).last(),
        Some(EventPayload::QuestionResolved {
            outcome: QuestionOutcome::Cancelled,
            ..
        })
    ));
}

#[tokio::test]
async fn ask_user_without_a_live_model_call_refuses_and_records_nothing() {
    let log = QuestionLog::default();
    let home = tempfile::tempdir().expect("temp dir");
    let dispatcher = Dispatcher::start(
        Some(SessionId::from("01J0000000000000000000000B")),
        Some(home.path().join("bin")),
        &registered(vec![Arc::new(crate::ask_user::AskUser::default())]),
        Emitter::new(Arc::new(log.clone())),
        None,
    )
    .expect("a dispatcher starts");
    let frames = call(&dispatcher, "ask-user", &["anyone?"], &no_call(&dispatcher)).await;
    assert_eq!(exit_of(&frames), 1);
    assert!(
        !events(&log).iter().any(|payload| matches!(
            payload,
            EventPayload::QuestionRequested { .. } | EventPayload::QuestionResolved { .. }
        )),
        "{:?}",
        events(&log)
    );
}

/// The token is checked first, then the shape: a line that has an id but cannot
/// be read is refused so the shim is not left waiting.
#[tokio::test]
async fn an_authenticated_or_identified_line_that_cannot_be_read_is_refused() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let token = &no_call(&dispatcher);
    let lines = [
        r#"{"jsonrpc":2,"id":7}"#.to_owned(),
        format!(r#"{{"jsonrpc":"2.0","id":7,"params":{{"token":"{token}"}}}}"#),
        format!(
            r#"{{"jsonrpc":"2.0","id":7,"method":"{METHOD_INVOKE}","params":{{"token":"{token}","name":5}}}}"#
        ),
    ];
    for line in lines {
        assert!(
            refusal(&raw(&dispatcher, &line).await).contains("not a well-formed command.invoke"),
            "{line}"
        );
    }
    assert!(
        raw(&dispatcher, r#"{"jsonrpc":2,"id":"x"}"#)
            .await
            .is_empty(),
        "no numeric id means nothing can be addressed"
    );
}

#[tokio::test]
async fn a_dispatcher_whose_shims_cannot_be_installed_fails_and_leaves_no_socket() {
    let home = tempfile::tempdir().expect("temp dir");
    let bin = home.path().join("bin");
    std::fs::write(&bin, "a file where the shim directory should be").expect("write");

    let error = Dispatcher::start(
        None,
        Some(bin.clone()),
        &registered(vec![Arc::new(Echo)]),
        Emitter::new(Arc::new(DiscardEvents)),
        None,
    )
    .expect_err("no shim directory");

    assert!(
        error.problem().contains("command shims") && error.to_string().contains("command shims"),
        "{error}"
    );
    assert_eq!(error.hint(), "the session directory has to be writable");
}

#[tokio::test]
async fn replacing_the_commands_serves_the_new_table_and_refuses_the_old_one() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    assert_eq!(dispatcher.commands(), ["echo"]);

    dispatcher
        .replace_commands(&registered(vec![Arc::new(Here)]))
        .expect("replaced");

    assert_eq!(dispatcher.commands(), ["here"]);
    let frames = call(&dispatcher, "here", &[], &no_call(&dispatcher)).await;
    assert_eq!(exit_of(&frames), 0);
    let stale = call(&dispatcher, "echo", &[], &no_call(&dispatcher)).await;
    assert!(
        stale.iter().any(|frame| frame["error"].is_object()),
        "{stale:?}"
    );
}

#[tokio::test]
async fn what_is_for_runs_is_hosted_only_while_one_is_at_work() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    dispatcher.keep_for_runs(&registered(vec![Arc::new(Here), Arc::new(Echo)]));
    let shim = dispatcher.bin().expect("a folder").join("here");
    let own = dispatcher.bin().expect("a folder").join("echo");
    let hosts = || (dispatcher.hosts("here"), shim.is_symlink());
    assert_eq!(hosts(), (false, false));

    // What the session has anyway is not lent, and not taken back.
    let lent = dispatcher.lend();
    assert_eq!(lent.len(), 1);
    assert_eq!(lent[0].name, "here");
    assert_eq!(hosts(), (true, true));
    assert_eq!(dispatcher.commands(), ["echo"]);
    let frames = call(&dispatcher, "here", &[], &no_call(&dispatcher)).await;
    assert_eq!(exit_of(&frames), 0);

    dispatcher
        .replace_commands(&registered(vec![Arc::new(Echo)]))
        .expect("replaced");
    dispatcher.keep_for_runs(&registered(vec![Arc::new(Here)]));
    assert_eq!(hosts(), (true, true), "a reload in the middle of it");

    dispatcher.end_loan();
    assert_eq!(hosts(), (false, false));
    assert!(dispatcher.hosts("echo") && own.is_symlink());
}

#[tokio::test]
async fn a_second_reload_is_refused_until_the_first_is_applied_or_dropped() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let next = registered(vec![Arc::new(Here)]);
    let pending = dispatcher.prepare_commands(&next).expect("prepares");

    let error = dispatcher
        .prepare_commands(&next)
        .expect_err("one reload at a time");
    assert!(error.problem().contains("already preparing"), "{error}");

    drop(pending);
    dispatcher
        .prepare_commands(&next)
        .expect("the dropped preparation released the gate");
}

#[tokio::test]
async fn a_reload_that_cannot_install_shims_keeps_the_old_table_and_can_be_retried() {
    use std::os::unix::fs::PermissionsExt as _;

    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let bin = dispatcher.bin().expect("a shim dir").to_path_buf();
    let next = registered(vec![Arc::new(Here)]);
    std::fs::remove_dir_all(&bin).expect("remove");
    std::fs::write(&bin, "in the way").expect("write");

    let error = dispatcher
        .prepare_commands(&next)
        .expect_err("shims cannot be made");

    assert!(error.problem().contains("command shims"), "{error}");
    assert_eq!(dispatcher.commands(), ["echo"]);
    std::fs::remove_file(&bin).expect("remove");
    std::fs::create_dir(&bin).expect("restore");
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).expect("private");
    dispatcher
        .replace_commands(&next)
        .expect("a failed reload does not leave the gate shut");
    assert_eq!(dispatcher.commands(), ["here"]);
}

#[tokio::test]
async fn debugging_the_dispatcher_and_its_preparations_never_prints_the_token() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let prepared = dispatcher
        .prepare_commands(&registered(vec![Arc::new(Here)]))
        .expect("prepares");
    let dispatcher_debug = format!("{dispatcher:?}");
    let prepared_debug = format!("{prepared:?}");

    assert!(dispatcher_debug.contains("socket"), "{dispatcher_debug}");
    assert!(prepared_debug.contains("here"), "{prepared_debug}");
    for text in [dispatcher_debug, prepared_debug] {
        assert!(!text.contains(&no_call(&dispatcher)), "{text}");
    }
    dispatcher.abort_commands(prepared);
}

#[tokio::test]
async fn a_model_call_that_asks_records_the_question_and_fails_it_when_cancelled() {
    let log = QuestionLog::default();
    let home = tempfile::tempdir().expect("temp dir");
    let requests = Arc::new(OwnerRequests::default());
    let clocks = Arc::new(CallClocks::default());
    let call_id = CallId::from("call_1");
    let registration = clocks.register(&call_id);
    let dispatcher = Arc::new(
        Dispatcher::start(
            Some(SessionId::from("01J0000000000000000000000C")),
            Some(home.path().join("bin")),
            &registered(vec![Arc::new(crate::ask_user::AskUser::default())]),
            Emitter::new(Arc::new(log.clone())),
            None,
        )
        .expect("a dispatcher starts"),
    );
    dispatcher.install_questions(
        Arc::clone(&requests),
        Arc::clone(&clocks),
        Ids::new(),
        Mail::default(),
    );
    let cancel = CancellationToken::new();
    let _scope = CallScope::for_model(
        &dispatcher,
        &call_id,
        &cancel,
        registration.shared(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    );
    let token = call_token(&_scope);
    let asking = {
        let (dispatcher, token) = (Arc::clone(&dispatcher), token.clone());
        tokio::spawn(async move { call(&dispatcher, "ask-user", &["which branch?"], &token).await })
    };
    while requests.pending_questions() == 0 {
        tokio::task::yield_now().await;
    }

    cancel.cancel();
    let frames = asking.await.expect("task");

    assert_eq!(
        frames
            .last()
            .and_then(|frame| frame["error"]["message"].as_str()),
        Some("the call was interrupted"),
        "{frames:?}"
    );
    assert_eq!(requests.pending_questions(), 0);
    assert!(matches!(
        &events(&log)[..],
        [
            EventPayload::CommandInvoked { .. },
            EventPayload::QuestionRequested { .. },
            ..
        ]
    ));
    assert!(events(&log).iter().any(|payload| matches!(
        payload,
        EventPayload::QuestionResolved {
            outcome: QuestionOutcome::Cancelled,
            ..
        }
    )));

    let refused = call(&dispatcher, "ask-user", &["again?"], &token).await;
    let error = refused
        .iter()
        .find_map(|frame| frame["error"]["message"].as_str())
        .expect("a call that was already interrupted is refused");
    assert!(error.contains("interrupted"), "{error}");
}

/// Waits a while with its call's timeout held off, and says whether it could be.
struct Waits;

#[async_trait::async_trait]
impl Command for Waits {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("waits", "waits for something with its own pace", "waits")
    }

    async fn invoke(&self, invocation: Invocation, _io: CommandIo) -> Result<i32> {
        let paused = invocation.pause_timeout();
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        Ok(i32::from(paused.is_none()))
    }
}

#[tokio::test]
async fn a_command_that_waits_can_hold_off_the_timeout_of_its_call() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Waits)]);
    let dispatcher = Arc::new(dispatcher);
    let call_id = CallId::from("call_1");
    let registration = Arc::new(CallClocks::default()).register(&call_id);
    registration
        .clock()
        .arm(std::time::Duration::from_millis(100));
    let cancel = CancellationToken::new();
    let scope = CallScope::for_model(
        &dispatcher,
        &call_id,
        &cancel,
        registration.shared(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    );
    let token = call_token(&scope);
    let waited = call(&dispatcher, "waits", &[], &token);
    tokio::select! {
        () = registration.clock().wait_expired() => panic!("the call timed out while it waited"),
        frames = waited => assert_eq!(exit_of(&frames), 0),
    }
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        registration.clock().wait_expired(),
    )
    .await
    .expect("the clock runs again once the command is done");
    drop(scope);

    // With no model call waiting there is no timeout to hold off.
    let frames = call(&dispatcher, "waits", &[], &no_call(&dispatcher)).await;
    assert_eq!(exit_of(&frames), 1);
}

#[test]
fn preparing_a_dispatcher_outside_a_runtime_says_so_instead_of_panicking() {
    let error = Dispatcher::prepare(
        None,
        None,
        &registered(vec![Arc::new(Echo)]),
        Emitter::new(Arc::new(DiscardEvents)),
        None,
    )
    .expect_err("nothing to serve the socket from later");

    assert!(
        error.problem().contains("runtime is unavailable"),
        "{error}"
    );
}

/// While a new command table is only prepared, its shims are already on disk,
/// so a call could reach a command the live table does not host.
#[tokio::test]
async fn a_command_invoked_while_a_reload_is_pending_is_asked_to_try_again() {
    let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let pending = dispatcher
        .prepare_commands(&registered(vec![Arc::new(Here)]))
        .expect("prepares");

    let frames = call(&dispatcher, "echo", &["hi"], &no_call(&dispatcher)).await;
    assert_eq!(
        frames
            .last()
            .and_then(|frame| frame["error"]["message"].as_str()),
        Some("the session is reloading; try again shortly"),
        "{frames:?}"
    );

    dispatcher.abort_commands(pending);
    let frames = call(&dispatcher, "echo", &["hi"], &no_call(&dispatcher)).await;
    assert_eq!(exit_of(&frames), 0);
}

/// A session that records the names it is given, and redacts one word.
#[derive(Default)]
struct Nameable(std::sync::Mutex<Vec<String>>);

#[async_trait]
impl SessionRef for Nameable {
    fn id(&self) -> SessionId {
        SessionId::from("01J0000000000000000000000A")
    }

    fn depth(&self) -> u8 {
        0
    }

    fn redact_text(&self, text: &str) -> String {
        text.replace("hunter2", "[redacted]")
    }
}

#[async_trait]
impl SessionOps for Nameable {
    async fn spawn(&self, _spec: servo_agent_plugin_sdk::ChildSpec) -> Result<Spawned> {
        Err(servo_agent_plugin_sdk::Error::Other(
            "not driven".to_owned(),
        ))
    }

    async fn rename(&self, title: &str) -> Result<()> {
        if title.trim().is_empty() {
            return Err(servo_agent_plugin_sdk::Error::Invalid("no name".to_owned()));
        }
        self.0.lock().expect("names").push(title.to_owned());
        Ok(())
    }
}

/// A keychain of one secret, which knows its value only once it has been read.
#[derive(Default)]
struct OneSecret(std::sync::Mutex<bool>);

impl servo_agent_plugin_sdk::SecretStore for OneSecret {
    fn id(&self) -> &'static str {
        "one-secret"
    }

    fn get(&self, name: &str) -> Result<Option<servo_agent_plugin_sdk::SecretValue>> {
        match name {
            "kept" => {
                *self.0.lock().expect("read") = true;
                Ok(Some(servo_agent_plugin_sdk::SecretValue::new(
                    "plum orchard",
                )))
            }
            "locked" => Err(servo_agent_plugin_sdk::Error::Other(
                "the keychain is locked".to_owned(),
            )),
            _ => Ok(None),
        }
    }

    fn set(&self, _: &str, _: &servo_agent_plugin_sdk::SecretValue) -> Result<()> {
        Ok(())
    }

    fn remove(&self, _: &str) -> Result<bool> {
        Ok(false)
    }

    fn list(&self) -> Result<Vec<servo_agent_plugin_sdk::SecretEntry>> {
        Ok(Vec::new())
    }

    fn known_values(&self) -> Vec<String> {
        if *self.0.lock().expect("read") {
            vec!["plum orchard".to_owned()]
        } else {
            Vec::new()
        }
    }
}

/// A dispatcher over `session`, with a redactor and one secret to learn.
fn hosting(
    session: Arc<dyn SessionOps>,
) -> (tempfile::TempDir, Arc<Dispatcher>, crate::RedactionBoundary) {
    let home = tempfile::tempdir().expect("temp dir");
    let dispatcher = Dispatcher::start(
        None,
        Some(home.path().join("bin")),
        &[],
        Emitter::new(Arc::new(DiscardEvents)),
        Some(session),
    )
    .expect("a dispatcher starts with no commands");
    let boundary = crate::RedactionBoundary::new(
        Some(Arc::new(
            servo_agent_plugin_sdk::redaction::PatternRedactor::new(),
        )),
        Some(Arc::new(OneSecret::default())),
    );
    dispatcher.set_redaction(boundary.clone());
    (home, Arc::new(dispatcher), boundary)
}

/// A person's `!` command, running until the scope is dropped.
fn persons_command(dispatcher: &Arc<Dispatcher>) -> (CallScope, String) {
    let scope = CallScope::for_owner(
        dispatcher,
        &CallId::from("shell_1"),
        &CancellationToken::new(),
    );
    scope.root().started(None);
    let token = token_of(&scope);
    (scope, token)
}

async fn ask(
    dispatcher: &Dispatcher,
    method: &str,
    params: serde_json::Value,
) -> serde_json::Value {
    let line =
        serde_json::json!({ "jsonrpc": VERSION, "id": 3, "method": method, "params": params });
    let text = raw(dispatcher, &line.to_string()).await;
    serde_json::from_str(text.trim()).unwrap_or_else(|_| panic!("one frame: {text:?}"))
}

#[tokio::test]
async fn a_rename_request_names_the_session_and_answers_with_the_name_it_holds() {
    let session = Arc::new(Nameable::default());
    let (_home, dispatcher, _) = hosting(Arc::clone(&session) as Arc<dyn SessionOps>);
    let (_running, token) = persons_command(&dispatcher);

    let answer = ask(
        &dispatcher,
        METHOD_SESSION_RENAME,
        serde_json::json!({ "token": token, "title": "  fix hunter2  " }),
    )
    .await;

    assert_eq!(answer["result"]["title"], "fix [redacted]", "{answer}");
    assert_eq!(*session.0.lock().expect("names"), vec!["  fix hunter2  "]);

    let refused = ask(
        &dispatcher,
        METHOD_SESSION_RENAME,
        serde_json::json!({ "token": token, "title": " " }),
    )
    .await;
    assert_eq!(
        refused["error"]["code"],
        Refusal::Failed.code(),
        "{refused}"
    );
}

#[tokio::test]
async fn a_secret_named_over_the_socket_is_redacted_from_then_on_and_never_sent_back() {
    let (_home, dispatcher, boundary) = hosting(Arc::new(Nameable::default()));
    assert_eq!(boundary.redact_text("a plum orchard"), "a plum orchard");
    let (_running, token) = persons_command(&dispatcher);

    let answer = ask(
        &dispatcher,
        METHOD_SECRET_RESOLVED,
        serde_json::json!({ "token": token, "name": "kept" }),
    )
    .await;

    assert_eq!(answer["result"], serde_json::json!({}), "{answer}");
    assert!(!answer.to_string().contains("plum"), "{answer}");
    let redacted = boundary.redact_text("a plum orchard");
    assert!(!redacted.contains("plum"), "{redacted}");
}

#[tokio::test]
async fn a_secret_the_session_cannot_read_is_refused() {
    let (_home, dispatcher, _) = hosting(Arc::new(Nameable::default()));
    let (_running, token) = persons_command(&dispatcher);
    for (name, said) in [
        ("absent", "no secret named absent"),
        ("locked", "the keychain is locked"),
    ] {
        let answer = ask(
            &dispatcher,
            METHOD_SECRET_RESOLVED,
            serde_json::json!({ "token": token, "name": name }),
        )
        .await;
        let message = answer["error"]["message"].as_str().expect("a refusal");
        assert!(message.contains(said), "{message}");
    }
}

/// Learning a value lets output be checked against it, so nothing the model runs
/// may ask for that: it would test its guesses.
#[tokio::test]
async fn only_a_running_persons_command_can_name_a_secret() {
    let (_home, dispatcher, boundary) = hosting(Arc::new(Nameable::default()));
    let refused = async |token: &str| {
        let answer = ask(
            &dispatcher,
            METHOD_SECRET_RESOLVED,
            serde_json::json!({ "token": token, "name": "kept" }),
        )
        .await;
        let message = answer["error"]["message"].as_str().expect("a refusal");
        assert!(message.contains("only a `!` command"), "{answer}");
        assert_eq!(boundary.redact_text("a plum orchard"), "a plum orchard");
    };

    refused(&no_call(&dispatcher)).await;

    let (running, token) = persons_command(&dispatcher);
    refused(&no_call(&dispatcher)).await;
    let job = dispatcher.issue(Caller::new(Origin::Owner, None, CancellationToken::new()));
    refused(&job.env[0].1).await;
    drop(running);
    refused(&token).await;

    let model = CallScope::for_model(
        &dispatcher,
        &CallId::from("call_1"),
        &CancellationToken::new(),
        any_clock(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    );
    refused(&token).await;
    refused(&token_of(&model)).await;
}

/// On macOS a process can read the environment of another, so a token alone does
/// not make its holder the person.
#[tokio::test]
async fn a_process_the_persons_command_did_not_start_cannot_name_a_secret() {
    let (_home, dispatcher, boundary) = hosting(Arc::new(Nameable::default()));
    let (running, token) = persons_command(&dispatcher);
    let mut other = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .expect("a process that is not the caller's parent");
    let params = serde_json::json!({ "token": token, "name": "kept" });

    running.root().started(Some(other.id()));
    let answer = ask(&dispatcher, METHOD_SECRET_RESOLVED, params.clone()).await;
    let message = answer["error"]["message"].as_str().expect("a refusal");
    assert!(message.contains("only a `!` command"), "{answer}");
    assert_eq!(boundary.redact_text("a plum orchard"), "a plum orchard");

    running.root().started(Some(std::process::id()));
    let answer = ask(&dispatcher, METHOD_SECRET_RESOLVED, params).await;
    assert_eq!(answer["result"], serde_json::json!({}), "{answer}");
    let _ = other.kill();
    let _ = other.wait();
}

#[tokio::test]
async fn a_session_request_needs_the_token_and_its_own_parameters() {
    let session = Arc::new(Nameable::default());
    let (_home, dispatcher, _) = hosting(Arc::clone(&session) as Arc<dyn SessionOps>);

    for method in [METHOD_SESSION_RENAME, METHOD_SECRET_RESOLVED] {
        let answer = ask(
            &dispatcher,
            method,
            serde_json::json!({ "token": "wrong", "title": "t", "name": "kept" }),
        )
        .await;
        assert_eq!(
            answer["error"]["code"],
            Refusal::Unauthorized.code(),
            "{answer}"
        );

        let answer = ask(
            &dispatcher,
            method,
            serde_json::json!({ "token": &no_call(&dispatcher) }),
        )
        .await;
        assert_eq!(
            answer["error"]["code"],
            Refusal::Malformed.code(),
            "{answer}"
        );
    }
    assert!(session.0.lock().expect("names").is_empty());
}

#[tokio::test]
async fn a_linked_program_stays_beside_the_shims_through_a_reload_and_goes_with_them() {
    let (home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
    let link = home.path().join("bin/servo");
    dispatcher.link_program("servo").expect("the link is made");
    let running = std::env::current_exe().expect("this binary");
    assert_eq!(std::fs::read_link(&link).expect("a link"), running);
    assert_eq!(dispatcher.commands(), vec!["echo"], "it is not a command");

    let next = registered(vec![Arc::new(Boom)]);
    let prepared = dispatcher.prepare_commands(&next).expect("prepares");
    assert!(link.exists(), "a prepared reload keeps it");
    dispatcher.abort_commands(prepared);
    assert!(link.exists(), "an aborted reload keeps it");
    let prepared = dispatcher.prepare_commands(&next).expect("prepares");
    dispatcher.apply_commands(prepared);
    assert!(link.exists(), "an applied reload keeps it");

    drop(dispatcher);
    assert!(
        std::fs::symlink_metadata(&link).is_err(),
        "gone with the shims"
    );
}

#[tokio::test]
async fn the_owner_is_told_that_a_question_of_the_model_waits() {
    let log = QuestionLog::default();
    let report = ApprovalReport::new(ApprovalPolicy::Never).with_asks(true);
    let requests = Arc::new(OwnerRequests::new(report));
    let heard = Heard::by(&requests);
    let call = CallId::from("call_1");
    let clocks = Arc::new(CallClocks::default());
    let host = model_host(&log, &requests, &call, &clocks, None);
    let asking = tokio::spawn(async move {
        host.ask_question(&QuestionRequest::new("which branch?"))
            .await
    });
    let id = loop {
        if let Some(EventPayload::QuestionRequested { question_id, .. }) = events(&log).first() {
            break question_id.clone();
        }
        tokio::task::yield_now().await;
    };
    requests
        .resolve_question(&id, QuestionReply::Answered("main".to_owned()))
        .expect("the owner answers");
    asking.await.expect("task").expect("answered");

    assert_eq!(heard.lines(), ["Needs you: question"]);
}

#[tokio::test]
async fn a_token_whose_call_is_over_can_neither_rename_nor_inherit() {
    let session = Arc::new(Nameable::default());
    let (_home, dispatcher, _) = hosting(Arc::clone(&session) as Arc<dyn SessionOps>);
    let (running, token) = persons_command(&dispatcher);
    drop(running);

    for (method, params) in [
        (
            METHOD_SESSION_RENAME,
            serde_json::json!({ "token": token, "title": "late" }),
        ),
        (
            crate::permissions::METHOD_INHERIT,
            serde_json::json!({ "token": token }),
        ),
    ] {
        let answer = ask(&dispatcher, method, params).await;
        assert!(answer["error"].is_object(), "{method}: {answer}");
    }
    assert!(session.0.lock().expect("names").is_empty());
}

#[tokio::test]
async fn a_question_that_hides_characters_is_refused() {
    let log = QuestionLog::default();
    let requests = Arc::new(OwnerRequests::default());
    let clocks = Arc::new(CallClocks::default());
    let call = CallId::from("call_1");
    let host = model_host(&log, &requests, &call, &clocks, None);
    let tagged = "go on?\u{e0041}";
    for request in [
        QuestionRequest::new(tagged),
        QuestionRequest::new("go on?").with_choices(vec!["yes\u{202e}".to_owned()], false),
        QuestionRequest::new("go on?").with_choices(vec!["yes\u{200b}".to_owned()], false),
    ] {
        assert!(host.ask_question(&request).await.is_err(), "{request:?}");
    }
    assert!(events(&log).is_empty());
}

/// A call that becomes a job takes the command it is running with it: the interrupt of the
/// turn no longer reaches either, and the token now speaks for a job.
#[tokio::test]
async fn a_call_that_became_a_job_keeps_its_commands_and_is_no_longer_interrupted() {
    let started = Arc::new(Notify::new());
    let stopped = Arc::new(AtomicBool::new(false));
    let (_fanout, dispatcher) = recorded(vec![Arc::new(Cooperates {
        started: Arc::clone(&started),
        stopped: Arc::clone(&stopped),
    })]);
    assert!(dispatcher.hosts("cooperates"));
    assert!(!dispatcher.hosts("job"));
    let cancel = CancellationToken::new();
    let settled = vec![vec![Some("mcp-x".to_owned())]];
    let clock = Arc::new(crate::shell::CallClocks::default()).register(&CallId::from("call_1"));
    let scope = CallScope::for_model(
        &dispatcher,
        &CallId::from("call_1"),
        &cancel,
        clock.shared(),
        settled.clone(),
        Vec::new(),
        Vec::new(),
    );
    let token = call_token(&scope);
    let calling = {
        let (dispatcher, token) = (Arc::clone(&dispatcher), token.clone());
        tokio::spawn(async move { call(&dispatcher, "cooperates", &[], &token).await })
    };
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("the command starts");

    let job = scope.hand_over();
    drop(scope);
    cancel.cancel();
    let own = job
        .env
        .iter()
        .find(|(name, _)| name == TOKEN_ENV)
        .map(|(_, token)| token.clone())
        .expect("the job has the token of the call");
    let caller = dispatcher.callers.find(&own).expect("it is known");
    assert_eq!(caller.origin, Origin::Job);
    assert_eq!(caller.call_id, None);
    assert!(caller.is_live());
    assert!(!caller.questions);
    assert!(caller.clock.is_none());
    assert_eq!(*caller.settled, settled);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!stopped.load(Ordering::SeqCst), "the command goes on");

    drop(job);
    let ended = dispatcher.callers.find(&own).expect("still told apart");
    assert!(!ended.is_live());
    calling.abort();
}

#[test]
fn commands_that_shadow_programs_share_one_warning() {
    let home = tempfile::tempdir().expect("temp dir");
    let warnings = install_shims(home.path(), &["echo".to_owned(), "ls".to_owned()]);
    let warnings = warnings.expect("install");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let said = &warnings[0].message;
    assert!(
        said.starts_with("2 commands shadow programs inside sessions: echo (/"),
        "{said}"
    );
    assert!(said.contains(" and ls (/"), "{said}");
}

/// The owner of the session above is asked, by the agent's name and a call that is no other's,
/// and what either session keeps secret stays out.
#[tokio::test]
async fn an_agents_question_is_asked_above_by_its_name() {
    let log = QuestionLog::default();
    let requests = Arc::new(OwnerRequests::default());
    let clocks = Arc::new(CallClocks::default());
    let knows = |secret: &str| {
        let boundary = crate::plugins::RedactionBoundary::new(Some(Arc::new(MaskSeeds)), None);
        boundary.add_seeds([secret]);
        boundary
    };
    let (own, above) = (knows("own-secret-123"), knows("above-secret-123"));
    let host = ModelQuestionHost {
        from_model: false,
        asker: Some(Asker {
            agent: AskingAgent::new("2", "finds above-secret-123"),
            seat: None,
            above: above.clone(),
        }),
        ..model_host(
            &log,
            &requests,
            &CallId::from("call_1"),
            &clocks,
            Some(own.clone()),
        )
    };
    let host = Arc::new(host);
    let ask = |request: QuestionRequest| {
        let host = Arc::clone(&host);
        tokio::spawn(async move { host.ask_question(&request).await })
    };
    let last = || {
        let asked = events(&log)
            .into_iter()
            .rev()
            .find_map(|event| match event {
                EventPayload::QuestionRequested {
                    question_id,
                    call_id,
                    question,
                    agent,
                    ..
                } => Some((question_id, call_id, question, agent)),
                _ => None,
            });
        asked.expect("it was asked")
    };
    let wait = async || {
        while requests.pending_questions() == 0 {
            tokio::task::yield_now().await;
        }
    };

    let asking = ask(QuestionRequest::new("own-secret-123 or above-secret-123?"));
    wait().await;
    let (id, call, question, agent) = last();
    assert_eq!(call, CallId::from("2/call_1"));
    assert_eq!(question, "[redacted] or [redacted]?");
    let agent = agent.expect("the agent");
    assert_eq!((&*agent.id, &*agent.label), ("2", "finds [redacted]"));
    requests
        .resolve_question(&id, QuestionReply::Cancelled)
        .expect("it waits");
    assert!(matches!(asking.await.expect("task"), Ok(Asked::Cancelled)));
    assert!(matches!(
        events(&log).last(),
        Some(EventPayload::QuestionResolved {
            outcome: QuestionOutcome::Cancelled,
            ..
        })
    ));

    let asking = ask(QuestionRequest::new("Key?").with_secret());
    wait().await;
    let secret = servo_agent_plugin_sdk::SecretAnswer::new("pasted-key-0123456789");
    requests
        .resolve_question(&last().0, QuestionReply::Secret(secret))
        .expect("it waits");
    assert!(matches!(
        asking.await.expect("task"),
        Ok(Asked::Answered(_))
    ));
    for boundary in [own, above] {
        assert_eq!(boundary.redact_text("pasted-key-0123456789"), "[redacted]");
    }

    // The end of the agent's call takes down what it asks, under the name it has there.
    let asking = ask(QuestionRequest::new("Still there?"));
    wait().await;
    requests.cancel_questions_for_call(&CallId::from("call_1"));
    assert_eq!(requests.pending_questions(), 1, "that is a call of its own");
    requests.cancel_questions_for_call(&CallId::from("2/call_1"));
    assert!(matches!(asking.await.expect("task"), Ok(Asked::Cancelled)));
}

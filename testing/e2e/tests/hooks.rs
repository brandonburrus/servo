//! User hooks through the real binary: command and HTTP handlers, decisions,
//! fail-open transport failures, and MCP elicitation hooks during a tool call.

#![cfg(unix)]

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::{Assert, Reply, ToolCall};

/// What one `servo` process printed and how it ended.
#[derive(Debug)]
struct Ran {
    code: Option<i32>,
    stdout: String,
    #[allow(dead_code)]
    stderr: String,
}

/// A user home, a project, and a scripted model in one scratch directory.
struct Install {
    _scratch: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
    mock: Mock,
}

impl Install {
    fn scripted(replies: Vec<Reply>) -> Self {
        let scratch = tempfile::TempDir::new().expect("a scratch directory");
        let home = scratch.path().join("home");
        let project = scratch.path().join("project");
        for directory in [&home, &project] {
            std::fs::create_dir_all(directory).expect("a directory");
        }
        std::fs::create_dir_all(project.join(".git")).expect("a git directory");
        Self {
            _scratch: scratch,
            home,
            project,
            mock: Mock::start(replies),
        }
    }

    fn user_config(&self) -> PathBuf {
        self.home.join("config.json")
    }

    fn servo(&self, args: &[&str]) -> Ran {
        self.servo_with_env(args, &[])
    }

    fn servo_with_env(&self, args: &[&str], env: &[(&str, &str)]) -> Ran {
        let output = harness::command(&self.project, &self.mock.base_url())
            .env("HOME", &self.home)
            .env("SERVO_HOME", &self.home)
            .envs(env.iter().copied())
            .args(args)
            .stdin(Stdio::null())
            .output()
            .expect("servo runs");
        Ran {
            code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    /// Every session's event log, newest last, in one string.
    fn events(&self) -> String {
        let sessions = self.home.join("sessions");
        let mut dirs: Vec<_> = std::fs::read_dir(&sessions)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|entry| entry.path())
                    .filter(|path| path.join("events.jsonl").is_file())
                    .collect()
            })
            .unwrap_or_default();
        dirs.sort();
        dirs.iter()
            .filter_map(|dir| std::fs::read_to_string(dir.join("events.jsonl")).ok())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn reply(text: &str) -> Reply {
    Reply {
        assert: Assert::default(),
        text: Some(text.to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        usage: None,
        ..Reply::default()
    }
}

fn bash(command: &str, description: &str) -> Reply {
    Reply {
        assert: Assert::default(),
        text: None,
        tool_calls: vec![ToolCall {
            name: "bash".to_owned(),
            arguments: json!({ "command": command, "description": description }),
        }],
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        usage: None,
        ..Reply::default()
    }
}

fn fixture_server() -> String {
    harness::binary(harness::MCP_FIXTURE).display().to_string()
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("reading {}: {error}", path.display()))
}

/// One recorded HTTP handler request.
#[derive(Clone, Debug)]
struct Received {
    path: String,
    headers: BTreeMap<String, String>,
    body: String,
}

/// A local hook endpoint: `/ok` records and accepts, `/fail` refuses, `/redirect`
/// points elsewhere, and `/slow` answers after the handler's timeout.
struct HookServer {
    addr: SocketAddr,
    received: Arc<Mutex<Vec<Received>>>,
    stopped: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl HookServer {
    fn start() -> Self {
        let listener = TcpListener::bind("[::1]:0").expect("an IPv6 loopback port");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let addr = listener.local_addr().expect("the bound address");
        let received = Arc::new(Mutex::new(Vec::new()));
        let stopped = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&received);
        let stop = Arc::clone(&stopped);
        let thread = std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let seen = Arc::clone(&seen);
                        std::thread::spawn(move || serve(stream, seen));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            addr,
            received,
            stopped,
            thread: Some(thread),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    fn received(&self) -> Vec<Received> {
        self.received.lock().expect("the request log").clone()
    }
}

impl Drop for HookServer {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn serve(mut stream: TcpStream, seen: Arc<Mutex<Vec<Received>>>) {
    // A BSD kernel (macOS) hands an accepted stream the listener's nonblocking
    // flag, so a request that had not arrived yet would be dropped unrecorded.
    stream.set_nonblocking(false).expect("a blocking stream");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("read timeout");
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 4096];
    let (head_end, length) = loop {
        let Ok(read) = stream.read(&mut chunk) else {
            return;
        };
        if read == 0 {
            return;
        }
        bytes.extend_from_slice(&chunk[..read]);
        if let Some(position) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&bytes[..position]).into_owned();
            let length = head
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            break (position, length);
        }
    };
    while bytes.len() < head_end + 4 + length {
        let Ok(read) = stream.read(&mut chunk) else {
            return;
        };
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..read]);
    }
    let head = String::from_utf8_lossy(&bytes[..head_end]).into_owned();
    let mut lines = head.lines();
    let path = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/")
        .to_owned();
    let headers: BTreeMap<String, String> = lines
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        })
        .collect();
    let body = String::from_utf8_lossy(&bytes[head_end + 4..]).into_owned();
    seen.lock().expect("the request log").push(Received {
        path: path.clone(),
        headers,
        body,
    });
    let response = match path.as_str() {
        "/ok" => "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
        "/redirect" => "HTTP/1.1 302 Found\r\nLocation: /should-not-follow\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
        "/slow" => {
            std::thread::sleep(Duration::from_millis(1_500));
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned()
        }
        _ => "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            .to_owned(),
    };
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

fn command_handler(event: &str, script: &str, args: &[&str]) -> Value {
    let mut command_args = vec!["-c".to_owned(), script.to_owned(), "sh".to_owned()];
    command_args.extend(args.iter().map(|arg| (*arg).to_owned()));
    json!({
        "event": event,
        "type": "command",
        "command": "/bin/sh",
        "args": command_args,
    })
}

/// A real command handler records the payload and can block the input; neither
/// transport forwards ambient credentials or proxies; HTTP handlers refuse a
/// redirect and fail open on an error or timeout.
#[test]
fn command_and_http_handlers_run_fail_open_and_block_without_forwarding_credentials() {
    let install = Install::scripted(vec![reply("the answer")]);
    let server = HookServer::start();
    let recorded = install.project.join("command-payloads.jsonl");
    let command_env = install.project.join("command-env.txt");
    let script = r#"env > "$2"
payload=$(cat)
printf '%s\n' "$payload" >> "$1"
case "$payload" in
  *'"prompt":"blocked"'*) printf '{"decision":"block","reason":"blocked by user hook"}\n' ;;
esac"#;
    std::fs::write(
        install.user_config(),
        json!({
            "hooks": { "handlers": [
                command_handler(
                    "user_message",
                    script,
                    &[recorded.to_string_lossy().as_ref(), command_env.to_string_lossy().as_ref()],
                ),
                {
                    "event": "user_message",
                    "type": "http",
                    "url": server.url("/ok"),
                    "headers": { "X-Explicit": "yes" },
                    "timeout_s": 5,
                },
                {
                    "event": "turn_end",
                    "type": "http",
                    "url": server.url("/fail"),
                    "timeout_s": 5,
                },
                {
                    "event": "turn_end",
                    "type": "http",
                    "url": server.url("/slow"),
                    "timeout_s": 1,
                },
                {
                    "event": "session_end",
                    "type": "http",
                    "url": server.url("/redirect"),
                    "timeout_s": 5,
                },
            ]}
        })
        .to_string(),
    )
    .expect("the user config");

    let proxy = "http://127.0.0.1:9";
    let run = install.servo_with_env(
        &["run", "--json", "hello"],
        &[
            ("HTTP_PROXY", proxy),
            ("http_proxy", proxy),
            ("HTTPS_PROXY", proxy),
            ("ALL_PROXY", proxy),
            ("NO_PROXY", "127.0.0.1"),
            ("no_proxy", "127.0.0.1"),
        ],
    );
    assert_eq!(run.code, Some(0), "{run:?}");
    assert!(run.stdout.contains("the answer"), "{run:?}");
    assert!(
        install.mock.failures().is_empty(),
        "{:?}",
        install.mock.failures()
    );
    assert_eq!(
        install.mock.received(),
        1,
        "the failed and slow hooks failed open"
    );

    let requests = server.received();
    assert!(
        requests
            .iter()
            .all(|request| request.path != "/should-not-follow"),
        "a redirect was followed: {requests:?}"
    );
    let ok = requests
        .iter()
        .find(|request| request.path == "/ok")
        .expect("the HTTP user_message handler ran");
    assert_eq!(
        ok.headers.get("x-explicit").map(String::as_str),
        Some("yes")
    );
    assert!(
        !ok.headers.contains_key("authorization"),
        "{:?}",
        ok.headers
    );
    assert!(!ok.headers.contains_key("cookie"), "{:?}", ok.headers);
    assert!(
        !ok.headers.contains_key("proxy-authorization"),
        "{:?}",
        ok.headers
    );
    assert!(!ok.body.contains("scenario-key"), "{}", ok.body);
    let env = read(&command_env);
    assert!(env.lines().any(|line| line.starts_with("PATH=")), "{env}");
    for leaked in [
        "MOCK_API_KEY",
        "SERVO_",
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "scenario-key",
    ] {
        assert!(
            !env.contains(leaked),
            "command environment forwarded {leaked}: {env}"
        );
    }
    let payload: Value = serde_json::from_str(&ok.body).expect("the HTTP payload is json");
    assert_eq!(payload["hook_event_name"], "user_message");
    assert_eq!(payload["prompt"], "hello");
    let recorded_payloads = read(&recorded);
    assert_eq!(recorded_payloads.lines().count(), 1, "{recorded_payloads}");
    assert!(
        recorded_payloads.contains(r#""hook_event_name":"user_message""#),
        "{recorded_payloads}"
    );

    let events = install.events();
    assert!(events.contains("\"type\":\"hook.completed\""), "{events}");
    assert!(events.contains("\"handler\":\"command#0\""), "{events}");
    assert!(events.contains("\"outcome\":\"continued\""), "{events}");
    assert!(events.contains("\"handler\":\"http#2\""), "{events}");
    assert!(
        events.lines().any(|line| {
            line.contains("\"type\":\"hook.completed\"")
                && line.contains("\"handler\":\"http#2\"")
                && line.contains("\"outcome\":\"error\"")
        }),
        "the non-2xx handler failed open: {events}"
    );
    assert!(
        events.lines().any(|line| {
            line.contains("\"type\":\"hook.completed\"")
                && line.contains("\"handler\":\"http#3\"")
                && line.contains("\"outcome\":\"timeout\"")
        }),
        "the slow handler timed out: {events}"
    );
    assert!(
        events.lines().any(|line| {
            line.contains("\"type\":\"hook.completed\"")
                && line.contains("\"handler\":\"http#4\"")
                && line.contains("\"outcome\":\"error\"")
        }),
        "the redirect handler failed: {events}"
    );

    let blocked = install.servo(&["run", "--json", "blocked"]);
    assert_eq!(blocked.code, Some(0), "{blocked:?}");
    assert_eq!(
        install.mock.received(),
        1,
        "the blocked input never reached the model"
    );
    let events = install.events();
    assert!(
        events.lines().any(|line| {
            line.contains("\"type\":\"hook.completed\"")
                && line.contains("\"handler\":\"command#0\"")
                && line.contains("\"outcome\":\"denied\"")
                && line.contains("blocked by user hook")
        }),
        "the command block was reported: {events}"
    );
    assert_eq!(
        read(&recorded).lines().count(),
        2,
        "both inputs reached the hook"
    );
}

/// What a plugin says when it ends a turn can quote a credential. Nobody who is told why
/// gets to see it: not the event log or the lines of `--json`, not the person reading
/// stderr, and not the diagnostic log.
#[test]
fn a_secret_in_a_plugins_stop_reason_comes_out_nowhere() {
    let install = Install::scripted(vec![reply("never asked")]);
    std::fs::write(
        install.user_config(),
        r#"{"logging": {"level": "debug", "include_content": true}}"#,
    )
    .expect("the user config");

    let output = harness::command_for("servo-fixture", &install.project, &install.mock.base_url())
        .env("HOME", &install.home)
        .env("SERVO_HOME", &install.home)
        .args(["run", "--json", "fixture-quote"])
        .stdin(Stdio::null())
        .output()
        .expect("servo-fixture runs");

    let diagnostics = read(&install.home.join("logs/servo.log"));
    let places = [
        (
            "--json",
            String::from_utf8_lossy(&output.stdout).into_owned(),
        ),
        (
            "stderr",
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ),
        ("the event log", install.events()),
        ("the diagnostic log", diagnostics),
    ];
    for (place, text) in &places {
        assert!(text.contains("the request holds "), "{place}: {text}");
    }
    let leaks: Vec<&str> = places
        .iter()
        .filter(|(_, text)| text.contains("scenario-key"))
        .map(|(place, _)| *place)
        .collect();
    assert!(leaks.is_empty(), "it is in {leaks:?}: {places:#?}");
}

/// A concurrent MCP elicitation during a tool call runs the elicitation and
/// result hooks, declines with no owner, auto-accepts nothing, and returns the
/// decline to the server and the model.
#[test]
fn an_mcp_elicitation_during_a_tool_call_runs_hooks_and_declines_with_no_owner() {
    let install = Install::scripted(vec![
        bash(
            "mcp-fixture elicit --kind form --message 'Need your name'",
            "Ask the owner through the fixture server",
        ),
        reply("the server heard the decline"),
    ]);
    let requests = install.project.join("elicitation-hooks.jsonl");
    let results = install.project.join("elicitation-results.jsonl");
    let record = r#"cat >> "$1"; printf '\n' >> "$1""#;
    std::fs::write(
        install.user_config(),
        json!({
            "mcp": { "servers": { "fixture": { "command": fixture_server() } } },
            "hooks": { "handlers": [
                command_handler("mcp_elicitation", record, &[requests.to_string_lossy().as_ref()]),
                command_handler("mcp_elicitation_result", record, &[results.to_string_lossy().as_ref()]),
            ]}
        })
        .to_string(),
    )
    .expect("the user config");

    let run = install.servo(&["run", "--json", "ask the server's question"]);
    assert_eq!(run.code, Some(0), "{run:?}");
    assert!(
        install.mock.failures().is_empty(),
        "{:?}",
        install.mock.failures()
    );
    assert_eq!(
        install.mock.received(),
        2,
        "the tool call and the follow-up turn"
    );

    assert!(
        requests.exists(),
        "run={run:?}\nevents={}",
        install.events()
    );
    let asked = read(&requests);
    let asked: Value = serde_json::from_str(asked.trim()).expect("one elicitation payload");
    assert_eq!(asked["hook_event_name"], "mcp_elicitation");
    assert_eq!(asked["server"], "fixture");
    assert_eq!(asked["mode"], "form");
    assert_eq!(asked["message"], "Need your name");
    assert!(asked["request_id"].is_string(), "{asked}");

    let result = read(&results);
    let result: Value = serde_json::from_str(result.trim()).expect("one elicitation result");
    assert_eq!(result["hook_event_name"], "mcp_elicitation_result");
    assert_eq!(result["server"], "fixture");
    assert_eq!(result["action"], "decline");
    assert_eq!(result["source"], "policy");

    let events = install.events();
    assert!(
        events.contains("\"type\":\"mcp.elicitation.requested\""),
        "{events}"
    );
    assert!(
        events.contains("\"type\":\"mcp.elicitation.resolved\""),
        "{events}"
    );
    assert!(events.contains("\"action\":\"decline\""), "{events}");
    assert!(
        !events.contains("\"action\":\"accept\""),
        "no auto-accept: {events}"
    );
    assert!(events.contains(r#""handler":"command#0""#), "{events}");
    assert!(events.contains(r#""handler":"command#1""#), "{events}");
}

/// What handlers tell the model stands in the conversation, a resume sends the same one, and
/// a script that is not satisfied keeps the model working.
#[test]
fn hooks_tell_the_model_things_and_keep_a_turn_going() {
    let install = Install::scripted(vec![
        reply("Done."),
        bash("touch tests-passed", "Run the tests"),
        reply("Really done."),
        reply("Hello again."),
    ]);
    let script = install.home.join("check-tests.sh");
    std::fs::write(
        &script,
        "cat >/dev/null\n[ -e tests-passed ] && exit 0\necho 'Run the tests.' >&2\nexit 2\n",
    )
    .expect("a script");
    let facts = r#"cat >/dev/null; printf '{"context":"Use staging."}'"#;
    let command = r#"grep -o '"command":"touch[^"]*"' | sed 's/.*:"/{"context":"It ran: /;s/$/}/'"#;
    std::fs::write(
        install.user_config(),
        json!({"hooks": {"handlers": [
            command_handler("session_start", facts, &[]),
            command_handler("tool_after", command, &[]),
            {"event": "pre_turn_end", "type": "command", "command": "/bin/sh", "args": [script]},
        ]}})
        .to_string(),
    )
    .expect("a config");

    let ran = install.servo(&["run", "fix it"]);
    assert_eq!(ran.code, Some(0), "{ran:?}");
    assert!(ran.stdout.contains("Really done."), "{ran:?}");
    let sessions = std::fs::read_dir(install.home.join("sessions")).expect("sessions");
    let session = (sessions.flatten())
        .find(|entry| entry.path().join("events.jsonl").is_file())
        .expect("a session")
        .file_name();
    let session = session.to_str().expect("an id");
    let again = install.servo(&["run", "-r", session, "hello"]);
    assert_eq!(again.code, Some(0), "{again:?}");
    assert_eq!(install.mock.failures(), Vec::<String>::new());

    let requests = install.mock.requests();
    let messages = |at: usize| requests[at]["messages"].as_array().expect("messages");
    let place = |at: usize, text: &str| {
        let found: Vec<usize> = (messages(at).iter().enumerate())
            .filter(|(_, message)| message["role"] == "user")
            .filter(|(_, message)| message.to_string().contains(text))
            .map(|(place, _)| place)
            .collect();
        assert_eq!(found.len(), 1, "{text} in {:#?}", messages(at));
        found[0]
    };
    assert_eq!(requests.len(), 4);
    assert!(place(0, "Use staging.") < place(0, "fix it"));
    assert_eq!(place(1, "Run the tests."), messages(1).len() - 1);
    assert!(
        messages(1)
            .last()
            .expect("one")
            .to_string()
            .contains("hook check-tests.sh begins")
    );
    assert_eq!(
        place(2, "It ran: touch tests-passed"),
        messages(2).len() - 1
    );
    // Another process sends the same conversation, and the facts are not told again.
    let sent = messages(2);
    assert_eq!(&messages(3)[..sent.len()], &sent[..]);
    place(3, "Use staging.");
}

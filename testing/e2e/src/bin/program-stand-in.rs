//! What stands in for Claude Code and Codex in the tests of agents that are another program.
//!
//! It speaks the protocol of the one whose name it is started by, for no model and no plan.
//! A task says what it does, with one of these at the start of a line:
//!
//! - `ask: <command>` asks whether it may run the command, and runs it after a yes
//! - `run: <command>` runs it without a question
//! - `wait` goes on once there is another message, and says what that was
//! - `limit`, `die` and `garble` end the way that they say
//!
//! Started with `relay <port> <file>`, it stands in for the speech program instead: it
//! listens on the port, and what connects there talks to the port that the file names.
//!
//! `stand-in.json` beside it can give another `version` and `signed_in`. What it was started
//! with goes to `calls.jsonl` there.

use std::io::{BufRead as _, BufReader, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};

use serde_json::{Value, json};

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().collect();
    if let [_, relay, port, file] = args.as_slice()
        && relay == "relay"
    {
        relayed(port, Path::new(file));
        return ExitCode::SUCCESS;
    }
    let own = PathBuf::from(args.remove(0));
    let folder = own.parent().expect("a folder").to_path_buf();
    let is_codex = own.ends_with("codex");
    note_call(&folder, &args);
    let setup = std::fs::read_to_string(folder.join("stand-in.json")).unwrap_or_default();
    let setup: Value = serde_json::from_str(&setup).unwrap_or_default();
    let version = setup["version"].as_str();
    let signed_in = setup["signed_in"] != false;
    match args.first().map(String::as_str) {
        Some("--version") if is_codex => println!("codex-cli {}", version.unwrap_or("0.180.0")),
        Some("--version") => println!("{} (Claude Code)", version.unwrap_or("2.1.358")),
        Some("login") if signed_in => println!("Logged in using ChatGPT"),
        Some("auth") => {
            println!(
                "{}",
                json!({ "loggedIn": signed_in, "authMethod": "claude.ai" })
            );
        }
        Some("login") => {
            println!("Not logged in");
            return ExitCode::FAILURE;
        }
        _ => {
            let (say, heard) = channel();
            listen(std::io::stdin(), say.clone(), Heard::Line);
            let mut program = Program {
                folder,
                cwd: std::env::current_dir().expect("a directory"),
                heard,
                asks: None,
                session: String::new(),
                calls: 0,
            };
            if is_codex {
                program.codex();
            } else {
                program.asks = Some(joined(&args, say));
                program.claude(&args);
            }
        }
    }
    ExitCode::SUCCESS
}

/// Listen on `port` once `file` names another, and pass on what comes to either.
fn relayed(port: &str, file: &Path) {
    let to: u16 = loop {
        if let Ok(to) = std::fs::read_to_string(file) {
            break to.trim().parse().expect("a port");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let port: u16 = port.parse().expect("a port");
    let listener = TcpListener::bind(("127.0.0.1", port)).expect("the port is free");
    for here in listener.incoming().map_while(Result::ok) {
        let there = TcpStream::connect(("127.0.0.1", to)).expect("the test listens");
        for (from, into) in [(&here, &there), (&there, &here)] {
            let mut from = from.try_clone().expect("a second handle");
            let mut into = into.try_clone().expect("a second handle");
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut from, &mut into);
                let _ = into.shutdown(Shutdown::Write);
            });
        }
    }
}

fn note_call(folder: &Path, args: &[String]) {
    let env: serde_json::Map<String, Value> = std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .map(|(name, value)| (name, value.into()))
        .collect();
    let call = json!({ "args": args, "env": env, "pid": std::process::id() });
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.join("calls.jsonl"));
    file.and_then(|mut file| file.write_all(format!("{call}\n").as_bytes()))
        .expect("the call is noted");
}

enum Heard {
    Line(Value),
    /// From the server that its questions go to.
    Server(Value),
}

fn listen(
    from: impl std::io::Read + Send + 'static,
    say: Sender<Heard>,
    kind: impl Fn(Value) -> Heard + Send + 'static,
) {
    std::thread::spawn(move || {
        for line in BufReader::new(from).lines().map_while(Result::ok) {
            let line = serde_json::from_str(&line).expect("a line of JSON");
            if say.send(kind(line)).is_err() {
                return;
            }
        }
    });
}

/// Start the server that `--mcp-config` names, as the real one does.
fn joined(args: &[String], say: Sender<Heard>) -> Child {
    let at = args.iter().position(|arg| arg == "--mcp-config");
    let config = &args[at.expect("a server for its questions") + 1];
    let config: Value = serde_json::from_str(config).expect("the servers as JSON");
    let server = &config["mcpServers"]["servo"];
    let words = server["args"].as_array().expect("its arguments");
    let mut server = Command::new(server["command"].as_str().expect("its command"))
        .args(words.iter().filter_map(Value::as_str))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the server starts");
    listen(
        server.stdout.take().expect("its output"),
        say,
        Heard::Server,
    );
    server
}

fn put(line: &Value) {
    println!("{line}");
}

/// What a task wants.
enum Wanted {
    Ask(String),
    Run(String),
    Wait,
    Limit,
    Die,
    Garble,
    Answer,
}

fn wanted(text: &str) -> Wanted {
    let found = text.lines().find_map(|line| {
        let of = |word: &str| line.strip_prefix(word).map(|rest| rest.trim().to_owned());
        of("ask:")
            .map(Wanted::Ask)
            .or_else(|| of("run:").map(Wanted::Run))
            .or(match line {
                "wait" => Some(Wanted::Wait),
                "limit" => Some(Wanted::Limit),
                "die" => Some(Wanted::Die),
                "garble" => Some(Wanted::Garble),
                _ => None,
            })
    });
    found.unwrap_or(Wanted::Answer)
}

struct Program {
    folder: PathBuf,
    cwd: PathBuf,
    heard: Receiver<Heard>,
    asks: Option<Child>,
    session: String,
    calls: usize,
}

impl Program {
    /// The next line of its input. Once that is closed, it is done.
    fn line(&self) -> Value {
        loop {
            match self.heard.recv() {
                Ok(Heard::Line(line)) => return line,
                Ok(Heard::Server(_)) => {}
                Err(_) => std::process::exit(0),
            }
        }
    }

    /// Begin a conversation, or go on with `known`. It is `false` for one that there is not.
    fn open(&mut self, known: Option<&str>) -> bool {
        let sessions = self.folder.join("sessions");
        std::fs::create_dir_all(&sessions).expect("a folder for them");
        self.session = match known {
            Some(known) => known.to_owned(),
            None => format!("stand-in-{}", std::process::id()),
        };
        let file = sessions.join(&self.session);
        known.is_none() && std::fs::write(&file, "").is_ok() || file.is_file()
    }

    /// Run `command`, and give what it printed with whether it failed.
    fn run(&self, command: &str) -> (String, bool) {
        let ran = Command::new("sh")
            .args(["-c", command])
            .current_dir(&self.cwd)
            .stdin(Stdio::null())
            .output()
            .expect("a shell");
        let output = String::from_utf8_lossy(&ran.stdout).trim_end().to_owned();
        (output, !ran.status.success())
    }

    fn call(&mut self) -> String {
        self.calls += 1;
        format!("call-{}-{}", std::process::id(), self.calls)
    }

    // Claude Code

    fn claude(&mut self, args: &[String]) {
        let resumes = args.iter().position(|arg| arg == "--resume");
        let known = resumes.map(|at| args[at + 1].clone());
        if !self.open(known.as_deref()) {
            put(&json!({
                "type": "result", "is_error": true, "result": "",
                "errors": [format!("No conversation found with session ID: {}", self.session)],
            }));
            std::process::exit(1);
        }
        loop {
            let message = self.line();
            put(&json!({ "type": "system", "subtype": "init", "session_id": self.session }));
            self.claude_does(&message);
        }
    }

    fn claude_says(&self, block: Value) {
        put(&json!({
            "type": "assistant", "session_id": self.session, "parent_tool_use_id": null,
            "message": { "role": "assistant", "content": [block] },
        }));
    }

    fn claude_does(&mut self, message: &Value) {
        let said = |message: &Value| {
            let text = message["message"]["content"].as_str();
            text.expect("a message").to_owned()
        };
        let text = said(message);
        let mut answered = vec![message["uuid"].clone()];
        let answer = match wanted(&text) {
            Wanted::Ask(command) => self.claude_runs(&command, true),
            Wanted::Run(command) => self.claude_runs(&command, false),
            Wanted::Wait => {
                self.claude_says(json!({ "type": "text", "text": "I wait" }));
                let more = self.line();
                answered.push(more["uuid"].clone());
                format!("then: {}", said(&more))
            }
            Wanted::Limit => {
                put(&json!({
                    "type": "rate_limit_event",
                    "rate_limit_info": { "status": "rejected", "resetsAt": 4_102_444_800_u64 },
                }));
                put(&json!({
                    "type": "result", "is_error": true, "api_error_status": 429,
                    "session_id": self.session, "result": "You've hit your limit",
                }));
                std::process::exit(1);
            }
            Wanted::Die => {
                eprintln!("the stand-in fell over");
                std::process::exit(3);
            }
            Wanted::Garble => {
                println!("what is this");
                return;
            }
            Wanted::Answer => format!("did: {}", text.lines().last().unwrap_or_default()),
        };
        self.claude_says(json!({ "type": "text", "text": answer }));
        put(&json!({
            "type": "result", "is_error": false, "session_id": self.session, "result": answer,
            "usage": { "input_tokens": 1000, "output_tokens": 50 },
            "user_message_uuids": answered,
        }));
    }

    fn claude_runs(&mut self, command: &str, asks: bool) -> String {
        let id = self.call();
        let input = json!({ "command": command, "description": "Do the work" });
        self.claude_says(json!({
            "type": "tool_use", "id": id, "name": "Bash", "input": input.clone(),
        }));
        let refused = asks.then(|| self.claude_asks(&input)).flatten();
        let (output, failed) = match &refused {
            Some(why) => (why.clone(), true),
            None => self.run(command),
        };
        put(&json!({
            "type": "user", "session_id": self.session, "parent_tool_use_id": null,
            "message": { "role": "user", "content": [{
                "type": "tool_result", "tool_use_id": id, "content": output, "is_error": failed,
            }] },
        }));
        match refused {
            Some(why) => format!("refused: {why}"),
            None => format!("ran: {output}"),
        }
    }

    /// Why it may not use its shell with `input`, or nothing when it may.
    fn claude_asks(&mut self, input: &Value) -> Option<String> {
        let server = self.asks.as_ref().and_then(|server| server.stdin.as_ref());
        let mut server = server.expect("the server");
        let call = json!({
            "jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": { "name": "ask", "arguments": { "tool_name": "Bash", "input": input } },
        });
        writeln!(server, "{call}").expect("the server listens");
        loop {
            let said = match self.heard.recv() {
                Ok(Heard::Server(said)) => said,
                Ok(Heard::Line(_)) => continue,
                Err(_) => std::process::exit(0),
            };
            if said["id"] == 7 {
                let answer = said["result"]["content"][0]["text"].as_str();
                let answer: Value =
                    serde_json::from_str(answer.expect("an answer")).expect("as JSON");
                let why = answer["message"].as_str().map(str::to_owned);
                return (answer["behavior"] != "allow").then(|| why.unwrap_or_default());
            }
        }
    }

    // Codex

    fn codex(&mut self) {
        loop {
            let request = self.line();
            let (id, params) = (&request["id"], &request["params"]);
            let reply = |result: Value| put(&json!({ "id": id, "result": result }));
            match request["method"].as_str() {
                Some("initialize") => reply(json!({ "userAgent": "stand-in" })),
                Some("config/read") => reply(json!({ "config": {}, "layers": [] })),
                Some(method @ ("thread/start" | "thread/resume")) => {
                    let known = params["threadId"].as_str();
                    if self.open(known.filter(|_| method == "thread/resume")) {
                        reply(json!({ "thread": { "id": self.session } }));
                    } else {
                        let error = json!({ "code": -32600, "message": "no rollout found" });
                        put(&json!({ "id": id, "error": error }));
                    }
                }
                Some("turn/start") => {
                    let turn = self.call();
                    reply(json!({ "turn": { "id": turn } }));
                    self.codex_notes("turn/started", json!({ "turn": { "id": turn } }));
                    let inputs = params["input"].as_array().expect("its input");
                    let texts: Vec<&str> =
                        inputs.iter().filter_map(|it| it["text"].as_str()).collect();
                    self.codex_does(&texts.join("\n"), &turn);
                }
                _ => {}
            }
        }
    }

    fn codex_notes(&self, method: &str, mut params: Value) {
        params["threadId"] = json!(self.session);
        put(&json!({ "method": method, "params": params }));
    }

    fn codex_says(&mut self, text: &str) {
        let item = json!({ "id": self.call(), "type": "agentMessage", "text": text });
        self.codex_notes("item/completed", json!({ "item": item }));
    }

    /// What the turn is steered with next.
    fn codex_steered(&self) -> String {
        loop {
            let request = self.line();
            if request["method"] == "turn/steer" {
                put(&json!({ "id": request["id"], "result": {} }));
                let text = request["params"]["input"][0]["text"].as_str();
                return text.expect("a text").to_owned();
            }
        }
    }

    fn codex_does(&mut self, text: &str, turn: &str) {
        let answer = match wanted(text) {
            Wanted::Ask(command) => self.codex_runs(&command, true),
            Wanted::Run(command) => self.codex_runs(&command, false),
            Wanted::Wait => {
                self.codex_says("I wait");
                format!("then: {}", self.codex_steered())
            }
            Wanted::Limit => {
                let error = json!({
                    "message": "You've hit your usage limit",
                    "codexErrorInfo": "usageLimitExceeded",
                });
                let window = json!({ "usedPercent": 100, "resetsAt": 4_102_444_800_u64 });
                let limits = json!({ "rateLimits": { "primary": window } });
                put(&json!({ "method": "account/rateLimits/updated", "params": limits }));
                let turn = json!({ "id": turn, "status": "failed", "error": error });
                return self.codex_notes("turn/completed", json!({ "turn": turn }));
            }
            Wanted::Die => {
                eprintln!("the stand-in fell over");
                std::process::exit(3);
            }
            Wanted::Garble => {
                println!("what is this");
                return;
            }
            Wanted::Answer => format!("did: {}", text.lines().last().unwrap_or_default()),
        };
        self.codex_says(&answer);
        let used = json!({ "last": { "inputTokens": 1000, "outputTokens": 50 } });
        self.codex_notes("thread/tokenUsage/updated", json!({ "tokenUsage": used }));
        let turn = json!({ "id": turn, "status": "completed" });
        self.codex_notes("turn/completed", json!({ "turn": turn }));
    }

    fn codex_runs(&mut self, command: &str, asks: bool) -> String {
        let id = self.call();
        let shown = format!("/bin/sh -lc '{command}'");
        let mut item = json!({ "id": id, "type": "commandExecution", "command": shown });
        self.codex_notes("item/started", json!({ "item": item }));
        let mut refused = None;
        if asks {
            put(&json!({
                "id": 99, "method": "item/commandExecution/requestApproval",
                "params": { "threadId": self.session, "itemId": id, "command": shown,
                            "reason": "Do the work" },
            }));
            let answer = loop {
                let line = self.line();
                if line["id"] == 99 && line["method"].is_null() {
                    break line["result"]["decision"].clone();
                }
            };
            if answer != "accept" {
                refused = Some(self.codex_steered());
            }
        }
        let (output, failed) = match &refused {
            Some(_) => (String::new(), true),
            None => self.run(command),
        };
        item["aggregatedOutput"] = json!(output);
        item["status"] = json!(match (&refused, failed) {
            (Some(_), _) => "declined",
            (None, true) => "failed",
            (None, false) => "completed",
        });
        self.codex_notes("item/completed", json!({ "item": item }));
        match refused {
            Some(why) => format!("refused: {why}"),
            None => format!("ran: {output}"),
        }
    }
}

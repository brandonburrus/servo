//! What tests of agents share: replies for one session among several, a workspace to
//! run `servo` in, and what a request or a log says.

use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use serde_json::{Value, json};

use super::harness;
use super::mock::Mock;
use super::scenario::{Reply, ToolCall};
use super::screen::Screen;

/// A reply that ends its turn with `text`.
#[must_use]
pub fn says(text: &str) -> Reply {
    Reply {
        text: Some(text.to_owned()),
        ..Reply::default()
    }
}

/// A reply that runs `command` in one `bash` call.
#[must_use]
pub fn runs(command: &str) -> Reply {
    Reply {
        tool_calls: vec![ToolCall {
            name: "bash".to_owned(),
            arguments: json!({"command": command, "description": "work with an agent"}),
        }],
        ..Reply::default()
    }
}

/// The same with a timeout of its own, in seconds.
#[must_use]
pub fn runs_within(seconds: u64, command: &str) -> Reply {
    let mut reply = runs(command);
    reply.tool_calls[0].arguments["timeout"] = json!(seconds);
    reply
}

/// Ends a command that started agents once none of them has work left.
pub const UNTIL_DONE: &str = "while agent list | grep -Eq 'queued|running'; do sleep 0.05; done";

/// `command`, where `ask` starts an agent and waits until that one has ended. Its answer
/// is then in the session's next request, so the number and the order of the requests are
/// certain. It exits as `agent start` does.
#[must_use]
pub fn asking(command: &str) -> String {
    format!(
        "ask() {{\n\
         id=$(agent start \"$@\") || return\n\
         while agent list | grep \"^$id[[:space:]]\" | grep -Eq 'queued|running'; do sleep 0.05; done\n\
         }}\n\
         {command}"
    )
}

/// A reply that runs [`asking`] in one `bash` call.
#[must_use]
pub fn asks(command: &str) -> Reply {
    runs(&asking(command))
}

/// A reply that outlasts any test, for a session that is stopped while it waits.
#[must_use]
pub fn never() -> Reply {
    Reply {
        delay_ms: 120_000,
        ..Reply::default()
    }
}

/// A command line with which an agent commits all of its work, as nobody does for it.
pub const COMMIT: &str = "git add --all && git -c user.name=Agent \
                          -c user.email=agent@example.invalid commit --quiet -m work";

/// `reply`, for the session that was given `task` and no other. An agent and the
/// session that started it ask at the same time, so a script for more than one of
/// them says whose each reply is.
#[must_use]
pub fn to(task: &str, reply: Reply) -> Reply {
    Reply {
        to: Some(task.to_owned()),
        ..reply
    }
}

/// `reply`, held back until `count` requests have arrived in all.
#[must_use]
pub fn after(count: usize, reply: Reply) -> Reply {
    Reply {
        after_requests: count,
        ..reply
    }
}

/// Wait until `holds`, looking again every few milliseconds.
///
/// # Panics
///
/// If it does not within twenty seconds. The message says `what` was waited for.
pub fn wait_until(what: &str, mut holds: impl FnMut() -> bool) {
    let give_up = Instant::now() + Duration::from_secs(20);
    while !holds() {
        assert!(Instant::now() < give_up, "waited in vain for this: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A `servo` that is still running. One a test is done with is killed.
#[derive(Debug)]
pub struct Running(Child);

impl Running {
    /// The id of its process.
    #[must_use]
    pub fn pid(&self) -> u32 {
        self.0.id()
    }

    /// End it with `SIGKILL`, so that it settles nothing.
    pub fn kill(self) {
        drop(self);
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// How long a person takes at least from what they see to the key they press.
const REACTION: Duration = Duration::from_millis(250);

/// `servo` in a terminal, for what only a person at one sees or does. It is killed
/// when a test is done with it.
pub struct Terminal {
    servo: Box<dyn portable_pty::Child + Send + Sync>,
    keys: Arc<Mutex<Box<dyn Write + Send>>>,
    screen: Arc<Mutex<Screen>>,
    /// The terminal goes away with this.
    _master: Box<dyn portable_pty::MasterPty + Send>,
    _hosts: harness::Hosts,
}

impl Terminal {
    /// Run `command` in a terminal of its own.
    ///
    /// # Panics
    ///
    /// If it does not start.
    #[must_use]
    pub fn start(command: &Command) -> Self {
        let build = Path::new(command.get_program()).file_name();
        let build = build.and_then(OsStr::to_str).expect("a build of servo");
        let (program, set) = harness::in_a_terminal(build);
        Self::running(&program, set, command)
    }

    /// The same with the very program that `command` names, for a test in which the terminal
    /// puts another one in its place. It has to be a build of `servo-fixture`.
    ///
    /// # Panics
    ///
    /// If it does not start.
    #[must_use]
    pub fn start_installed(command: &Command) -> Self {
        let program = Path::new(command.get_program());
        Self::running(program, ("FIXTURE_PLAIN", "1"), command)
    }

    fn running(program: &Path, (name, value): (&str, &str), command: &Command) -> Self {
        let (rows, cols) = (40, 120);
        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("a terminal");
        let mut inside = CommandBuilder::new(program);
        inside.args(command.get_args());
        inside.cwd(command.get_current_dir().expect("a directory"));
        inside.env_clear();
        for (name, value) in command.get_envs() {
            inside.env(name, value.unwrap_or_default());
        }
        inside.env("TERM", "xterm-256color");
        inside.env(name, value);
        let hosts = harness::Hosts::of(|name| inside.get_env(name).map(ToOwned::to_owned));
        let servo = pair.slave.spawn_command(inside).expect("servo starts");
        let mut written = pair.master.try_clone_reader().expect("a reader");
        let screen = Arc::new(Mutex::new(Screen::new(cols.into(), rows.into())));
        let shown = Arc::clone(&screen);
        let keys = Arc::new(Mutex::new(pair.master.take_writer().expect("a keyboard")));
        let answering = Arc::clone(&keys);
        std::thread::spawn(move || {
            let (mut buffer, mut held) = ([0; 4096], Vec::new());
            while let Ok(read @ 1..) = written.read(&mut buffer) {
                held.extend_from_slice(&buffer[..read]);
                // A read can end inside a character, whose rest is in the next one.
                let whole = match std::str::from_utf8(&held) {
                    Err(error) if error.error_len().is_none() => error.valid_up_to(),
                    _ => held.len(),
                };
                let text: Vec<u8> = held.drain(..whole).collect();
                let text = String::from_utf8_lossy(&text);
                // Every terminal says what it is when it is asked, and Servo reads no key
                // until it has.
                if text.contains("\u{1b}[?u") {
                    let _ = locked(&answering).write_all(b"\x1b[?62c");
                }
                locked(&shown).feed(&text);
            }
        });
        Self {
            servo,
            keys,
            screen,
            _master: pair.master,
            _hosts: hosts,
        }
    }

    /// What the screen shows.
    #[must_use]
    pub fn text(&self) -> String {
        locked(&self.screen).text()
    }

    /// Whether the marked row starts with `words`.
    #[must_use]
    pub fn selects(&self, words: &str) -> bool {
        locked(&self.screen).selects(words)
    }

    /// Wait until the screen shows `wanted`.
    ///
    /// # Panics
    ///
    /// If it never does. The message says what it shows.
    pub fn wait_for(&self, wanted: &str) {
        self.wait_until(wanted, |screen| screen.text().contains(wanted));
    }

    /// Wait until nothing on the screen says `unwanted`.
    ///
    /// # Panics
    ///
    /// If it stays.
    pub fn wait_until_gone(&self, unwanted: &str) {
        self.wait_until(&format!("the screen without {unwanted}"), |screen| {
            !screen.text().contains(unwanted)
        });
    }

    fn wait_until(&self, wanted: &str, shown: impl Fn(&Screen) -> bool) {
        let give_up = Instant::now() + Duration::from_secs(20);
        while !shown(&locked(&self.screen)) {
            assert!(
                Instant::now() < give_up,
                "the screen never showed {wanted:?}:\n{}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Type `line` and press Enter.
    ///
    /// # Panics
    ///
    /// If the terminal is gone.
    pub fn enter(&mut self, line: &str) {
        let mut keys = locked(&self.keys);
        keys.write_all(format!("{line}\r").as_bytes())
            .and_then(|()| keys.flush())
            .expect("the terminal takes keys");
    }

    /// Send `keys` as they are, with no Enter after them, as a person who has seen what is on
    /// the screen. A key that comes with the first frame of a page was typed at what was
    /// there before it, so Servo gives it to that.
    ///
    /// # Panics
    ///
    /// If the terminal is gone.
    pub fn press(&mut self, keys: &str) {
        std::thread::sleep(REACTION);
        let mut keyboard = locked(&self.keys);
        keyboard
            .write_all(keys.as_bytes())
            .and_then(|()| keyboard.flush())
            .expect("the terminal takes keys");
    }

    /// Wait until the process ends of its own accord.
    ///
    /// # Panics
    ///
    /// If it never does.
    pub fn wait_to_end(&mut self) {
        let give_up = Instant::now() + Duration::from_secs(20);
        while self.servo.try_wait().expect("its state").is_none() {
            assert!(
                Instant::now() < give_up,
                "it is still open:\n{}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// End it with `SIGKILL`, so that it settles nothing.
    pub fn kill(self) {
        drop(self);
    }
}

impl std::fmt::Debug for Terminal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Terminal")
            .field("text", &self.text())
            .finish_non_exhaustive()
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // The crate's own `kill` asks with a hangup first, which Servo answers by
        // settling what it has.
        if let Some(pid) = self.servo.process_id() {
            let _ = Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .status();
        }
        let _ = self.servo.wait();
    }
}

fn locked<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A home of its own and a project beside it. The home is the user's and Servo's both.
#[derive(Debug)]
pub struct Workspace {
    _scratch: tempfile::TempDir,
    pub home: PathBuf,
    pub project: PathBuf,
}

impl Default for Workspace {
    fn default() -> Self {
        Self::new()
    }
}

impl Workspace {
    /// A project that is an ordinary directory.
    ///
    /// # Panics
    ///
    /// If the scratch directory cannot be made.
    #[must_use]
    pub fn new() -> Self {
        Self::at(tempfile::TempDir::new().expect("a scratch directory"))
    }

    fn at(scratch: tempfile::TempDir) -> Self {
        let base = scratch.path().canonicalize().expect("a canonical scratch");
        let (home, project) = (base.join("home"), base.join("project"));
        for directory in [&home, &project] {
            std::fs::create_dir_all(directory).expect("a directory");
        }
        Self {
            _scratch: scratch,
            home,
            project,
        }
    }

    /// A project that is a git repository with one commit, which holds `README`.
    #[must_use]
    pub fn repo() -> Self {
        Self::new().committed()
    }

    /// The same below `parent`. The sandbox grants nothing in the system's temporary
    /// directories, so a test of what is granted needs its files somewhere else.
    ///
    /// # Panics
    ///
    /// If the scratch directory cannot be made.
    #[must_use]
    pub fn repo_in(parent: &Path) -> Self {
        // A machine that runs packed tests has no build directory yet.
        std::fs::create_dir_all(parent).expect("a build directory");
        Self::at(tempfile::TempDir::new_in(parent).expect("a scratch directory")).committed()
    }

    fn committed(self) -> Self {
        self.git(&["init", "--quiet", "--initial-branch=main"]);
        self.write("README", "hello\n");
        self.git(&["add", "README"]);
        self.git(&["commit", "--quiet", "-m", "first"]);
        self
    }

    /// Write `text` to `path` in the project, making its directories.
    ///
    /// # Panics
    ///
    /// If it cannot be written.
    pub fn write(&self, path: &str, text: &str) {
        write(&self.project.join(path), text);
    }

    /// Write a definition called `name` to the home, with more `fields` as YAML lines.
    ///
    /// # Panics
    ///
    /// If it cannot be written.
    pub fn define(&self, name: &str, fields: &str, instructions: &str) {
        let text = format!(
            "---\nname: {name}\ndescription: The {name} definition.\n{fields}---\n{instructions}\n"
        );
        write(&self.home.join(format!("agents/{name}.md")), &text);
    }

    /// Make `config` the user's own.
    ///
    /// # Panics
    ///
    /// If it cannot be written.
    pub fn configure(&self, config: &Value) {
        write(&self.home.join("config.json"), &config.to_string());
    }

    /// `git <args>` in the project, and what it printed.
    ///
    /// # Panics
    ///
    /// If git fails.
    pub fn git(&self, args: &[&str]) -> String {
        git(&self.project, args)
    }

    /// Where the worktree of the agent called `label` is, while it has one.
    #[must_use]
    pub fn worktree(&self, label: &str) -> PathBuf {
        self.home.join("worktrees/project/agents").join(label)
    }

    /// `path` as a person is shown it, with `~` for the home.
    #[must_use]
    pub fn shown(&self, path: &Path) -> String {
        match path.strip_prefix(&self.home) {
            Ok(below) => format!("~/{}", below.display()),
            Err(_) => path.display().to_string(),
        }
    }

    /// The `servo` binary in the project, ready for its arguments.
    #[must_use]
    pub fn command(&self, mock: &Mock) -> Command {
        self.command_for("servo", mock)
    }

    /// The same for another build of it, such as `servo-fixture`, whose plugin has
    /// commands `servo` does not.
    #[must_use]
    pub fn command_for(&self, binary: &str, mock: &Mock) -> Command {
        let mut command = harness::command_for(binary, &self.project, &mock.base_url());
        command
            .env("HOME", &self.home)
            .env("SERVO_HOME", &self.home)
            .stdin(Stdio::null());
        command
    }

    /// `servo <args>` in the project, however it exits.
    ///
    /// # Panics
    ///
    /// If it cannot run, or a request was not what the script expected.
    pub fn servo(&self, mock: &Mock, args: &[&str]) -> Output {
        let output = self.command(mock).args(args).output().expect("servo runs");
        assert!(mock.failures().is_empty(), "{:?}", mock.failures());
        output
    }

    /// The same for one that has to exit with 0.
    ///
    /// # Panics
    ///
    /// Where [`servo`](Self::servo) does, and on another exit code.
    pub fn succeeds(&self, mock: &Mock, args: &[&str]) -> Output {
        let output = self.servo(mock, args);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        output
    }

    /// The same, left running.
    ///
    /// # Panics
    ///
    /// If it cannot be started.
    #[must_use]
    pub fn spawn(&self, mock: &Mock, args: &[&str]) -> Running {
        let mut command = self.command(mock);
        command
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        Running(command.spawn().expect("servo starts"))
    }

    /// `servo <args>` in a terminal, once it has a session.
    ///
    /// # Panics
    ///
    /// If it never is.
    #[must_use]
    pub fn terminal(&self, mock: &Mock, args: &[&str]) -> Terminal {
        let mut command = self.command(mock);
        command.args(args);
        Self::terminal_of(&command)
    }

    /// `command` in a terminal, once it has a session.
    ///
    /// # Panics
    ///
    /// If it never is.
    #[must_use]
    pub fn terminal_of(command: &Command) -> Terminal {
        let terminal = Terminal::start(command);
        terminal.wait_until("a session", Screen::is_ready);
        terminal
    }

    /// Every session's log, each as its records in order. One that is being written is
    /// read up to its last whole line.
    ///
    /// # Panics
    ///
    /// If one cannot be read.
    #[must_use]
    pub fn logs(&self) -> Vec<Vec<Value>> {
        let sessions = match std::fs::read_dir(self.home.join("sessions")) {
            Ok(sessions) => sessions,
            Err(_) => return Vec::new(),
        };
        sessions
            .filter_map(|session| {
                let log = session.expect("a session").path().join("events.jsonl");
                std::fs::read_to_string(log).ok()
            })
            .map(|log| {
                log.split_inclusive('\n')
                    .filter(|line| line.ends_with('\n'))
                    .map(|line| serde_json::from_str(line).expect("a record"))
                    .collect()
            })
            .collect()
    }

    /// The log of the session that was given `task`.
    ///
    /// # Panics
    ///
    /// If there is none.
    #[must_use]
    pub fn log_of(&self, task: &str) -> Vec<Value> {
        self.logs()
            .into_iter()
            .find(|log| {
                log.iter()
                    .find(|record| record["type"] == "user.message")
                    .is_some_and(|record| record.to_string().contains(task))
            })
            .unwrap_or_else(|| panic!("no session was given {task:?}"))
    }

    /// The id of the session that was given `task`.
    ///
    /// # Panics
    ///
    /// Where [`log_of`](Self::log_of) does.
    #[must_use]
    pub fn session_of(&self, task: &str) -> String {
        self.log_of(task)
            .first()
            .and_then(|created| created["session_id"].as_str())
            .expect("a log starts with its session's id")
            .to_owned()
    }
}

/// The types of the records of a log, oldest first.
#[must_use]
pub fn kinds(log: &[Value]) -> Vec<&str> {
    log.iter()
        .filter_map(|record| record["type"].as_str())
        .collect()
}

fn write(path: &Path, text: &str) {
    let directory = path.parent().expect("a file in a directory");
    std::fs::create_dir_all(directory).expect("a directory");
    std::fs::write(path, text).expect("a file");
}

/// `git <args>` in `directory` under none of the person's own config, and what it
/// printed.
///
/// # Panics
///
/// If git fails.
pub fn git(directory: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(directory)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Servo Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Servo Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// The messages a request carries.
///
/// # Panics
///
/// If it carries none.
#[must_use]
pub fn messages(request: &Value) -> &Vec<Value> {
    request["messages"].as_array().expect("messages")
}

/// Whether the system prompt of `request` lists the command `name`.
#[must_use]
pub fn offers(request: &Value, name: &str) -> bool {
    text(&messages(request)[0]).contains(&format!("\n- {name}: "))
}

/// The text of a message, whether it was sent as a string or in parts.
#[must_use]
pub fn text(message: &Value) -> String {
    match &message["content"] {
        Value::String(text) => text.clone(),
        parts => parts
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|part| part["text"].as_str())
            .collect(),
    }
}

/// The text of every message of `request` with this role, oldest first.
#[must_use]
pub fn told(request: &Value, role: &str) -> Vec<String> {
    messages(request)
        .iter()
        .filter(|message| message["role"] == role)
        .map(text)
        .collect()
}

/// What the last `bash` call of `request` printed.
///
/// # Panics
///
/// If no command had run.
#[must_use]
pub fn tool_result(request: &Value) -> String {
    told(request, "tool").pop().expect("a tool result")
}

/// What the first command of the session given `task` printed.
///
/// # Panics
///
/// If it ran none.
#[must_use]
pub fn printed(mock: &Mock, task: &str) -> String {
    let requests = mock.requests_to(task);
    let second = requests
        .get(1)
        .unwrap_or_else(|| panic!("{task:?} ran no command: {requests:?}"));
    tool_result(second)
}

/// The agents `agent list --json` printed somewhere in `output`.
///
/// # Panics
///
/// If a line that opens like an object is not one.
#[must_use]
pub fn listed(output: &str) -> Vec<Value> {
    output
        .lines()
        .filter(|line| line.starts_with('{'))
        .map(|line| serde_json::from_str(line).expect("an agent"))
        .collect()
}

/// What a process wrote to its standard error.
#[must_use]
pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The last message of `request`, before what Servo says once of the command that shows
/// pictures.
///
/// # Panics
///
/// When the request has no message.
#[must_use]
pub fn newest(request: &Value) -> &Value {
    let messages = request["messages"].as_array();
    let is_note = |message: &Value| {
        message["role"] == "developer"
            && (message["content"].as_str())
                .is_some_and(|text| text.starts_with("A picture file was named above."))
    };
    messages
        .and_then(|messages| messages.iter().rfind(|message| !is_note(message)))
        .expect("a request carries messages")
}

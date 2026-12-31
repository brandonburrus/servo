//! Run one scenario against the real binary: start the mock, spawn `servo`,
//! deliver signals, and check what was left behind.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;
use servo_agent_core::host::{HostFiles, ProgramCopies};

use super::mock::Mock;
use super::scenario::{Action, Expect, Name, ProcessExpect, Scenario, Since};

/// The API key a scenario's provider reads from the environment.
pub const API_KEY: &str = "MOCK_API_KEY";

/// How long a file must stay the same size, after every process exited, to show
/// that nothing is still writing to it. Several times the write interval the
/// scenarios use, so a surviving writer always gets a turn to grow it.
const QUIET_MS: Duration = Duration::from_millis(600);

/// Read `scenarios/<name>.yaml` and run it.
///
/// # Panics
///
/// If any assertion the scenario makes does not hold. The panic message names
/// what was expected and what happened, because that is the whole report a
/// failing end-to-end test gets.
pub fn run(name: &str) {
    let scenario = Scenario::load(name);
    for signal in scenario.actions.iter().flat_map(|action| &action.signals) {
        assert!(
            signal.requests.is_none() || matches!(signal.after, Since::Request),
            "scenario `{name}` counts a signal from the start and also from a request count; \
             only `after: request` waits for requests"
        );
    }
    let scratch = tempfile::TempDir::new().expect("a scratch directory for the session");
    let mock = Mock::start(scenario.reply);

    let mut finished = Vec::new();
    let mut problems = Vec::new();
    for (index, action) in scenario.actions.iter().enumerate() {
        finished.push(spawn(action, scratch.path(), &mock));
        // Before the next process starts, which may be the one that stops it.
        if let Some(name) = scenario
            .expect
            .processes
            .get(index)
            .and_then(|process| process.quiet.as_ref())
        {
            problems.extend(check_quiet(
                scratch.path(),
                name,
                &format!("process {} exited", index + 1),
            ));
        }
    }
    let failures = mock.failures();
    let requests = mock.requests().len();

    problems.extend(check(
        &scenario.expect,
        &finished,
        &failures,
        requests,
        scratch.path(),
    ));
    if !problems.is_empty() {
        let report: String = problems
            .iter()
            .map(|problem| format!("\n  - {problem}"))
            .collect();
        panic!("scenario `{name}` failed:{report}");
    }
}

/// One process that has exited.
#[derive(Debug)]
pub struct Finished {
    /// The exit status, as a shell would report it: `128 + signal` on a death.
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Spawn the binary for one action and wait for it, delivering its signals.
fn spawn(action: &Action, cwd: &Path, mock: &Mock) -> Finished {
    write_files(action, cwd);

    let mut command = command_for(&action.bin, cwd, &mock.base_url());
    for name in &action.unset_env {
        command.env_remove(name);
    }
    let mut child = command
        .args(action.run.iter().map(|arg| expand(arg, cwd)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .envs(&action.env)
        .spawn()
        .unwrap_or_else(|error| panic!("spawning servo: {error}"));

    if let Some(mut stdin) = child.stdin.take() {
        if let Some(text) = &action.stdin {
            stdin
                .write_all(text.as_bytes())
                .expect("writing the process's stdin");
        }
        // Closing stdin is how the frontend learns the prompt ended.
        drop(stdin);
    }

    let started = Instant::now();
    let deadline = started + Duration::from_millis(action.wait_ms);
    let mut due = action.signals.iter().collect::<Vec<_>>();
    due.sort_by_key(|signal| signal.after_ms);

    let mut delivered = 0;
    let mut anchor = None;
    loop {
        if child
            .try_wait()
            .expect("asking the process for its status")
            .is_some()
        {
            break;
        }
        while let Some(signal) = due.get(delivered) {
            let from = match signal.after {
                Since::Start => started,
                Since::Request => match anchor {
                    Some(anchored) => anchored,
                    None if mock.received() < signal.requests.unwrap_or(1) => break,
                    None => *anchor.insert(Instant::now()),
                },
            };
            if u128::from(signal.after_ms) > from.elapsed().as_millis() {
                break;
            }
            deliver(&mut child, signal.signal);
            delivered += 1;
            anchor = None;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "servo {} did not exit within {}ms; it was killed",
                action.run.join(" "),
                action.wait_ms
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    let output = child
        .wait_with_output()
        .expect("collecting the process's output");
    Finished {
        status: status(&output.status),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn deliver(child: &mut Child, signal: Name) {
    let pid = child.id().to_string();
    let flag = match signal {
        Name::Int => "-INT",
        Name::Term => "-TERM",
        Name::Kill => "-KILL",
        Name::Hup => "-HUP",
        Name::Quit => "-QUIT",
    };
    let sent = Command::new("kill")
        .arg(flag)
        .arg(&pid)
        .status()
        .expect("running kill");
    assert!(sent.success(), "kill {flag} {pid} failed");
}

fn status(status: &std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status
            .code()
            .or_else(|| status.signal().map(|signal| 128 + signal))
            .expect("either an exit code or a signal")
    }
    #[cfg(not(unix))]
    {
        status.code().expect("an exit code")
    }
}

/// The command every action runs, which is the real binary in this workspace.
///
/// Public so a test that drives two processes at once — one writing a session
/// while another inspects it — starts both the way a scenario does.
pub fn command(cwd: &Path, base_url: &str) -> Command {
    command_for("servo", cwd, base_url)
}

/// The `sandbox.mode` that holds commands on this system.
pub const SANDBOX: &str = if cfg!(target_os = "macos") {
    "macos"
} else {
    "linux"
};

/// A folder that a command in the sandbox cannot write in, and that a grant can open: outside
/// of the project, of the test's own home, and of the temporary folders.
///
/// # Panics
///
/// If it cannot be made.
#[must_use]
pub fn outside() -> PathBuf {
    if cfg!(target_os = "macos") {
        return PathBuf::from("/Users/Shared");
    }
    let home = std::env::var_os("HOME").expect("a home");
    let folder = PathBuf::from(home).join(".servo-e2e");
    std::fs::create_dir_all(&folder).expect("a folder outside");
    folder.canonicalize().expect("a folder outside")
}

/// Whether Servo holds commands in a sandbox here when nobody chose one. A test of what the
/// sandbox does passes without trying where there is none, unless `SERVO_TEST_BUBBLEWRAP`
/// says that there has to be one.
///
/// # Panics
///
/// If there has to be one and is not.
#[must_use]
pub fn has_sandbox() -> bool {
    static HAS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS.get_or_init(|| {
        let status = command(&std::env::temp_dir(), "")
            .args(["sandbox", "status"])
            .output()
            .expect("servo runs");
        let has = String::from_utf8_lossy(&status.stdout).contains("containment: sandboxed");
        let has_to = std::env::var_os("SERVO_TEST_BUBBLEWRAP").is_some();
        assert!(has || !has_to, "the sandbox has to run here: {status:?}");
        has
    })
}

/// Written by a command into a file for [`process_of`]: who it is, also when commands count
/// their processes apart. Only Linux says where it counts.
pub const WHO: &str = "$$ $(readlink /proc/self/ns/pid)";

/// The process that wrote [`WHO`] or its id alone in `file`, as this computer counts, while it
/// runs in the folder of `file`.
///
/// In the Linux sandbox a command has a count of its own, so the number in the file is one
/// of another process here, or of none.
#[must_use]
pub fn process_of(file: &Path) -> Option<u32> {
    let written = std::fs::read_to_string(file).ok()?;
    let mut written = written.split_whitespace();
    let id: u32 = written.next()?.parse().ok()?;
    let counted_in = written.next();
    if cfg!(target_os = "linux") {
        let folder = std::fs::metadata(file.parent()?).ok()?;
        return std::fs::read_dir("/proc")
            .ok()?
            .flatten()
            .filter_map(|process| process.file_name().to_str()?.parse().ok())
            .find(|pid| {
                let place = std::fs::read_link(format!("/proc/{pid}/ns/pid")).ok();
                let place = place.as_deref().and_then(Path::to_str);
                (counted_in.is_none() || counted_in == place) && is_in(*pid, id, &folder)
            });
    }
    let asked = Command::new("kill")
        .args(["-0", &id.to_string()])
        .stderr(Stdio::null())
        .status();
    asked.is_ok_and(|asked| asked.success()).then_some(id)
}

/// Whether the process `pid` counts itself as `written`, and works in `folder`.
fn is_in(pid: u32, written: u32, folder: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    let own = status
        .lines()
        .find_map(|line| line.strip_prefix("NSpid:"))
        .and_then(|ids| ids.split_whitespace().last()?.parse().ok());
    own == Some(written)
        && std::fs::metadata(format!("/proc/{pid}/cwd"))
            .is_ok_and(|cwd| (cwd.dev(), cwd.ino()) == (folder.dev(), folder.ino()))
}

/// A command for the named binary, for a test that needs the fixture build.
pub fn command_for(name: &str, cwd: &Path, base_url: &str) -> Command {
    let bin = binary(name);
    let existing = path();
    let mut entries = vec![notifiers()];
    if let Some(parent) = bin.parent() {
        entries.push(parent.to_path_buf());
    }
    entries.extend(std::env::split_paths(&existing));
    let path = std::env::join_paths(entries).unwrap_or(existing);
    let mut command = Command::new(bin);
    command
        .current_dir(cwd)
        .env_clear()
        .env("PATH", path)
        .env("HOME", cwd)
        .env("SERVO_MODEL", "mock/scenario")
        .env("SERVO_BASE_URL", base_url)
        .env("SERVO_API_KEY_ENV", API_KEY)
        // No test reaches models.dev: a model the config gives no window is unknown.
        .env("SERVO_MODELS_DEV_URL", "")
        .env(API_KEY, "scenario-key");
    command
}

/// The `PATH` of whoever runs the tests, for a test.
#[must_use]
pub fn path() -> std::ffi::OsString {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let folders = std::env::split_paths(&path).map(without_agents);
    std::env::join_paths(folders).unwrap_or(path)
}

/// `folder`, or one with all that it holds but the programs that can be agents of Servo. A
/// test has the same agents on every machine, and never starts the real ones.
fn without_agents(folder: PathBuf) -> PathBuf {
    const AGENTS: [&str; 2] = ["claude", "codex"];
    if !AGENTS.iter().any(|name| folder.join(name).exists()) {
        return folder;
    }
    // Beside this program, so that the tests that come after find it.
    let changed = folder.metadata().and_then(|it| it.modified()).ok();
    let mut hasher = std::hash::DefaultHasher::new();
    std::hash::Hash::hash(&(&folder, changed), &mut hasher);
    let name = format!("path-{:016x}", std::hash::Hasher::finish(&hasher));
    let shadow = std::env::current_exe()
        .expect("this program")
        .with_file_name(name);
    if !shadow.is_dir() {
        let made = tempfile::tempdir_in(shadow.parent().expect("its folder")).expect("a folder");
        let held = std::fs::read_dir(&folder).into_iter().flatten().flatten();
        for entry in held.filter(|entry| !AGENTS.iter().any(|name| entry.file_name() == *name)) {
            #[cfg(unix)]
            std::os::unix::fs::symlink(entry.path(), made.path().join(entry.file_name()))
                .expect("a link");
        }
        // Another test may have been first with the same.
        let _ = std::fs::rename(made.path(), &shadow);
    }
    shadow
}

#[cfg(unix)]
const NOTIFIED: &str = "#!/bin/sh\nfor argument; do title=$line; line=$argument; done\n\
                        printf '%s: %s\\n' \"$title\" \"$line\" >> \"$HOME/.notified\"\n";
#[cfg(unix)]
const SERVED: &str = "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$HOME/.services\"\n\
                      case $1 in print) echo 'state = running' ;; *) echo active ;; esac\n";

/// Answers as `gh` does, with the files that a test put in `$HOME/.hub`. Without that folder
/// it has no login.
#[cfg(unix)]
const HUB: &str = "#!/bin/sh\n\
                   if ! test -d \"$HOME/.hub\"; then echo 'run: gh auth login' >&2; exit 4; fi\n\
                   case \"$*\" in\n\
                   *'object(oid:'*) cat \"$HOME/.hub/checks\" ;;\n\
                   *graphql*) cat \"$HOME/.hub/search\" ;;\n\
                   *) echo 'gh: Not Found (HTTP 404)' >&2; exit 1 ;;\n\
                   esac\n";

/// A folder with the programs that show a notification of the system, which only write it
/// down in [`notified`], those that run services, which only write down in [`services`] what
/// they are asked, and a `gh` that has the login of nobody. It comes first on the `PATH` of everything a test starts, or a
/// session that nobody shows would put something on the screen of whoever runs the tests.
pub fn notifiers() -> PathBuf {
    let this = std::env::current_exe().expect("this program");
    let folder = this.with_file_name("notifiers");
    std::fs::create_dir_all(&folder).expect("a folder");
    #[cfg(unix)]
    for (name, record) in [
        ("osascript", NOTIFIED),
        ("notify-send", NOTIFIED),
        ("systemctl", SERVED),
        ("launchctl", SERVED),
        ("gh", HUB),
    ] {
        use std::os::unix::fs::PermissionsExt;
        let program = folder.join(name);
        if std::fs::read_to_string(&program).is_ok_and(|content| content == record) {
            continue;
        }
        // Another test may be about to run it, so it is there whole or not at all.
        let new = folder.join(format!("{name}.{}", std::process::id()));
        std::fs::write(&new, record).expect("write");
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).expect("a mode");
        std::fs::rename(&new, &program).expect("rename");
    }
    folder
}

/// The notifications that were shown to the owner of `home`, each as `title: line`.
pub fn notified(home: &Path) -> Vec<String> {
    let shown = std::fs::read_to_string(home.join(".notified")).unwrap_or_default();
    shown.lines().map(str::to_owned).collect()
}

/// What the system was asked about the services of the owner of `home`, one line each.
pub fn services(home: &Path) -> Vec<String> {
    let asked = std::fs::read_to_string(home.join(".services")).unwrap_or_default();
    asked.lines().map(str::to_owned).collect()
}

/// Make `servo_home` one that `program` was used in before, with a host.
///
/// macOS checks a program that it has not run yet for some seconds, one at a time, when the
/// program is as large as a debug build. The copy that a host runs from is new in each home,
/// and so is a program that a test installs, so tests that start together would wait for each
/// other's.
pub fn used_before(servo_home: &Path, program: &Path) {
    let copies = ProgramCopies::new(servo_home);
    let copy = copies.prepare(program, env!("CARGO_PKG_VERSION"));
    let copy = copy.expect("a copy");
    for program in [program, copy.path()] {
        let ran = Command::new(program).arg("--version").output();
        assert!(ran.expect("it runs").status.success());
    }
}

/// The program to start in a terminal where a test asks for the build `name`, and a variable
/// to set for it. It is always the test build, told to leave its plugin out where the test
/// asks for the one that ships.
///
/// Each session of a terminal has a process of its own, and the shipped build starts that
/// from a copy of itself in the Servo home. Every test has a new home, so on macOS each would
/// wait for the check that [`used_before`] is about. The suite `hosts` has the flows with a
/// copy, and one of the shipped build.
///
/// # Panics
///
/// If it is no build of `servo`.
#[must_use]
pub fn in_a_terminal(name: &str) -> (PathBuf, (&'static str, &'static str)) {
    let plain = match name {
        "servo" => "1",
        "servo-fixture" => "",
        other => panic!("{other} has no terminal"),
    };
    (binary("servo-fixture"), ("FIXTURE_PLAIN", plain))
}

/// The processes of the sessions in one Servo home. Dropping this kills those that are left,
/// since a session goes on without the terminal that a test is done with.
#[derive(Debug)]
pub struct Hosts(PathBuf);

impl Hosts {
    /// Those of a program that has `variable` as its environment.
    ///
    /// # Panics
    ///
    /// If it has no home.
    pub fn of(variable: impl Fn(&str) -> Option<OsString>) -> Self {
        Self(match variable("SERVO_HOME") {
            Some(home) => PathBuf::from(home),
            None => Path::new(&variable("HOME").expect("a home")).join(".servo"),
        })
    }

    /// Kill each of them, as a crash would.
    pub fn kill(&self) {
        for host in HostFiles::new(&self.0).list().unwrap_or_default().hosts {
            let _ = Command::new("kill")
                .args(["-KILL", &host.pid.to_string()])
                .stderr(Stdio::null())
                .status();
        }
    }
}

impl Drop for Hosts {
    fn drop(&mut self) {
        self.kill();
    }
}

/// The MCP stdio fixture server, an example of the plugin crate rather than a
/// binary of this one, so it lives under `target/<profile>/examples`.
pub const MCP_FIXTURE: &str = "mcp_fixture";

/// What stands in for Claude Code and Codex.
pub const STAND_IN: &str = "program-stand-in";

/// The binary under test.
///
/// Cargo points `CARGO_BIN_EXE_*` only at a crate's own binaries, so the shared
/// `cargo nextest run` (which builds the workspace) is what puts this here.
/// `SERVO_BIN` overrides the plain binary, `SERVO_FIXTURE_BIN` the fixture
/// build, `SERVO_MCP_FIXTURE_BIN` the MCP fixture server, and `SERVO_STAND_IN_BIN` what
/// stands in for the programs. All four are for a run that only built one package.
pub fn binary(name: &str) -> PathBuf {
    let (override_var, directory, build) = match name {
        "servo" => (
            "SERVO_BIN",
            "debug",
            "cargo build -p servo-agent --bin servo",
        ),
        MCP_FIXTURE => (
            "SERVO_MCP_FIXTURE_BIN",
            "debug/examples",
            "cargo build -p servo-agent-plugin-mcp --example mcp_fixture",
        ),
        STAND_IN => (
            "SERVO_STAND_IN_BIN",
            "debug",
            "cargo build -p servo-agent-e2e --bin program-stand-in",
        ),
        _ => (
            "SERVO_FIXTURE_BIN",
            "debug",
            "cargo build -p servo-agent-e2e --bin servo-fixture",
        ),
    };
    if let Some(path) = std::env::var_os(override_var) {
        return PathBuf::from(path);
    }
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"),
        PathBuf::from,
    );
    let binary = target.join(directory).join(name);
    assert!(
        binary.exists(),
        "{} does not exist; build it first (`{build}`, or run the suite with `task test:e2e`)",
        binary.display()
    );
    binary
}

/// Write and rewrite the files an action needs before its process starts.
fn write_files(action: &Action, cwd: &Path) {
    for (name, contents) in &action.write {
        let path = cwd.join(expand(name, cwd));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .unwrap_or_else(|error| panic!("creating {}: {error}", parent.display()));
        }
        std::fs::write(&path, contents)
            .unwrap_or_else(|error| panic!("writing {}: {error}", path.display()));
    }
    for (name, replace) in &action.replace {
        let path = cwd.join(expand(name, cwd));
        let before = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("reading {}: {error}", path.display()));
        assert!(
            before.contains(&replace.from),
            "{} does not contain {:?}; the scenario injected nothing",
            path.display(),
            replace.from
        );
        std::fs::write(&path, before.replace(&replace.from, &replace.to))
            .unwrap_or_else(|error| panic!("rewriting {}: {error}", path.display()));
    }
}

/// Where `SERVO_HOME` lands: the harness gives every process `HOME=cwd`.
const SESSIONS: &str = ".servo/sessions";

/// The placeholders a scenario can name a session by.
const PLACEHOLDERS: [&str; 4] = ["{session}", "{child}", "{grandchild}", "{fork}"];

/// The placeholder that names a stored session, from its `meta.json`.
///
/// How far below a session someone started it is (`depth`) tells `{session}`,
/// `{child}`, and `{grandchild}` apart, and a fork, which is at depth 0 too but
/// was copied from another session, is the one `{fork}` names. A session at a depth
/// no placeholder names matches none of them.
fn placeholder_of(meta: &serde_json::Value) -> &'static str {
    if !meta["forked_from"].is_null() {
        return "{fork}";
    }
    match meta["depth"].as_u64().unwrap_or(0) {
        0 => "{session}",
        1 => "{child}",
        2 => "{grandchild}",
        _ => "",
    }
}

/// A scenario's file name, argument or expected text, with each placeholder
/// replaced by the one session it names.
///
/// The id is the binary's to choose, so a scenario that needs to reach inside a
/// session, or to say which one a line is about, names it this way: `{session}`
/// is one nothing spawned and nothing copied, `{child}` is one spawned from it,
/// `{grandchild}` one spawned from that, and `{fork}` one `session fork` made. A
/// resume that has to resume a session by id passes it as `--resume={session}`.
/// One, not the newest: a name that promised a session where none exists yet is a
/// mistake to report, not a lookup to guess.
fn expand(name: &str, cwd: &Path) -> String {
    let mut expanded = name.to_owned();
    for placeholder in PLACEHOLDERS {
        if !expanded.contains(placeholder) {
            continue;
        }
        let root = cwd.join(SESSIONS);
        let found: Vec<PathBuf> = std::fs::read_dir(&root)
            .unwrap_or_else(|error| panic!("reading {}: {error}", root.display()))
            .map(|entry| entry.expect("a directory entry").path())
            .filter(|path| path.is_dir())
            .filter(|path| {
                let meta = std::fs::read_to_string(path.join("meta.json"))
                    .ok()
                    .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
                    .unwrap_or_default();
                placeholder_of(&meta) == placeholder
            })
            .collect();
        assert!(
            found.len() == 1,
            "{} holds {} sessions matching {placeholder} in {name:?}, and it names one",
            root.display(),
            found.len()
        );
        expanded = expanded.replace(
            placeholder,
            &found[0]
                .file_name()
                .expect("a directory has a name")
                .to_string_lossy(),
        );
    }
    expanded
}

/// Every problem the scenario's expectations have with what happened.
fn check(
    expect: &Expect,
    finished: &[Finished],
    failures: &[String],
    requests: usize,
    cwd: &Path,
) -> Vec<String> {
    let mut problems: Vec<String> = failures.to_vec();

    if let Some(name) = &expect.quiet {
        problems.extend(check_quiet(cwd, name, "every process exited"));
    }
    problems.extend(check_session_logs(cwd, &expect.session_log_absent));

    if let Some(expected) = expect.requests
        && expected != requests
    {
        problems.push(format!("expected {expected} requests, got {requests}"));
    }

    if expect.processes.len() != finished.len() {
        problems.push(format!(
            "expected {} process expectations, the scenario ran {} processes",
            expect.processes.len(),
            finished.len()
        ));
    }
    for (index, (process, expected)) in finished.iter().zip(&expect.processes).enumerate() {
        problems.extend(check_process(index, process, expected, cwd));
    }

    let events = events(finished);
    let mut from = 0;
    for expected in &expect.events {
        match events[from..].iter().position(|event| {
            event["type"] == expected.kind
                && expected
                    .reason
                    .as_ref()
                    .is_none_or(|reason| event["reason"] == *reason)
                && expected
                    .decision
                    .as_ref()
                    .is_none_or(|decision| event["decision"] == *decision)
        }) {
            Some(offset) => from += offset + 1,
            None => problems.push(format!(
                "no `{}`{} event after {} earlier ones; the log was {}",
                expected.kind,
                expected
                    .reason
                    .as_ref()
                    .map_or_else(String::new, |reason| format!(" with reason `{reason}`")),
                from,
                types(&events),
            )),
        }
    }

    problems
}

/// No file under `.servo/sessions` contains any of the forbidden strings.
fn check_session_logs(cwd: &Path, needles: &[String]) -> Vec<String> {
    if needles.is_empty() || needles.iter().any(String::is_empty) {
        return Vec::new();
    }
    let mut files = Vec::new();
    collect_files(&cwd.join(SESSIONS), &mut files);
    let mut problems = Vec::new();
    for needle in needles {
        let bytes = needle.as_bytes();
        for path in &files {
            let Ok(content) = std::fs::read(path) else {
                continue;
            };
            if content.windows(bytes.len()).any(|window| window == bytes) {
                let shown = path.strip_prefix(cwd).unwrap_or(path);
                problems.push(format!(
                    "session log {} contains {needle:?}, which it must not",
                    shown.display()
                ));
            }
        }
    }
    problems
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, out);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

/// Nothing is writing to `name` any more, as of `since`.
fn check_quiet(cwd: &Path, name: &str, since: &str) -> Vec<String> {
    let path = cwd.join(name);
    let before = match std::fs::metadata(&path) {
        Ok(meta) => meta.len(),
        Err(error) => {
            return vec![format!(
                "`{name}` was never written, so nothing shows the command was stopped: {error}"
            )];
        }
    };
    // Poll rather than sample twice: a writer that writes and truncates between
    // the two samples still gets caught, and a change reports immediately.
    let deadline = Instant::now() + QUIET_MS;
    loop {
        std::thread::sleep(Duration::from_millis(25));
        let after = std::fs::metadata(&path).map_or(before, |meta| meta.len());
        if after != before {
            return vec![format!(
                "`{name}` grew from {before} to {after} bytes after {since}, so a command that outlived its process is still running"
            )];
        }
        if Instant::now() >= deadline {
            return Vec::new();
        }
    }
}

fn check_process(
    index: usize,
    process: &Finished,
    expected: &ProcessExpect,
    cwd: &Path,
) -> Vec<String> {
    let mut problems = Vec::new();
    let which = index + 1;
    if let Some(code) = expected.exit
        && code != process.status
    {
        problems.push(format!(
            "process {which} exited {}, expected {code}; stderr was {:?}",
            process.status, process.stderr
        ));
    }
    for text in expected
        .stdout_contains
        .iter()
        .map(|text| expand(text, cwd))
    {
        if !process.stdout.contains(&text) {
            problems.push(format!(
                "process {which} stdout does not contain {text:?}; it was {:?}",
                process.stdout
            ));
        }
    }
    for text in expected
        .stderr_contains
        .iter()
        .map(|text| expand(text, cwd))
    {
        if !process.stderr.contains(&text) {
            problems.push(format!(
                "process {which} stderr does not contain {text:?}; it was {:?}",
                process.stderr
            ));
        }
    }
    for text in expected.stdout_absent.iter().map(|text| expand(text, cwd)) {
        if process.stdout.contains(&text) {
            problems.push(format!(
                "process {which} stdout contains {text:?}; it was {:?}",
                process.stdout
            ));
        }
    }
    for text in expected.stderr_absent.iter().map(|text| expand(text, cwd)) {
        if process.stderr.contains(&text) {
            problems.push(format!(
                "process {which} stderr contains {text:?}; it was {:?}",
                process.stderr
            ));
        }
    }
    problems
}

/// Every JSON object on stdout, in order, from every process.
fn events(finished: &[Finished]) -> Vec<Value> {
    finished
        .iter()
        .flat_map(|process| process.stdout.lines())
        .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
        .filter(|event| event["type"].is_string())
        .collect()
}

fn types(events: &[Value]) -> String {
    let types: Vec<String> = events
        .iter()
        .map(|event| event["type"].as_str().unwrap_or("?").to_owned())
        .collect();
    format!("[{}]", types.join(", "))
}

/// The `tui` settings of a surface whose title line says the permission mode, such as
/// `Manual permissions`.
pub fn mode_in_the_title_line() -> serde_json::Value {
    serde_json::json!({"components": {"titleline": {
        "right": ["{permission_mode} permissions"],
    }}})
}

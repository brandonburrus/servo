//! `servo update`, the daily look for a newer version, and `servo uninstall`, against a
//! server in the place of GitHub.

#![cfg(unix)]

use std::collections::HashMap;
use std::fs;
use std::net::SocketAddr;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{Terminal, Workspace, never, says, wait_until};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;

const RUNNING: &str = env!("CARGO_PKG_VERSION");
const NEWER: &str = "99.0.0";

/// What the server has. A release is there once it has a page, with files or without.
#[derive(Default)]
struct Site {
    latest: String,
    releases: Vec<String>,
    files: HashMap<String, Vec<u8>>,
    /// Where files are said to be, in place of here.
    elsewhere: Option<String>,
    down: bool,
    slow: Duration,
    asked: Vec<String>,
}

struct GitHub {
    addr: SocketAddr,
    site: Arc<Mutex<Site>>,
}

async fn serve(State(site): State<Arc<Mutex<Site>>>, request: Request) -> Response {
    let agent = request.headers().get(header::USER_AGENT);
    assert_eq!(agent.map(|agent| agent.as_bytes()), Some(&b"servo"[..]));
    let path = request.uri().path().to_owned();
    let (slow, answer) = {
        let mut site = site.lock().expect("the site");
        site.asked.push(format!("{} {path}", request.method()));
        (site.slow, site.answer(&path))
    };
    if path.starts_with("/asset/") {
        tokio::time::sleep(slow).await;
    }
    answer
}

impl Site {
    fn answer(&self, path: &str) -> Response {
        let moved = |to: String| (StatusCode::FOUND, [(header::LOCATION, to)]).into_response();
        let missing = || StatusCode::NOT_FOUND.into_response();
        if self.down {
            return StatusCode::BAD_GATEWAY.into_response();
        }
        if let Some(file) = path.strip_prefix("/asset/") {
            let file = self.files.get(file).cloned();
            return file.map_or_else(missing, |file| file.into_response());
        }
        let Some(page) = path.strip_prefix("/servo/releases/") else {
            return missing();
        };
        if page == "latest" {
            return moved(format!("/servo/releases/tag/v{}", self.latest));
        }
        if let Some(tag) = page.strip_prefix("tag/v") {
            return match self.releases.iter().any(|release| release == tag) {
                true => StatusCode::OK.into_response(),
                false => missing(),
            };
        }
        match page.strip_prefix("download/v") {
            Some(file) if self.files.contains_key(file) => {
                let elsewhere = self.elsewhere.clone().unwrap_or_default();
                moved(format!("{elsewhere}/asset/{file}"))
            }
            _ => missing(),
        }
    }
}

impl GitHub {
    /// One whose newest release is `latest`, with a file for this system.
    fn with(latest: &str) -> Self {
        let site = Arc::new(Mutex::new(Site {
            latest: latest.to_owned(),
            ..Site::default()
        }));
        let (ready, bound) = std::sync::mpsc::channel();
        let serving = Arc::clone(&site);
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a runtime");
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
                let listener = listener.expect("a port");
                ready
                    .send(listener.local_addr().expect("an address"))
                    .expect("the test waits");
                let app = Router::new().fallback(serve).with_state(serving);
                axum::serve(listener, app).await.expect("a server");
            });
        });
        let addr = bound.recv().expect("a server");
        let github = Self { addr, site };
        github.release(latest, &program(latest));
        github
    }

    fn change(&self, change: impl FnOnce(&mut Site)) {
        change(&mut self.site.lock().expect("the site"));
    }

    /// Release `version` with `servo` as its program.
    fn release(&self, version: &str, servo: &str) {
        let scratch = tempfile::tempdir().expect("a folder");
        let write = |name: &str, text: &str| {
            fs::write(scratch.path().join(name), text).expect("a file");
        };
        write("servo", servo);
        write("README.md", "read me");
        write("LICENSE.md", "a license");
        let name = format!("servo-{version}-{}.tar.gz", target());
        let done = Command::new("tar")
            .current_dir(scratch.path())
            .args(["-czf", &name, "servo", "LICENSE.md", "README.md"])
            .status();
        assert!(done.expect("tar runs").success());
        let archive = fs::read(scratch.path().join(&name)).expect("the archive");
        let sums = format!("{}  {name}\n", servo_agent_core::sha256_hex(&archive));
        self.change(|site| {
            site.releases.push(version.to_owned());
            site.files.insert(format!("{version}/{name}"), archive);
            site.files
                .insert(format!("{version}/SHA256SUMS"), sums.into_bytes());
        });
    }

    fn asked(&self) -> Vec<String> {
        self.site.lock().expect("the site").asked.clone()
    }
}

/// A program that says it is servo `version`, and how it was told to open a session.
fn program(version: &str) -> String {
    format!(
        "#!/bin/sh\ncase $1 in\nsession) echo \"{version} opens: $*\"; sleep 60 ;;\n*) echo \
         '{version} ({})' ;;\nesac\n",
        target()
    )
}

/// The target of the build under test, which its version line ends with.
fn target() -> String {
    let binary = harness::binary("servo-fixture");
    let output = Command::new(binary).arg("--version").output();
    let line = String::from_utf8(output.expect("servo runs").stdout).expect("text");
    let (_, target) = line.trim().split_once(" (").expect("a target");
    target.trim_end_matches(')').to_owned()
}

/// A servo that is installed in a folder of its own.
struct Install {
    work: Workspace,
    mock: Mock,
    github: GitHub,
    program: PathBuf,
    /// Servo's home, which the other helpers take to be the person's.
    home: PathBuf,
}

impl Install {
    fn new(github: GitHub) -> Self {
        let work = Workspace::new();
        let bin = work.home.with_file_name("root").join("bin");
        fs::create_dir_all(&bin).expect("a folder");
        let install = Self {
            program: bin.join("servo"),
            home: work.home.clone(),
            work,
            mock: Mock::start(vec![says("hello")]),
            github,
        };
        install.put();
        install
    }

    /// Put the build under test in its place. A second name for the file does, since
    /// nothing writes into it.
    fn put(&self) {
        let _ = fs::remove_file(&self.program);
        let built = harness::binary("servo-fixture");
        if fs::hard_link(&built, &self.program).is_err() {
            fs::copy(&built, &self.program).expect("a copy");
        }
    }

    fn command_at(&self, program: &Path) -> Command {
        let like = self.work.command_for("servo-fixture", &self.mock);
        let mut command = Command::new(program);
        command.env_clear();
        for (name, value) in like.get_envs() {
            command.env(name, value.unwrap_or_default());
        }
        command
            .current_dir(&self.work.project)
            .env("SERVO_HOME", &self.home)
            .env(
                "FIXTURE_RELEASES",
                format!("http://{}/servo", self.github.addr),
            )
            .env(
                "SERVO_SECRETS_TEST_BACKEND",
                self.work.project.join("secrets"),
            )
            .stdin(Stdio::null());
        command
    }

    fn servo(&self, args: &[&str]) -> Output {
        let output = self.command_at(&self.program).args(args).output();
        output.expect("servo runs")
    }

    fn is_new(&self) -> bool {
        fs::read_to_string(&self.program).is_ok_and(|text| text == program(NEWER))
    }

    /// The servo that was there runs as before, and nothing is left beside it.
    fn is_as_it_was(&self) {
        let output = self.servo(&["--version"]);
        assert!(out(&output).starts_with(RUNNING), "{output:?}");
        let folder = self.program.parent().expect("a folder");
        let left: Vec<_> = fs::read_dir(folder)
            .expect("the folder")
            .flatten()
            .collect();
        assert_eq!(left.len(), 1, "{left:?}");
    }
}

fn out(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn err(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// `output` ended with `code` and said `text` on standard error.
fn failed(output: &Output, code: i32, text: &str) {
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    assert!(err(output).contains(text), "{output:?}");
}

#[test]
fn an_update_replaces_the_program_that_a_link_leads_to() {
    let install = Install::new(GitHub::with(NEWER));
    let mode = fs::Permissions::from_mode(0o755);
    let link = install.work.home.join("servo");
    symlink(&install.program, &link).expect("a link");
    let begun = Instant::now();
    let output = install.command_at(&link).arg("update").output();
    let output = output.expect("servo runs");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        out(&output),
        format!("Updated servo {RUNNING} to {NEWER}.\n")
    );
    assert!(
        begun.elapsed() < Duration::from_secs(10),
        "{:?}",
        begun.elapsed()
    );
    assert!(install.is_new());
    let meta = fs::metadata(&install.program).expect("the program");
    assert_eq!(meta.permissions().mode() & 0o777, mode.mode());
    assert!(fs::symlink_metadata(&link).expect("the link").is_symlink());
}

#[test]
fn a_check_says_what_there_is_and_changes_nothing() {
    let install = Install::new(GitHub::with(NEWER));
    let output = install.servo(&["update", "--check"]);
    assert_eq!(output.status.code(), Some(7), "{output:?}");
    assert!(
        out(&output).contains("Update with servo update"),
        "{output:?}"
    );
    let output = install.servo(&["update", "--check", "--json"]);
    assert_eq!(output.status.code(), Some(7), "{output:?}");
    let said: Value = serde_json::from_str(&out(&output)).expect("an object");
    let wanted = json!({
        "current": RUNNING, "latest": NEWER, "update_available": true,
        "installed_by": "release", "updated": false,
    });
    assert_eq!(said, wanted);
    let one = "HEAD /servo/releases/latest";
    assert_eq!(install.github.asked(), [one, one]);
    install.is_as_it_was();

    install
        .github
        .change(|site| site.latest = RUNNING.to_owned());
    for args in [&["update", "--check"][..], &["update"]] {
        let output = install.servo(args);
        assert!(output.status.success(), "{output:?}");
        assert!(out(&output).contains("is the newest version"), "{output:?}");
    }
}

#[test]
fn a_named_version_is_installed_and_an_older_one_asks_first() {
    let install = Install::new(GitHub::with(NEWER));
    let (older, candidate) = ("0.0.1", "99.1.0-rc.1");
    install.github.release(older, &program(older));
    install.github.release(candidate, &program(candidate));

    let output = install.servo(&["update", "--version", older]);
    failed(&output, 2, "--yes");
    let output = install.servo(&["update", "--version", older, "--json"]);
    failed(&output, 2, "--yes");
    let mut asked = install.command_at(&install.program);
    asked.args(["update", "--version", older]);
    let mut terminal = Terminal::start(&asked);
    terminal.wait_for("Install it? [y/N]");
    terminal.enter("n");
    terminal.wait_for("Nothing was changed.");
    install.is_as_it_was();

    let output = install.servo(&["update", "--version", RUNNING]);
    assert!(out(&output).contains("installed already"), "{output:?}");
    let output = install.servo(&["update", "--version", older, "--yes", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let said: Value = serde_json::from_str(&out(&output)).expect("an object");
    assert_eq!(said["updated"], true);
    assert_eq!(said["latest"], NEWER);
    install.put();
    let output = install.servo(&["update", "--version", candidate]);
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn an_update_that_fails_leaves_the_old_program() {
    let install = Install::new(GitHub::with(NEWER));
    let sums = format!("{NEWER}/SHA256SUMS");
    let archive = format!("{NEWER}/servo-{NEWER}-{}.tar.gz", target());
    let good = {
        let site = install.github.site.lock().expect("the site");
        (site.files[&sums].clone(), site.files[&archive].clone())
    };
    let fails = |code, text: &str| {
        failed(&install.servo(&["update"]), code, text);
        install.is_as_it_was();
    };
    let change = |change: &dyn Fn(&mut Site)| install.github.change(|site| change(site));

    change(&|site| {
        site.files
            .insert(archive.clone(), b"something else".to_vec());
    });
    fails(1, "does not match the release's checksum");
    change(&|site| {
        site.files.insert(archive.clone(), good.1.clone());
        site.elsewhere = Some(format!("http://localhost:{}", install.github.addr.port()));
    });
    fails(1, "another site");
    change(&|site| {
        site.elsewhere = None;
        site.down = true;
    });
    fails(1, "GitHub answered 502");
    change(&|site| {
        site.down = false;
        site.files
            .insert(sums.clone(), b"no line for this one\n".to_vec());
    });
    fails(1, "cargo install servo-agent --locked --version 99.0.0");
    change(&|site| {
        site.files.remove(&sums);
    });
    fails(1, "has no file for this system");
    failed(
        &install.servo(&["update", "--version", "98.0.0"]),
        2,
        "there is no release of Servo 98.0.0",
    );
    for (servo, text) in [
        (program("98.0.0"), "says it is"),
        ("#!/bin/sh\nexit 1\n".to_owned(), "does not start"),
    ] {
        install.github.release(NEWER, &servo);
        fails(1, text);
    }
    install.github.release(NEWER, &program(NEWER));
    let nowhere = install
        .command_at(&install.program)
        .env("FIXTURE_RELEASES", "http://127.0.0.1:9/servo")
        .arg("update")
        .output();
    failed(&nowhere.expect("servo runs"), 1, "could not be asked");
    install.is_as_it_was();
}

#[test]
fn an_update_that_is_stopped_leaves_nothing_behind() {
    let install = Install::new(GitHub::with(NEWER));
    install
        .github
        .change(|site| site.slow = Duration::from_secs(30));
    let first = install
        .command_at(&install.program)
        .arg("update")
        .stderr(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .expect("servo starts");
    wait_until("a download", || {
        install
            .github
            .asked()
            .iter()
            .any(|asked| asked.contains("/asset/"))
    });
    failed(&install.servo(&["update"]), 1, "another update is running");
    let killed = Command::new("kill")
        .args(["-INT", &first.id().to_string()])
        .status();
    assert!(killed.expect("kill runs").success());
    let ended = first.wait_with_output().expect("it ends");
    failed(&ended, 130, "before anything was changed");
    install.is_as_it_was();
    install.github.change(|site| site.slow = Duration::ZERO);
    assert!(install.servo(&["update"]).status.success());
}

#[test]
fn what_a_release_did_not_install_is_left_alone() {
    let install = Install::new(GitHub::with(NEWER));
    let root = install
        .program
        .parent()
        .and_then(Path::parent)
        .expect("a root");
    let source = |args: &[&str]| {
        let mut command = install.command_at(&install.program);
        command.env("FIXTURE_FROM_SOURCE", "1").args(args);
        command.output().expect("servo runs")
    };
    failed(
        &source(&["update"]),
        2,
        "built from source, so there is nothing to update",
    );
    let output = source(&["update", "--check"]);
    assert_eq!(output.status.code(), Some(7), "{output:?}");

    let list = root.join(".crates.toml");
    fs::write(
        &list,
        "[v1]\n\"servo-agent 0.1.0 (registry+x)\" = [\"servo\"]\n",
    )
    .expect("a list");
    let command = format!(
        "cargo install servo-agent --locked --root {}",
        root.display()
    );
    failed(&install.servo(&["update"]), 2, &command);
    let own = install
        .command_at(&install.program)
        .env("CARGO_HOME", root)
        .args(["update", "--version", "0.21.0"])
        .output();
    failed(
        &own.expect("servo runs"),
        2,
        "cargo install servo-agent --locked --version 0.21.0\n",
    );
    assert_eq!(install.github.asked().len(), 1, "only the check asks");
    fs::remove_file(&list).expect("no list");

    for args in [&["update"][..], &["uninstall", "--yes"]] {
        let mut within = install.command_at(&install.program);
        let output = within
            .args(args)
            .env("SERVO_SOCKET", "/tmp/a.sock")
            .output();
        failed(&output.expect("servo runs"), 2, "in another terminal");
        let mut agent = install.command_at(&install.program);
        let output = agent.args(args).env("SERVO_BASH", "1").output();
        failed(
            &output.expect("servo runs"),
            2,
            "not available from a bash tool call",
        );
    }
    install.is_as_it_was();
}

/// Wait for a look to be through, and say whether the terminal showed the line.
fn opened(install: &Install, wanted: Option<&str>) {
    let terminal = Terminal::start_installed(&install.command_at(&install.program));
    match wanted {
        Some(line) => terminal.wait_for(line),
        None => {
            // The first question of the terminal starts the look, which has nothing to ask.
            terminal.wait_for("mock/scenario");
            std::thread::sleep(Duration::from_secs(2));
            assert!(
                !terminal.text().contains("is available"),
                "{}",
                terminal.text()
            );
        }
    }
    terminal.kill();
}

#[test]
fn a_terminal_says_once_a_day_that_there_is_a_newer_version() {
    let install = Install::new(GitHub::with(NEWER));
    let line = format!("Servo {NEWER} is available. Update with servo update");
    opened(&install, Some(&line));
    opened(&install, None);
    assert_eq!(install.github.asked(), ["HEAD /servo/releases/latest"]);
    let output = install.servo(&["doctor", "--json"]);
    assert!(
        out(&output).contains(&format!("\"newest_version\": \"{NEWER}\"")),
        "{output:?}"
    );
    assert_eq!(install.github.asked().len(), 1);
    // Nothing of it is in a session.
    for log in install.work.logs() {
        assert!(
            !log.iter()
                .any(|event| event.to_string().contains("is available"))
        );
    }

    let state = install.work.home.join("cache/update.json");
    fs::remove_file(&state).expect("what was found");
    let config = json!({"update": {"check": false}});
    install.work.configure(&config);
    opened(&install, None);
    assert!(!state.exists());
    let output = install.servo(&["run", "say hello"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(install.github.asked().len(), 1);
}

#[test]
fn a_terminal_installs_what_it_finds_once_that_is_turned_on() {
    let install = Install::new(GitHub::with(RUNNING));
    // Hosts run from a copy of the program, as they do when it is installed.
    let copies = |args: &[&str]| {
        let mut command = install.command_at(&install.program);
        command.env("FIXTURE_COPIES", "1").args(args);
        Terminal::start_installed(&command)
    };
    let mut terminal = copies(&[]);
    terminal.wait_for("mock/scenario");
    terminal.enter("/update auto");
    terminal.wait_for("Automatic updates are off.");
    terminal.enter("/update auto on");
    terminal.wait_for("Automatic updates are on.");
    let config = install.home.join("config.json");
    let config = fs::read_to_string(config).expect("the config");
    let config: Value = serde_json::from_str(&config).expect("an object");
    assert_eq!(config["update"]["auto"], true, "{config}");
    terminal.enter("say hello");
    terminal.wait_for("hello");
    terminal.enter("/detach");
    terminal.wait_to_end();
    install.is_as_it_was();

    let state = install.home.join("cache/update.json");
    fs::remove_file(&state).expect("what was found");
    install.github.change(|site| site.latest = NEWER.to_owned());
    install.github.release(NEWER, &program(NEWER));
    let logs = install.work.logs();
    let id = logs[0][0]["session_id"].as_str().expect("an id").to_owned();
    // It has started no host when the program is replaced, and still starts one of its own.
    let mut terminal = copies(&["session", "resume", &id]);
    terminal.wait_for(&format!("Servo was updated to {NEWER}."));
    assert!(install.is_new());
    terminal.enter("/new");
    wait_until("another session", || {
        let hosts = fs::read_dir(install.home.join("run/hosts"));
        hosts.is_ok_and(|hosts| hosts.count() > 1)
    });
    terminal.enter("/update");
    terminal.wait_for(&format!("Servo {NEWER} is installed already."));
    terminal.kill();
}

#[test]
fn an_automatic_update_that_fails_says_what_to_run() {
    let install = Install::new(GitHub::with(NEWER));
    // The daily look is off, and this one is made all the same.
    let config = json!({"update": {"check": false, "auto": true}});
    install.work.configure(&config);
    let sums = format!("{NEWER}/SHA256SUMS");
    install.github.change(|site| {
        let wrong = "0".repeat(64);
        let line = format!("{wrong}  servo-{NEWER}-{}.tar.gz\n", target());
        site.files.insert(sums, line.into_bytes());
    });
    opened(&install, Some("could not be installed"));
    install.is_as_it_was();

    // What Cargo installed is not replaced, and is not looked for either.
    let root = install.program.parent().and_then(Path::parent);
    let list = root.expect("a root").join(".crates.toml");
    fs::write(&list, "[v1]\n\"servo-agent 0.1.0 (r+x)\" = [\"servo\"]\n").expect("a list");
    fs::remove_file(install.home.join("cache/update.json")).expect("what was found");
    let asked = install.github.asked().len();
    opened(&install, None);
    assert_eq!(install.github.asked().len(), asked);
}

#[test]
fn a_person_updates_from_the_terminal() {
    let install = Install::new(GitHub::with(NEWER));
    install.work.configure(&json!({"update": {"check": false}}));
    let mut terminal = Terminal::start_installed(&install.command_at(&install.program));
    terminal.wait_for("mock/scenario");
    terminal.enter("/update");
    terminal.wait_for(&format!("Updated Servo {RUNNING} to {NEWER}."));
    assert!(install.is_new());
    terminal.kill();

    install.put();
    let root = install.program.parent().and_then(Path::parent);
    let list = root.expect("a root").join(".crates.toml");
    fs::write(&list, "[v1]\n\"servo-agent 0.1.0 (r+x)\" = [\"servo\"]\n").expect("a list");
    let mut terminal = Terminal::start_installed(&install.command_at(&install.program));
    terminal.wait_for("mock/scenario");
    terminal.enter("/update");
    terminal.wait_for("cargo install servo-agent");
    terminal.enter("/update auto on");
    terminal.wait_for("cannot update itself");
    terminal.kill();
    install.is_as_it_was();
}

#[test]
fn an_uninstall_removes_the_program_and_its_data_when_asked() {
    let mut install = Install::new(GitHub::with(NEWER));
    install.home.push(".servo");
    let home = &install.home;
    assert!(install.servo(&["run", "say hello"]).status.success());
    let mut set = install.command_at(&install.program);
    let set = set.args(["secret", "set", "deploy"]).stdin(Stdio::piped());
    let mut set = set.stdout(Stdio::null()).spawn().expect("servo starts");
    let mut stdin = set.stdin.take().expect("its input");
    std::io::Write::write_all(&mut stdin, b"value\n").expect("a value");
    drop(stdin);
    assert!(set.wait().expect("it ends").success());

    failed(&install.servo(&["uninstall"]), 2, "--yes");
    let output = install.servo(&["uninstall", "--data", "--dry-run"]);
    assert!(output.status.success(), "{output:?}");
    assert!(
        out(&output).contains("1 secret in the OS keychain: deploy"),
        "{output:?}"
    );
    install.is_as_it_was();

    // The config is no reason to keep it all.
    fs::write(home.join("config.json"), "{ broken").expect("a config");
    let output = install.servo(&["uninstall", "--data", "--yes"]);
    assert!(output.status.success(), "{output:?}");
    assert!(!install.program.exists());
    assert!(!home.exists(), "{output:?}");
    install.put();
    let output = install.servo(&["secret", "ls"]);
    assert!(!out(&output).contains("deploy"), "{output:?}");
}

#[test]
fn an_idle_terminal_opens_its_session_again_in_the_version_that_was_installed() {
    let install = Install::new(GitHub::with(NEWER));
    install.work.configure(&json!({"update": {"check": false}}));
    let mut command = install.command_at(&install.program);
    command.args(["-c", "tui.bash_verbosity=output"]);
    let mut terminal = Terminal::start_installed(&command);
    terminal.wait_for("mock/scenario");
    terminal.enter("say hello");
    wait_until("a stored session", || {
        install.work.logs().iter().any(|log| !log.is_empty())
    });
    let logs = install.work.logs();
    let id = logs[0][0]["session_id"].as_str().expect("an id").to_owned();
    let output = install.servo(&["update"]);
    assert!(output.status.success(), "{output:?}");

    terminal.press("not yet");
    terminal.wait_for(&format!(
        "Servo {NEWER} is installed. This session moves to it the next time it is idle"
    ));
    // Longer than it waits for somebody who does nothing.
    std::thread::sleep(Duration::from_secs(7));
    assert!(terminal.text().contains("not yet"), "{}", terminal.text());
    for _ in 0.."not yet".len() {
        terminal.press("\x7f");
    }
    terminal.wait_for(&format!("{NEWER} opens: session resume {id}"));
    assert!(
        terminal.text().contains("tui.bash_verbosity"),
        "{}",
        terminal.text()
    );
    let hosts = fs::read_dir(install.home.join("run/hosts"));
    assert_eq!(hosts.map_or(0, Iterator::count), 0, "the process ended");
    terminal.kill();
}

#[test]
fn an_open_session_goes_on_after_an_update_and_is_stopped_by_an_uninstall() {
    let install = Install::new(GitHub::with(NEWER));
    let mut terminal = Terminal::start_installed(&install.command_at(&install.program));
    terminal.wait_for("mock/scenario");
    let hosts = install.work.home.join("run/hosts");
    wait_until("a session", || {
        fs::read_dir(&hosts).is_ok_and(|hosts| hosts.count() > 0)
    });
    let output = install.servo(&["update"]);
    assert!(output.status.success(), "{output:?}");
    let on = format!("1 open session moves to {NEWER} the next time it is idle.");
    assert!(out(&output).contains(&on), "{output:?}");
    terminal.enter("say hello");
    terminal.wait_for("hello");
    // What is being written keeps the terminal where it is.
    terminal.press("and then");

    // A run in the foreground is no process that a terminal could join.
    let mock = Mock::start(vec![never()]);
    install.put();
    let mut run = install.command_at(&install.program);
    let run = run.env("SERVO_BASE_URL", mock.base_url());
    let run = run.args(["run", "take your time"]);
    let mut run = run
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("it runs");
    wait_until("the run works", || mock.received() == 1);
    let dry = install.servo(&["uninstall", "--data", "--dry-run"]);
    assert!(
        out(&dry).contains("Warning: 2 sessions are open"),
        "{dry:?}"
    );
    assert!(run.try_wait().expect("it is ours").is_none());
    let output = install.servo(&["uninstall", "--data", "--yes"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(out(&output).matches("Stopped ").count(), 2, "{output:?}");
    assert_eq!(run.wait().expect("it is ours").code(), Some(3));
    terminal.wait_to_end();
    assert!(!install.program.exists());
    assert!(!install.home.join("sessions").exists(), "{output:?}");
}

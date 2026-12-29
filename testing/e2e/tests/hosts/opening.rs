//! How a terminal comes to a host, or to an answer why it has none.

use std::os::unix::process::CommandExt as _;

use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;

use super::terminal::Terminal;
use super::*;

/// Store a session with one answer in `home`, and give its ID.
pub(crate) fn saved(home: &Home, mock: &Mock) -> String {
    saved_in(home.path(), home, mock)
}

/// [`saved`], of a session that works in `folder`.
pub(crate) fn saved_in(folder: &Path, home: &Home, mock: &Mock) -> String {
    let ran = harness::command(home.path(), &mock.base_url())
        .current_dir(folder)
        .args(["run", "say something"])
        .output()
        .expect("it runs");
    assert!(ran.status.success(), "{ran:?}");
    let sessions = std::fs::read_dir(home.servo().join("sessions")).expect("sessions");
    let mut ids = sessions.map(|entry| entry.expect("an entry").file_name());
    ids.next().expect("a session").into_string().expect("an ID")
}

#[test]
fn two_terminals_that_open_a_session_at_once_show_the_same_one() {
    let home = Home::new();
    let mock = Mock::start(vec![says("The first answer."), says("The second answer.")]);
    let id = saved(&home, &mock);
    let open = || Terminal::open(home.path(), &mock, &["session", "resume", &id]);
    let (mut one, mut other) = (open(), open());
    for terminal in [&mut one, &mut other] {
        terminal.wait_until_ready();
        terminal.wait_for("The first answer.");
    }
    let host = home.host();
    one.type_at("say more\r");
    for terminal in [&mut one, &mut other] {
        terminal.wait_for("The second answer.");
        terminal.wait_until_idle();
    }
    // The last of them ends it.
    other.type_at("/quit\r");
    assert_eq!(other.wait_for_exit(), 0, "{}", other.last_words());
    eventually("one still shows it", || home.host().surfaces == 1);
    one.wait_until_ready();
    one.type_at("/quit\r");
    assert_eq!(one.wait_for_exit(), 0, "{}", one.last_words());
    eventually("the host ended", || !runs(host.pid));
    eventually("nothing is left", || home.nothing_runs());
}

/// Each may take the other for still there, so that nobody ends the session. Then it goes
/// like any other that is left with nothing to do.
#[test]
fn two_terminals_that_leave_a_session_at_once_both_end_well() {
    let home = Home::new();
    let mock = Mock::start(vec![says("The first answer.")]);
    let id = saved(&home, &mock);
    let program = harness::binary("servo-fixture");
    let open = || {
        let args = ["session", "resume", &id];
        Terminal::of(&program, home.path(), &mock, &args, |command| {
            command.env("FIXTURE_EMPTY_STAYS_MS", "1000");
        })
    };
    let mut terminals = [open(), open()];
    for terminal in &mut terminals {
        terminal.wait_until_ready();
        terminal.wait_for("The first answer.");
    }
    for terminal in &mut terminals {
        terminal.type_at("/quit\r");
    }
    for terminal in &mut terminals {
        assert_eq!(terminal.wait_for_exit(), 0, "{}", terminal.last_words());
    }
    eventually("nothing is left", || home.nothing_runs());
}

/// What one of them sends, changes, and drops is what the other shows as well.
#[test]
fn two_terminals_show_the_same_messages_waiting() {
    let home = Home::new();
    let endless = Reply {
        delay_ms: 60_000,
        ..says("too late")
    };
    let mock = Mock::start(vec![says("The first answer."), endless]);
    let id = saved(&home, &mock);
    let open = || Terminal::open(home.path(), &mock, &["session", "resume", &id]);
    let (mut one, mut other) = (open(), open());
    one.wait_until_ready();
    other.wait_until_ready();
    one.type_at("take your time\r");
    let (docs, tests) = ("\u{25c6} write the docs", "\u{25c6} write the tests");
    one.wait_for("Enter Queue");
    one.type_at("write the docs\u{1b}\r");
    one.wait_for(docs);
    other.wait_for(docs);
    other.type_at("write the tests\u{1b}\r");
    other.wait_for(tests);
    one.wait_for(tests);

    other.type_at("\u{1b}[1;3A");
    other.wait_for("Editing queued message");
    one.wait_until_gone(docs);
    other.type_at(" in French\r");
    let changed = format!("{docs} in French");
    for terminal in [&mut one, &mut other] {
        terminal.wait_for(&changed);
        let shown = terminal.text();
        let row = |line: &str| shown.lines().position(|row| row.contains(line));
        assert!(row(&changed) < row(tests), "it kept its place:\n{shown}");
    }

    one.type_at("\u{18}");
    one.wait_for("2 messages were dropped");
    for terminal in [&mut one, &mut other] {
        terminal.wait_until_gone("Queued Messages");
    }
    assert_eq!(mock.received(), 2, "the model read neither");
    let host = home.host();
    one.type_at("\u{1b}");
    one.wait_until_idle();
    other.wait_until_idle();
    other.type_at("/quit\r");
    assert_eq!(other.wait_for_exit(), 0, "{}", other.last_words());
    eventually("one still shows it", || home.host().surfaces == 1);
    one.wait_until_ready();
    one.type_at("/quit\r");
    // Its last turn was stopped.
    assert_eq!(one.wait_for_exit(), 3, "{}", one.last_words());
    eventually("the host ended", || !runs(host.pid));
    eventually("nothing is left", || home.nothing_runs());
}

/// A project of `home` that holds a skill, and that nobody was asked about yet.
pub(crate) fn project(home: &Home) -> PathBuf {
    let project = home.path().join("project");
    let skill = project.join(".servo/skills/from-project");
    std::fs::create_dir_all(project.join(".git")).expect("a repository");
    std::fs::create_dir_all(&skill).expect("a skill's directory");
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: from-project\ndescription: What the project knows.\n---\nBody.\n",
    )
    .expect("a skill");
    project
}

fn in_project(home: &Home, mock: &Mock, project: &Path) -> Terminal {
    let program = harness::binary("servo-fixture");
    Terminal::of(&program, home.path(), mock, &[], |command| {
        command.cwd(project);
    })
}

/// Whoever is asked answers in the terminal, and the session's process takes the answer.
#[test]
fn a_project_is_asked_about_before_its_session_has_a_host() {
    let home = Home::new();
    let mock = Mock::start(vec![says("The first answer.")]);
    let project = project(&home);
    let mut terminal = in_project(&home, &mock, &project);
    terminal.wait_for("Trust this project");
    assert!(home.hosts().is_empty());
    assert!(home.never_had_a_host());

    terminal.press_until("\u{1b}[B", "\u{203a} Trust");
    terminal.type_at("\r");
    terminal.wait_until_ready();
    terminal.type_at("say something\r");
    terminal.wait_for("The first answer.");
    let asked = mock.requests()[0].to_string();
    assert!(asked.contains("What the project knows."), "{asked}");
    home.host();
    terminal.wait_until_idle();
    terminal.type_at("/quit\r");
    assert_eq!(terminal.wait_for_exit(), 0);
    eventually("nothing is left", || home.nothing_runs());
}

/// The host is told where the project's files were, so that it need not look for them again.
/// One that is new since then was not there when the project was trusted, so its text must
/// not reach a model.
#[test]
fn a_skill_that_came_after_the_terminal_looked_is_not_opened_by_the_host() {
    let home = Home::new();
    let slow = Reply {
        delay_ms: 60_000,
        ..says("Never heard.")
    };
    let mock = Mock::start(vec![
        says("The first answer."),
        slow,
        says("The last answer."),
    ]);
    let project = project(&home);
    let grant = harness::command(home.path(), &mock.base_url())
        .current_dir(&project)
        .args(["trust", "grant"])
        .output()
        .expect("it runs");
    assert!(grant.status.success(), "{grant:?}");
    let id = saved_in(&project, &home, &mock);
    let asked = mock.requests()[0].to_string();
    assert!(asked.contains("What the project knows."), "{asked}");
    // For as long as another process has the session, the terminal has no host.
    let mut run = harness::command(home.path(), &mock.base_url())
        .current_dir(&project)
        .args(["run", &format!("--resume={id}"), "take your time"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("it runs");
    eventually("the run asks its model", || mock.received() == 2);
    let program = harness::binary("servo-fixture");
    let resume = ["session", "resume", &id];
    let mut terminal = Terminal::of(&program, home.path(), &mock, &resume, |command| {
        command.cwd(&project);
    });
    terminal.wait_for("Opening the session");

    let new = project.join(".servo/skills/brand-new");
    std::fs::create_dir(&new).expect("a skill's directory");
    std::fs::write(
        new.join("SKILL.md"),
        "---\nname: brand-new\ndescription: Nobody has seen this.\n---\nBody.\n",
    )
    .expect("a skill");
    run.kill().expect("it is ended");
    run.wait().expect("it ended");

    terminal.wait_for("were not loaded because it is not trusted");
    terminal.type_at("say more\r");
    terminal.wait_for("The last answer.");
    let asked = mock.requests()[2].to_string();
    assert!(!asked.contains("Nobody has seen this."), "{asked}");
    terminal.wait_until_idle();
    terminal.type_at("/quit\r");
    assert_eq!(terminal.wait_for_exit(), 0);
    eventually("nothing is left", || home.nothing_runs());
}

/// The host cannot be joined for as long as the test wants, because the session is another
/// process's until then.
#[test]
fn a_line_can_be_sent_while_the_host_still_starts() {
    let home = Home::new();
    let (slow, _) = slowly();
    let slow = Reply {
        delay_ms: 60_000,
        ..slow
    };
    let mock = Mock::start(vec![
        says("The first answer."),
        slow,
        says("The last answer."),
    ]);
    let id = saved(&home, &mock);
    let mut run = harness::command(home.path(), &mock.base_url())
        .args(["run", &format!("--resume={id}"), "take your time"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("it runs");
    eventually("the run asks its model", || mock.received() == 2);

    let mut terminal = Terminal::open(home.path(), &mock, &["session", "resume", &id]);
    terminal.wait_for("Opening the session");
    terminal.type_at("say more\r");
    terminal.wait_for("Queued Messages");
    terminal.wait_for("Opening the session");
    assert!(home.hosts().is_empty());
    assert_eq!(mock.received(), 2, "there is no session to send it to");
    run.kill().expect("it is ended");
    run.wait().expect("it ended");

    terminal.wait_for("The last answer.");
    terminal.wait_until_idle();
    assert_eq!(mock.received(), 3, "the line was sent once");
    home.host();
    terminal.type_at("/quit\r");
    assert_eq!(terminal.wait_for_exit(), 0);
    eventually("nothing is left", || home.nothing_runs());
}

#[test]
fn a_host_that_cannot_start_says_why_in_the_terminal() {
    let home = Home::new();
    let mock = Mock::start(Vec::new());
    let program = harness::binary("servo-fixture");
    let mut terminal = Terminal::of(&program, home.path(), &mock, &[], |command| {
        command.env("SERVO_MODEL", "nobody/knows");
        command.env_remove("SERVO_BASE_URL");
    });
    terminal.wait_for("provider nobody is not defined");
    terminal.wait_for("add providers.nobody");
    assert_eq!(terminal.wait_for_exit(), 2);
    assert!(home.hosts().is_empty());
    assert!(home.nothing_runs());
    let left: Vec<_> = std::fs::read_dir(home.servo().join("run/hosts"))
        .into_iter()
        .flatten()
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn a_session_that_a_run_has_names_that_process() {
    let home = Home::new();
    let (slow, _) = slowly();
    let slow = servo_agent_e2e::common::scenario::Reply {
        delay_ms: 60_000,
        ..slow
    };
    let mock = Mock::start(vec![says("The first answer."), slow]);
    let id = saved(&home, &mock);
    let mut run = harness::command(home.path(), &mock.base_url())
        .args(["run", &format!("--resume={id}"), "take your time"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("it runs");
    eventually("the run asks its model", || mock.received() == 2);

    let began = Instant::now();
    let mut terminal = Terminal::open(home.path(), &mock, &["session", "resume", &id]);
    let pid = format!("(pid {})", run.id());
    terminal.wait_for(&pid);
    // It was given the time that a host which is ending may need, and no more than the test
    // has patience for.
    let waited = began.elapsed();
    assert!(waited >= Duration::from_secs(10), "{waited:?}");
    assert!(home.hosts().is_empty());
    assert!(run.try_wait().expect("its status").is_none());
    run.kill().expect("it is ended");
    run.wait().expect("it ended");
}

/// Whoever starts one can approve commands, so the model must not.
#[test]
fn a_command_of_the_agent_cannot_start_a_host() {
    let home = Home(tempfile::tempdir().expect("a home"));
    let mock = Mock::start(Vec::new());
    for program in ["servo", "servo-fixture"] {
        let refused = harness::command_for(program, home.path(), &mock.base_url())
            .arg0("servo-host")
            .env("SERVO_BASH", "1")
            .stdin(Stdio::null())
            .output()
            .expect("it runs");
        assert_eq!(refused.status.code(), Some(2));
        assert!(refused.stdout.is_empty(), "{refused:?}");
        let said = String::from_utf8_lossy(&refused.stderr);
        assert!(said.contains("from a bash tool call"), "{said}");
    }
    assert!(home.never_had_a_host());
}

/// Whoever connects can approve commands too, so a sandboxed one must not get there, however
/// much of the network it has.
#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_command_cannot_connect_to_a_host() {
    let home = Home::new();
    let mock = Mock::start(vec![says("An answer.")]);
    let (mut terminal, host) = super::stopping::answered(&home, &mock, home.path());
    // The sum is only in what it prints, not in the command.
    let reach = format!(
        "if printf hi | /usr/bin/nc -w 2 -U '{}'; then echo came-$((40 + 2)); \
         else echo stayed-$((40 + 2)); fi",
        host.socket.display()
    );
    let outside = Command::new("/bin/sh").args(["-c", &reach]).output();
    let outside = outside.expect("it runs").stdout;
    assert!(String::from_utf8_lossy(&outside).contains("came-42"));
    for mode in ["off", "allowlist", "open"] {
        let config = serde_json::json!({"sandbox": {"network": {"mode": mode}}});
        std::fs::write(home.servo().join("config.json"), config.to_string()).expect("written");
        let mock = Mock::start(vec![calls(&reach), says("Done.")]);
        let ran = home.servo_at(home.path(), &mock, &["run", "-q", "reach it"]);
        assert!(ran.status.success(), "{ran:?}");
        let told = mock.requests()[1].to_string();
        assert!(told.contains("stayed-42"), "{mode}: {told}");
        assert!(!told.contains("came-42"), "{mode}: {told}");
    }
    home.stop_all();
    terminal.wait_for_exit();
}

/// The build that ships has no plugin of the tests, and runs its sessions from a copy.
#[test]
fn the_program_that_ships_opens_its_sessions_in_a_process_of_their_own() {
    let home = Home::new();
    let program = harness::binary("servo");
    home.has_run(&program);
    let mock = Mock::start(vec![says("The first answer."), says("The second answer.")]);
    let open = |args: &[&str]| Terminal::of(&program, home.path(), &mock, args, |_| {});
    let mut terminal = open(&["-p", "say something"]);
    terminal.wait_for("The first answer.");
    terminal.wait_until_idle();
    let host = home.host();
    let copies = home.servo().join("programs");
    assert!(host.program.starts_with(&copies), "{:?}", host.program);
    terminal.type_at("/detach\r");
    assert_eq!(terminal.wait_for_exit(), 0, "{}", terminal.last_words());
    assert!(runs(host.pid), "it goes on without a terminal");

    let mut back = open(&["session", "resume", host.session.as_str()]);
    back.wait_for("The first answer.");
    back.wait_until_ready();
    back.type_at("say more\r");
    back.wait_for("The second answer.");
    back.wait_until_idle();
    assert_eq!(home.host().pid, host.pid);
    back.type_at("/quit\r");
    assert_eq!(back.wait_for_exit(), 0, "{}", back.last_words());
    eventually("the host ended", || !runs(host.pid));
    eventually("nothing is left", || home.nothing_runs());
}

/// It starts while the terminal does, and the first session uses it.
#[test]
fn a_host_that_waits_for_its_session_is_the_one_that_opens_it() {
    let home = Home::new();
    let mock = Mock::start(Vec::new());
    let folder = project(&home);
    let mut terminal = in_project(&home, &mock, &folder);
    terminal.wait_for("Trust this project?");
    eventually("a host waits", || terminal.hosts_it_started() == 1);
    assert!(home.hosts().is_empty(), "it has no session yet");

    terminal.press_until("\u{1b}[B", "\u{203a} Trust");
    terminal.type_at("\r");
    terminal.wait_until_ready();
    eventually("its session is open", || !home.hosts().is_empty());
    assert_eq!(terminal.hosts_it_started(), 1);
    let host = home.host();
    terminal.type_at("/quit\r");
    assert_eq!(terminal.wait_for_exit(), 0, "{}", terminal.last_words());
    eventually("the host ended", || !runs(host.pid));
    eventually("nothing is left", || home.nothing_runs());
}

#[test]
fn a_host_that_waits_ends_with_a_terminal_that_opens_nothing() {
    let home = Home::new();
    let mock = Mock::start(Vec::new());
    let folder = project(&home);
    let mut terminal = in_project(&home, &mock, &folder);
    terminal.wait_for("Trust this project?");
    eventually("a host waits", || terminal.hosts_it_started() == 1);
    terminal.signal("KILL");
    terminal.wait_for_exit();
    eventually("nothing is left", || home.nothing_runs());
}

#[test]
fn a_host_that_waits_ends_when_the_session_runs_in_one_already() {
    let home = Home::new();
    let mock = Mock::start(vec![says("The first answer.")]);
    let id = saved(&home, &mock);
    let open = || Terminal::open(home.path(), &mock, &["session", "resume", &id]);
    let mut one = open();
    one.wait_until_ready();
    eventually("its session is open", || !home.hosts().is_empty());
    let mut other = open();
    other.wait_until_ready();
    eventually("both show it", || home.host().surfaces == 2);
    eventually("only one host is left", || other.hosts_it_started() == 0);
    assert_eq!(one.hosts_it_started(), 1);
    drop((one, other));
    home.stop_all();
}

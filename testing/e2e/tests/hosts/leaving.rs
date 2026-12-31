//! A person leaves a session, or loses it, and it goes on or ends as they want.

use super::stopping::{all_at_work, answered, workers};
use super::terminal::Terminal;
use super::*;

/// The log of the session that `host` runs or ran.
fn log(home: &Home, host: &HostRecord) -> String {
    let session = home.servo().join("sessions").join(host.session.as_str());
    std::fs::read_to_string(session.join("events.jsonl")).unwrap_or_default()
}

/// The one host here, once a terminal shows its session.
fn shown(home: &Home) -> HostRecord {
    eventually("a terminal shows it", || {
        home.hosts().iter().any(|host| host.surfaces == 1)
    });
    home.host()
}

/// The system asks every process to end when it shuts down.
#[test]
fn a_host_that_is_asked_to_end_leaves_nothing_behind() {
    for asked in ["TERM", "HUP", "INT"] {
        let home = Home::new();
        let mock = all_at_work();
        let mut terminal = Terminal::open(home.path(), &mock, &["-p", "lead the work"]);
        let workers = workers(home.path());
        let host = home.host();
        signal(host.pid, asked);
        eventually("nothing of it runs", || {
            !runs(host.pid) && !workers.iter().any(|pid| runs(*pid))
        });
        terminal.wait_for_exit();
        assert!(!host.socket.exists(), "{asked}");
        let file = format!("run/hosts/{}.json", host.session);
        assert!(!home.servo().join(file).exists(), "{asked}");
        let log = log(&home, &host);
        let last = log
            .lines()
            .rfind(|line| line.contains("\"turn.finished\""))
            .expect("the turn ended");
        assert!(last.contains("interrupted"), "{last}");
    }
}

/// A window of a build whose hosts keep an empty session for a second only.
fn briefly(home: &Home, mock: &Mock, args: &[&str]) -> Terminal {
    let program = harness::binary("servo-fixture");
    Terminal::of(&program, home.path(), mock, args, |command| {
        command.env("FIXTURE_EMPTY_STAYS_MS", "1000");
    })
}

#[test]
fn a_host_ends_a_while_after_it_has_nothing_to_do_and_nobody_to_show_it() {
    let home = Home::new();
    let mock = Mock::start(vec![says("An answer."), says("Another answer.")]);
    let mut terminal = briefly(&home, &mock, &["-p", "say something"]);
    terminal.wait_for("An answer.");
    terminal.wait_until_idle();
    let host = home.host();
    // Longer than an empty session stays that nobody looks at.
    std::thread::sleep(Duration::from_millis(1500));
    assert!(runs(host.pid), "a terminal shows it");
    terminal.signal("KILL");
    terminal.wait_for_exit();
    eventually("the host ended", || !runs(host.pid));
    assert!(home.hosts().is_empty());
    assert!(!host.socket.exists());

    // It is a saved one now, and any terminal goes on with it.
    let id = host.session.as_str();
    let mut terminal = briefly(&home, &mock, &["session", "resume", id]);
    terminal.wait_for("An answer.");
    assert_ne!(home.host().pid, host.pid, "it has a new host");
    terminal.type_at("go on\r");
    terminal.wait_for("Another answer.");
    terminal.wait_until_idle();
    drop(terminal);
    eventually("the new one ended as well", || home.hosts().is_empty());
    eventually("nothing runs", || home.nothing_runs());

    // One in which nothing was written ends with its window, and is not there to come back to.
    let mut terminal = Terminal::open(home.path(), &mock, &[]);
    // The model is only known once the session is there. A host whose terminal is lost before
    // that still waits for one to come.
    terminal.wait_for("mock/scenario");
    let host = shown(&home);
    terminal.signal("KILL");
    terminal.wait_for_exit();
    eventually("the host ended", || !runs(host.pid));
    let listed = printed(&home.servo_at(home.path(), &mock, &["session", "ls", "--json"]));
    assert!(!listed.contains(host.session.as_str()), "{listed}");
    assert!(listed.contains(id), "{listed}");
}

/// What a program said on its way out, without its colors.
fn parting(terminal: &Terminal) -> String {
    let mut said = String::new();
    for part in terminal.last_words().split("\u{1b}[") {
        // Everything but the first follows the start of a sequence.
        let at = match said.is_empty() {
            true => 0,
            false => part
                .find(|end: char| end.is_ascii_alphabetic())
                .map_or(0, |at| at + 1),
        };
        said.push_str(&part[at..]);
    }
    said
}

/// How a program says that a session goes on without it.
fn come_back(words: &str, host: &HostRecord) -> String {
    let id = &host.session;
    format!("{words} Come back with: servo session resume {id}")
}

fn resumed(home: &Home, mock: &Mock, host: &HostRecord) -> Terminal {
    let args = ["session", "resume", host.session.as_str()];
    Terminal::open(home.path(), mock, &args)
}

/// Press `key` until the program exits, and give its code: the question about leaving takes
/// no answer before it has stood long enough to be read.
pub(crate) fn exits_at(terminal: &mut Terminal, key: &str) -> u32 {
    let give_up = Instant::now() + PATIENCE;
    loop {
        terminal.type_at(key);
        let pressed = Instant::now();
        if let Some(code) = terminal.wait_until(|| pressed.elapsed() > Duration::from_secs(1)) {
            return code;
        }
        // It has given the terminal back, where another `Ctrl+C` is a signal that cuts its
        // leaving short.
        if !terminal.last_words().is_empty() {
            return terminal.wait_for_exit();
        }
        assert!(Instant::now() < give_up, "it stays:\n{}", terminal.text());
    }
}

#[test]
fn a_person_leaves_a_session_at_work_comes_back_and_ends_it() {
    let home = Home::new();
    let mock = all_at_work();
    let mut terminal = Terminal::open(home.path(), &mock, &["-p", "lead the work"]);
    let workers = workers(home.path());
    let host = home.host();
    let at_work = || runs(host.pid) && workers.iter().all(|pid| runs(*pid));
    terminal.type_at("/detach\r");
    assert_eq!(terminal.wait_for_exit(), 0, "{}", parting(&terminal));
    let detached = come_back("Detached.", &host);
    let said = parting(&terminal);
    assert!(said.contains(&detached), "{said}");
    assert!(at_work());

    let asks = |terminal: &mut Terminal| {
        terminal.type_at("/quit\r");
        terminal.wait_for("Still running: 1 turn, 1 agent, 1 job");
        terminal.wait_for("Detach   keep working, come back with servo session resume");
        terminal.wait_for("Stop     end everything and quit");
    };
    let mut terminal = resumed(&home, &mock, &host);
    terminal.wait_for("lead the work");
    terminal.wait_until_ready();
    asks(&mut terminal);
    terminal.press_until_gone("\u{1b}", "Still running");
    asks(&mut terminal);
    assert_eq!(exits_at(&mut terminal, "\r"), 0);
    let said = parting(&terminal);
    assert!(said.contains(&detached), "{said}");
    assert!(at_work());

    let mut terminal = resumed(&home, &mock, &host);
    terminal.wait_for("lead the work");
    terminal.wait_until_ready();
    asks(&mut terminal);
    terminal.mark("\u{1b}[B", "Stop");
    assert_eq!(exits_at(&mut terminal, "\r"), 3, "its turn was stopped");
    let said = parting(&terminal);
    let id = &host.session;
    assert!(
        said.contains(&format!("Resume with: servo session resume {id}")),
        "{said}"
    );
    eventually("nothing of it runs", || {
        !runs(host.pid) && !workers.iter().any(|pid| runs(*pid))
    });
    assert!(home.hosts().is_empty());

    // One that runs in its terminal says why it cannot be left.
    let program = harness::binary("servo-fixture");
    let mut terminal = Terminal::of(&program, home.path(), &mock, &[], |command| {
        command.env("FIXTURE_IN_PROCESS", "1");
    });
    terminal.wait_until_ready();
    terminal.type_at("/detach\r");
    terminal.wait_for("this session cannot be left running: it runs in this terminal");
    terminal.type_at("/quit\r");
    assert_eq!(terminal.wait_for_exit(), 0);
}

#[test]
fn quitting_only_leaves_while_another_terminal_shows_the_session() {
    let home = Home::new();
    let mock = Mock::start(vec![says("An answer.")]);
    let (mut first, host) = answered(&home, &mock, home.path());
    let mut second = resumed(&home, &mock, &host);
    second.wait_for("An answer.");
    eventually("both are counted", || home.host().surfaces == 2);
    first.type_at("/quit\r");
    assert_eq!(first.wait_for_exit(), 0);
    let left = come_back(
        "Still open in another terminal, so nothing was ended.",
        &host,
    );
    let said = parting(&first);
    assert!(said.contains(&left), "{said}");
    eventually("one is left", || home.host().surfaces == 1);

    // A script that is connected is no terminal, so this is the last one.
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let hello = Hello::new(ClientKind::Script, "0.0.0");
    let script = runtime.block_on(Client::connect(&host.socket, hello));
    assert_eq!(home.host().surfaces, 1);
    second.wait_until_ready();
    second.type_at("/quit\r");
    assert_eq!(second.wait_for_exit(), 0);
    let said = parting(&second);
    assert!(said.contains("Resume with: "), "{said}");
    eventually("the host ended", || !runs(host.pid));
    assert!(home.hosts().is_empty());
    drop(script);
}

/// Nobody is there to be asked, so the config says what becomes of the session.
#[test]
fn a_session_whose_terminal_is_lost_with_a_question_in_it_ends_as_the_config_says() {
    for (wanted, code) in [("detach", 0), ("finish_turn", 3), ("stop", 3)] {
        let home = Home::new();
        let config = serde_json::json!({
            "sandbox": {"mode": "none"},
            "permissions": {"mode": "manual"},
            "session": {"on_disconnect": wanted},
        });
        std::fs::write(home.servo().join("config.json"), config.to_string()).expect("a config");
        let mock = Mock::start(vec![calls("touch made"), says("Not without you.")]);
        let mut terminal = Terminal::open(home.path(), &mock, &["-p", "make it"]);
        terminal.wait_for("Command: touch made");
        let host = shown(&home);
        terminal.signal("HUP");
        assert_eq!(terminal.wait_for_exit(), code, "{wanted}");
        let said = parting(&terminal);
        let goes_on = said.contains(&come_back("Detached.", &host));
        assert_eq!(goes_on, wanted == "detach", "{wanted}: {said}");
        if wanted == "detach" {
            let mut terminal = resumed(&home, &mock, &host);
            terminal.wait_for("Command: touch made");
            drop(terminal);
            home.stop_all();
        } else {
            eventually("the host ended", || !runs(host.pid));
            let log = log(&home, &host);
            let last = log.lines().rfind(|line| line.contains("turn.finished"));
            let how = match wanted {
                "finish_turn" => "completed",
                _ => "interrupted",
            };
            assert!(last.expect("it ended").contains(how), "{wanted}: {log}");
        }
        assert!(home.hosts().is_empty(), "{wanted}");
        assert!(!home.path().join("made").exists(), "{wanted}");
    }
}

/// The config is the owner's and not the folder's, which another session can have removed.
#[test]
fn a_session_whose_folder_is_gone_still_ends_as_the_config_says() {
    let home = Home::new();
    let config = serde_json::json!({"session": {"on_disconnect": "stop"}});
    std::fs::write(home.servo().join("config.json"), config.to_string()).expect("a config");
    let folder = home.path().join("removed");
    std::fs::create_dir(&folder).expect("a folder");
    let mock = Mock::start(vec![says("An answer.")]);
    let program = harness::binary("servo-fixture");
    let first = ["-p", "say something"];
    let mut terminal = Terminal::of(&program, home.path(), &mock, &first, |command| {
        command.cwd(&folder);
    });
    terminal.wait_for("An answer.");
    terminal.wait_until_idle();
    let host = shown(&home);
    std::fs::remove_dir(&folder).expect("it is empty");
    terminal.signal("HUP");
    terminal.wait_for_exit();
    eventually("the host ended", || !runs(host.pid));
}

/// A first message that a hook refused ran no turn, so quitting afterwards says the same
/// wherever the session runs.
#[test]
fn quitting_after_a_refused_message_exits_alike_in_a_host_and_without_one() {
    let home = Home::new();
    let config = serde_json::json!({"hooks": {"handlers": [{
        "event": "user_message",
        "type": "command",
        "command": "/bin/sh",
        "args": ["-c", "echo 'not now' >&2; exit 2"]
    }]}});
    std::fs::write(home.servo().join("config.json"), config.to_string()).expect("a config");
    let mock = Mock::start(Vec::new());
    let program = harness::binary("servo-fixture");
    for hosted in [false, true] {
        let mut terminal = Terminal::of(&program, home.path(), &mock, &[], |command| {
            if !hosted {
                command.env("FIXTURE_IN_PROCESS", "1");
            }
        });
        terminal.wait_until_ready();
        terminal.type_at("say something\r");
        terminal.wait_for("not now");
        // The first one clears the line, if it came back.
        let code = exits_at(&mut terminal, "\u{3}");
        assert_eq!(code, 0, "hosted {hosted}: {}", parting(&terminal));
    }
    eventually("the host ended", || home.hosts().is_empty());
}

/// What is said to a window that is gone has nobody to read it, and changes no exit code.
#[test]
fn a_failure_said_to_nobody_keeps_its_exit_code() {
    let home = Home::new();
    let mock = Mock::start(Vec::new());
    let (nobody, stderr) = std::io::pipe().expect("a pipe");
    drop(nobody);
    let status = harness::command_for("servo", home.path(), &mock.base_url())
        .args(["session", "stop", "no-such-session"])
        .stderr(stderr)
        .status();
    assert_eq!(status.expect("it ran").code(), Some(2));
}

#[test]
fn a_host_that_hangs_does_not_keep_a_person_who_leaves() {
    let home = Home::new();
    let mock = Mock::start(vec![says("An answer.")]);
    let (mut terminal, host) = answered(&home, &mock, home.path());
    let id = &host.session;
    signal(host.pid, "STOP");
    terminal.type_at("/detach\r");
    let code = terminal.wait_for_exit();
    signal(host.pid, "CONT");
    let said = parting(&terminal);
    assert_eq!(code, 1, "{said}");
    let why =
        format!("Error: session {id} did not answer within 5 seconds, so it was left running");
    assert!(said.contains(&why), "{said}");
    let hint = format!("Hint: end it with servo session stop {id}");
    assert!(said.contains(&hint), "{said}");
    home.stop_all();
}

//! `servo session resume` and `servo -r` join a session that runs, and open one that is saved.

use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::net::UnixListener;

use servo_agent_core::host::HostState;

use super::stopping::{answered, refusal};
use super::terminal::Terminal;
use super::*;

fn terminal(home: &Home, mock: &Mock, folder: &Path, args: &[&str]) -> Terminal {
    let program = harness::binary("servo-fixture");
    Terminal::of(&program, home.path(), mock, args, |command| {
        command.cwd(folder);
    })
}

/// Two folders of `home`, of which the first is a trusted checkout with a folder in it.
fn folders(home: &Home) -> (PathBuf, PathBuf) {
    let (here, elsewhere) = (home.path().join("here"), home.path().join("elsewhere"));
    std::fs::create_dir_all(here.join(".git")).expect("a checkout");
    std::fs::create_dir_all(here.join("below")).expect("a folder");
    std::fs::create_dir_all(&elsewhere).expect("a folder");
    let grant = home.servo_at(&here, &answers(&[]), &["trust", "grant"]);
    assert!(grant.status.success(), "{grant:?}");
    (here, elsewhere)
}

/// Have `servo run` do `task` in `folder`, whose session is then saved.
fn save(home: &Home, mock: &Mock, folder: &Path, task: &str) {
    printed(&home.servo_at(folder, mock, &["run", "-q", task]));
}

fn answers(answers: &[&str]) -> Mock {
    Mock::start(answers.iter().map(|answer| says(answer)).collect())
}

#[test]
fn the_session_that_runs_here_comes_before_a_later_one() {
    let home = Home::new();
    let (here, elsewhere) = folders(&home);
    let mock = answers(&["An answer.", "Saved here.", "An answer.", "A last one."]);
    // Saved ones only: the latest of this checkout is opened.
    let (mut first, first_host) = answered(&home, &mock, &here);
    save(&home, &mock, &here, "save it");
    let (mut other, other_host) = answered(&home, &mock, &elsewhere);

    // The one that runs is older, and in another folder of this checkout.
    let mut joined = terminal(&home, &mock, &here.join("below"), &["-r"]);
    joined.wait_until_ready();
    joined.wait_for("An answer.");
    assert_eq!(home.hosts().len(), 2, "nothing was started");
    eventually("two show it", || {
        let hosts = home.hosts();
        let host = hosts.iter().find(|host| host.pid == first_host.pid);
        host.is_some_and(|host| host.surfaces == 2)
    });
    joined.type_at("say more\r");
    for shown in [&mut joined, &mut first] {
        shown.wait_for("A last one.");
        shown.wait_until_idle();
    }

    // With none that runs here, it is the latest that is saved here.
    stop(&first_host);
    for shown in [&mut joined, &mut first] {
        shown.wait_for_exit();
    }
    eventually("the host ended", || !runs(first_host.pid));
    let folder = here.join("below");
    let mut opened = terminal(&home, &mock, &folder, &["session", "resume"]);
    opened.wait_until_ready();
    opened.wait_for("A last one.");
    home.stop_all();
    for shown in [&mut opened, &mut other] {
        shown.wait_for_exit();
    }
    assert!(!runs(other_host.pid));
}

#[test]
fn which_one_is_asked_when_several_run_here() {
    let home = Home::new();
    let (here, elsewhere) = folders(&home);
    let mock = answers(&["An answer."; 3]);
    let mut open: Vec<_> = [&here, &here.join("below"), &elsewhere]
        .map(|folder| answered(&home, &mock, folder))
        .into();
    eventually("they rest", || {
        home.hosts()
            .iter()
            .all(|host| host.state == HostState::Idle)
    });
    let [one, two, other] = [0, 1, 2].map(|at| open[at].1.session.to_string());

    // Without a terminal nobody can be asked, so nothing is opened.
    let refused = home.servo_at(&here, &mock, &["-r"]);
    let why = refusal(&refused);
    assert!(why.contains(&one) && why.contains(&two), "{why}");
    assert!(!why.contains(&other), "{why}");
    assert!(why.contains("resume one by its id"), "{why}");

    // The one that was used last is the first.
    let mut asked = terminal(&home, &mock, &here, &["-r"]);
    asked.wait_for("2 sessions are running here");
    asked.wait_for("Resume which one? [1-2]");
    asked.type_at("5\r");
    asked.wait_for("[1-2] 5");
    asked.type_at("2\r");
    asked.wait_until_ready();
    eventually("the older one is shown twice", || {
        let hosts = home.hosts();
        let host = hosts.iter().find(|host| host.session.as_str() == one);
        host.is_some_and(|host| host.surfaces == 2)
    });

    // No answer opens none.
    let mut left = terminal(&home, &mock, &here, &["session", "resume"]);
    left.wait_for("Resume which one? [1-2]");
    left.type_at("\r");
    assert_eq!(left.wait_for_exit(), 2);
    left.wait_for("no session was chosen");
    assert_eq!(home.hosts().len(), 3);

    home.stop_all();
    asked.wait_for_exit();
    for (terminal, _) in &mut open {
        terminal.wait_for_exit();
    }
}

#[test]
fn one_that_is_named_is_joined_or_opened_from_anywhere() {
    let home = Home::new();
    let (here, elsewhere) = folders(&home);
    let mock = Mock::start(vec![
        says("An answer."),
        calls("touch once"),
        says("One more."),
    ]);
    let (mut first, host) = answered(&home, &mock, &here);
    let id = host.session.to_string().to_lowercase();

    // It asks from now on, as the start says that joins it.
    let args = ["--permissions", "manual", "-r", &id];
    let mut joined = terminal(&home, &mock, &elsewhere, &args);
    joined.wait_until_ready();
    joined.wait_for("An answer.");
    assert_eq!(home.host().pid, host.pid);
    joined.type_at("go on\r");
    for shown in [&mut first, &mut joined] {
        shown.wait_for("Command: touch once");
    }
    assert!(!here.join("once").exists());
    home.stop_all();
    for shown in [&mut joined, &mut first] {
        shown.wait_for_exit();
    }

    let mut opened = terminal(&home, &mock, &elsewhere, &["session", "resume", &id]);
    opened.wait_until_ready();
    opened.wait_for("An answer.");
    opened.type_at("say more\r");
    opened.wait_for("One more.");
    opened.wait_until_idle();
    assert_ne!(home.host().pid, host.pid);
    home.stop_all();
    opened.wait_for_exit();
}

#[test]
fn a_run_does_not_go_on_with_a_session_that_runs() {
    let home = Home::new();
    let (here, _) = folders(&home);
    let mock = answers(&["An answer.", "Saved.", "Said by the run."]);
    let (mut shown, host) = answered(&home, &mock, &here);
    let id = host.session.as_str();
    for args in [
        ["run", "--resume", "go on"],
        ["run", &format!("--resume={id}"), "go on"],
    ] {
        let why = refusal(&home.servo_at(&here, &mock, &args));
        assert!(
            why.contains(&format!(
                "session {id} is running, so servo run cannot resume it"
            )),
            "{why}"
        );
        for command in ["servo session resume", "servo session stop"] {
            assert!(why.contains(&format!("{command} {id}")), "{why}");
        }
    }
    // A run takes the latest, whatever runs: here that is one which is saved.
    save(&home, &mock, &here, "save it");
    let ran = home.servo_at(&here, &mock, &["run", "-q", "--resume", "go on"]);
    assert_eq!(printed(&ran).trim(), "Said by the run.");
    home.stop_all();
    shown.wait_for_exit();
}

#[test]
fn a_session_that_hangs_is_named_with_what_ends_it() {
    let home = Home::new();
    let mock = answers(&["An answer."]);
    let (mut shown, host) = answered(&home, &mock, home.path());
    let id = host.session.as_str();
    signal(host.pid, "STOP");

    let began = Instant::now();
    let mut waiting = Terminal::open(home.path(), &mock, &["-r", id]);
    assert_eq!(waiting.wait_for_exit(), 2);
    assert!(began.elapsed() < Duration::from_secs(15));
    let why = waiting.last_words();
    assert!(why.contains("does not answer"), "{why}");
    assert!(why.contains(&format!("servo session stop {id}")), "{why}");

    let stopped = home.servo_at(home.path(), &mock, &["session", "stop", id]);
    assert!(stopped.status.success(), "{stopped:?}");
    shown.wait_for_exit();
    let mut opened = Terminal::open(home.path(), &mock, &["-r", id]);
    opened.wait_until_ready();
    opened.wait_for("An answer.");
    home.stop_all();
    opened.wait_for_exit();
}

/// Be the host of the session that `host` was one of, for a Servo that speaks `protocol`,
/// until somebody asks for its end.
fn other_version(home: &Home, mut host: HostRecord, protocol: u32) -> std::thread::JoinHandle<()> {
    host.pid = std::process::id();
    host.state = HostState::Idle;
    let listener = UnixListener::bind(&host.socket).expect("bound");
    let files = HostFiles::new(&home.servo());
    let file = files.publish(&host).expect("published");
    std::thread::spawn(move || {
        loop {
            let (mut stream, _) = listener.accept().expect("somebody connects");
            let lines = BufReader::new(stream.try_clone().expect("cloned")).lines();
            for line in lines.map_while(Result::ok) {
                let asked: serde_json::Value = serde_json::from_str(&line).expect("JSON");
                let ends = asked["method"] == "stop";
                let result = match ends {
                    true => serde_json::json!({}),
                    false => serde_json::json!({
                        "protocol": protocol, "version": "9.9.9", "session_id": host.session,
                        "running": {"turn": false, "queued": 0, "jobs": 0},
                    }),
                };
                let id = &asked["id"];
                let answer = serde_json::json!({"jsonrpc": "2.0", "id": id, "result": result});
                if ends {
                    std::fs::remove_file(&host.socket).expect("it is ours");
                    file.remove().expect("removed");
                    return writeln!(stream, "{answer}").expect("written");
                }
                writeln!(stream, "{answer}").expect("written");
            }
        }
    })
}

#[test]
fn a_session_of_another_version_is_named_with_it_and_can_be_ended() {
    let home = Home::new();
    let mock = answers(&["An answer."]);
    let (mut shown, host) = answered(&home, &mock, home.path());
    home.stop_all();
    shown.wait_for_exit();
    let id = host.session.to_string();
    for protocol in [
        0,
        servo_agent_plugin_sdk::protocol::connection::PROTOCOL + 1,
    ] {
        let other = other_version(&home, host.clone(), protocol);
        let mut refused = Terminal::open(home.path(), &mock, &["-r", &id]);
        assert_eq!(refused.wait_for_exit(), 2);
        let why = refused.last_words();
        assert!(why.contains("Servo 9.9.9"), "{why}");
        assert!(why.contains(&format!("servo session stop {id}")), "{why}");
        let listed = home.servo_at(home.path(), &mock, &["session", "ls", "--running"]);
        assert!(printed(&listed).contains(&id), "{listed:?}");
        for args in [
            &["session", "send", &id, "hello"][..],
            &["session", "wait", &id],
        ] {
            let why = refusal(&home.servo_at(home.path(), &mock, args));
            assert!(why.contains("Servo 9.9.9"), "{why}");
            assert!(why.contains(&format!("servo session stop {id}")), "{why}");
        }

        let stopped = home.servo_at(home.path(), &mock, &["session", "stop", &id]);
        assert_eq!(printed(&stopped), format!("Stopped {id}.\n"));
        other.join().expect("it ended");
    }
    // Then it is opened by the one that is there.
    let mut opened = Terminal::open(home.path(), &mock, &["-r", &id]);
    opened.wait_until_ready();
    opened.wait_for("An answer.");
    home.stop_all();
    opened.wait_for_exit();
}

/// Whatever comes first: it is joined and then ends, or it is opened once it has ended.
#[test]
fn a_session_is_resumed_at_the_very_moment_its_host_ends() {
    let home = Home::new();
    let mock = answers(&["An answer."]);
    let (mut shown, mut host) = answered(&home, &mock, home.path());
    let id = host.session.to_string();
    for round in 0..10_u64 {
        let mut next = Terminal::open(home.path(), &mock, &["-r", &id]);
        std::thread::sleep(Duration::from_millis(60 * round));
        stop(&host);
        shown.wait_for_exit();
        let opened = || home.hosts().iter().any(|now| now.pid != host.pid);
        if let Some(code) = next.wait_until(opened) {
            assert_eq!(code, 0, "{}", next.last_words());
            next = Terminal::open(home.path(), &mock, &["-r", &id]);
        }
        next.wait_until_ready();
        next.wait_for("An answer.");
        shown = next;
        host = home.host();
    }
    home.stop_all();
    shown.wait_for_exit();
}

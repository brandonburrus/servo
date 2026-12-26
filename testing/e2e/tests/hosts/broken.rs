//! What becomes of a session, and of whoever shows it, when its process breaks or cannot
//! write.

use super::commands::DOWN;
use super::leaving::exits_at;
use super::stopping::{answered, refusal};
use super::terminal::Terminal;
use super::*;

/// How long a terminal waits for a host that does not answer, and a moment more.
const GIVES_UP: Duration = Duration::from_secs(15);

/// A terminal that opens the session of `host`, which nothing hosts now, in a process that
/// can write no file past `kib` KiB, as when the disk is full.
fn on_a_full_disk(home: &Home, mock: &Mock, host: &HostRecord, kib: usize) -> Terminal {
    let program = harness::binary("servo-fixture");
    // A write past the limit is an error for whoever ignores the signal for it.
    let limited = format!("trap '' XFSZ; ulimit -f {kib}; exec \"$0\" \"$@\"");
    let args = [
        "-c",
        &limited,
        program.to_str().expect("text"),
        "session",
        "resume",
        host.session.as_str(),
    ];
    // Bash counts in KiB, and not every other shell does. The copy of the program that a host
    // runs from would be over the limit as well.
    Terminal::of(
        Path::new("/bin/bash"),
        home.path(),
        mock,
        &args,
        |command| {
            command.env_remove("FIXTURE_COPIES");
        },
    )
}

/// The session ends, because it would keep nothing more of what is done in it. Everybody who
/// shows it or waits for it is told, and what the log has is there to go on from.
#[test]
fn a_session_that_cannot_write_its_log_says_so_and_ends() {
    let home = Home::new();
    let long = "x".repeat(200_000);
    let mock = Mock::start(vec![
        says("An answer."),
        says("Another."),
        says(&long),
        says("All of it."),
    ]);
    let (mut first, host) = answered(&home, &mock, home.path());
    home.stop_all();
    first.wait_for_exit();
    eventually("nothing runs", || home.nothing_runs());

    let id = host.session.as_str();
    let mut one = on_a_full_disk(&home, &mock, &host, 64);
    one.wait_for("An answer.");
    one.wait_until_ready();
    let mut other = Terminal::open(home.path(), &mock, &["session", "resume", id]);
    other.wait_for("An answer.");
    other.wait_until_ready();
    one.type_at("there is room for this\r");
    other.wait_for("Another.");
    other.wait_until_idle();
    other.type_at("half a line");
    other.wait_for("half a line");
    one.type_at("say a lot\r");
    for terminal in [&mut one, &mut other] {
        assert_eq!(terminal.wait_for_exit(), 1);
        let said = terminal.last_words();
        assert!(said.contains("log could not be written"), "{said}");
        assert!(said.contains("File too large"), "{said}");
        assert!(
            said.contains(&format!("servo session resume {id}")),
            "{said}"
        );
    }
    let kept = other.last_words();
    assert!(kept.contains("1 unsent line"), "{kept}");
    let waited = home.servo_at(home.path(), &mock, &["session", "wait", id]);
    assert_eq!(waited.status.code(), Some(1), "{waited:?}");
    eventually("nothing is left", || home.nothing_runs());

    let mut back = Terminal::open(home.path(), &mock, &["session", "resume", id]);
    back.wait_for("Another.");
    back.wait_for("say a lot");
    back.wait_until_ready();
    back.type_at("again\r");
    back.wait_for("All of it.");
    back.wait_until_idle();
    home.stop_all();
    back.wait_for_exit();
}

/// Nothing had the time to end anything. The next one that opens the session does.
#[test]
fn a_session_whose_process_is_killed_in_a_turn_goes_on_where_its_log_ends() {
    let home = Home::new();
    let runs_on = "echo $$ > pid; echo at-work; exec sleep 600";
    let mock = Mock::start(vec![says("An answer."), calls(runs_on), says("Again.")]);
    let (mut terminal, host) = answered(&home, &mock, home.path());
    terminal.type_at("work on it\r");
    let pid = home.path().join("pid");
    eventually("the command runs", || {
        std::fs::read_to_string(&pid).is_ok_and(|pid| pid.ends_with('\n'))
    });
    let command = std::fs::read_to_string(&pid).expect("a process id");
    let command = command.trim().parse().expect("a process id");
    terminal.type_at("half a line");
    terminal.wait_for("half a line");

    signal(host.pid, "KILL");
    assert_eq!(terminal.wait_for_exit(), 1);
    let id = host.session.as_str();
    let said = terminal.last_words();
    for wanted in [
        "the connection to the session's host was lost",
        "1 unsent line",
        &format!("servo session resume {id}"),
    ] {
        assert!(said.contains(wanted), "no {wanted:?} in {said}");
    }

    let mut back = Terminal::open(home.path(), &mock, &["session", "resume", id]);
    back.wait_for("work on it");
    back.wait_until_ready();
    eventually("what it ran is stopped", || !runs(command));
    let hosted = home.host();
    assert_eq!(hosted.session, host.session);
    assert_ne!(hosted.pid, host.pid, "the stale file is replaced");
    back.type_at("go on\r");
    back.wait_for("Again.");
    back.wait_until_idle();
    assert!(!host.socket.exists(), "{:?}", host.socket);

    home.stop_all();
    back.wait_for_exit();
    eventually("nothing is left", || home.nothing_runs());
}

/// The terminal goes on taking keys, and leaves when it is asked to.
#[test]
fn a_terminal_whose_host_hangs_can_be_left() {
    let home = Home::new();
    let mock = Mock::start(vec![says("An answer."), says("After all.")]);
    let (mut terminal, host) = answered(&home, &mock, home.path());
    signal(host.pid, "STOP");
    terminal.type_at("are you there\r");
    terminal.wait_for("are you there");
    terminal.type_at("\u{3}");
    terminal.wait_for("Stopping");

    terminal.type_at("/quit\r");
    terminal.wait_for("Still running");
    let asked = Instant::now();
    // Stop, which the host would have to do.
    terminal.press_until(DOWN, "\u{203a} Stop");
    assert_eq!(
        exits_at(&mut terminal, "\r"),
        3,
        "its turn was to be stopped"
    );
    assert!(asked.elapsed() < GIVES_UP, "{:?}", asked.elapsed());
    let said = terminal.last_words();
    assert!(said.contains("so it was left running"), "{said}");
    let id = host.session.as_str();
    assert!(said.contains(&format!("servo session stop {id}")), "{said}");
    assert!(runs(host.pid));

    // It reads what it was asked while it hung, and ends without being asked again.
    signal(host.pid, "CONT");
    eventually("nothing is left", || home.nothing_runs());
}

/// Neither waits for good, and both say what ends it.
#[test]
fn a_script_gives_up_on_a_session_whose_process_hangs() {
    let home = Home::new();
    let mock = Mock::start(vec![says("An answer.")]);
    let (mut terminal, host) = answered(&home, &mock, home.path());
    signal(host.pid, "STOP");
    let id = host.session.as_str();
    for args in [
        &["session", "send", id, "hello"][..],
        &["session", "wait", id],
    ] {
        let asked = Instant::now();
        let ran = home.servo_at(home.path(), &mock, args);
        assert!(asked.elapsed() < GIVES_UP, "{:?}", asked.elapsed());
        let said = refusal(&ran);
        assert!(said.contains("does not answer"), "{said}");
        assert!(said.contains(&format!("servo session stop {id}")), "{said}");
    }
    signal(host.pid, "CONT");
    home.stop_all();
    terminal.wait_for_exit();
    eventually("nothing is left", || home.nothing_runs());
}

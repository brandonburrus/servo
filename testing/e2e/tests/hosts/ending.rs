//! A session ends, with its host, when a person says so.

use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;

use super::terminal::Terminal;
use super::*;

#[test]
fn quitting_ends_the_host_and_keeps_the_session() {
    let home = Home::new();
    let mock = Mock::start(vec![says("The first answer."), says("The second answer.")]);
    let mut terminal = Terminal::open(home.path(), &mock, &[]);
    terminal.wait_until_ready();
    terminal.type_at("say something\r");
    terminal.wait_for("The first answer.");
    terminal.wait_until_idle();
    let host = home.host();
    assert!(runs(host.pid));

    terminal.type_at("/quit\r");
    assert_eq!(terminal.wait_for_exit(), 0);
    eventually("the host ended", || !runs(host.pid));
    assert!(home.hosts().is_empty());
    let file = format!(".servo/run/hosts/{}.json", host.session);
    assert!(!home.path().join(file).exists());
    assert!(!host.socket.exists());
    assert!(home.nothing_runs());

    // Any Servo goes on with it, as with a session that never had a host.
    let resumed = harness::command(home.path(), &mock.base_url())
        .args(["run", &format!("--resume={}", host.session), "go on"])
        .output()
        .expect("it runs");
    let printed = String::from_utf8_lossy(&resumed.stdout);
    assert!(printed.contains("The second answer."), "{resumed:?}");
    let asked = mock.requests()[1].to_string();
    assert!(asked.contains("The first answer."), "{asked}");
}

/// The sockets of the process that `host` ran in, the ones for its commands among them.
fn sockets(host: &HostRecord) -> usize {
    let name = |path: &Path| {
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
    };
    let own = name(&host.socket).expect("a name");
    let (process, _) = own.split_once('-').expect("the process and a number");
    std::fs::read_dir(host.socket.parent().expect("a folder"))
        .expect("the folder of the sockets")
        .filter(|entry| {
            let path = entry.as_ref().expect("an entry").path();
            name(&path).is_some_and(|name| name.starts_with(process))
        })
        .count()
}

#[test]
fn the_next_host_of_a_session_clears_the_sockets_of_one_that_was_killed() {
    let home = Home::new();
    let mock = Mock::start(vec![says("The first answer.")]);
    let mut terminal = Terminal::open(home.path(), &mock, &[]);
    terminal.wait_until_ready();
    terminal.type_at("say something\r");
    terminal.wait_for("The first answer.");
    terminal.wait_until_idle();
    let killed = home.host();
    signal(killed.pid, "KILL");
    eventually("the host is gone", || !runs(killed.pid));
    terminal.signal("KILL");
    let left = sockets(&killed);
    assert!(
        left >= 2,
        "one for its clients and one for its commands: {left}"
    );

    let resume = ["session", "resume", killed.session.as_str()];
    let mut next = Terminal::open(home.path(), &mock, &resume);
    next.wait_for("The first answer.");
    next.wait_until_ready();

    assert_eq!(sockets(&killed), 0);
    let host = home.host();
    assert!(sockets(&host) >= 2);
    home.stop_all();
    assert_eq!(sockets(&host), 0);
}

/// A session in the terminal's own process has nowhere to go on, so it is closed as it was
/// always: the turn is written down as cut short.
#[test]
fn a_window_that_is_closed_ends_a_session_without_a_host() {
    let home = Home::new();
    let (reply, last_words) = slowly();
    let mock = Mock::start(vec![Reply {
        piece_ms: 500,
        ..reply
    }]);
    let program = harness::binary("servo-fixture");
    let mut terminal = Terminal::of(&program, home.path(), &mock, &[], |command| {
        command.env("FIXTURE_IN_PROCESS", "1");
    });
    terminal.wait_until_ready();
    terminal.type_at("count for me\r");
    terminal.wait_for("word-3.");
    terminal.close();
    terminal.wait_for_exit();

    let mut sessions = std::fs::read_dir(home.servo().join("sessions")).expect("sessions");
    let session = sessions.next().expect("one").expect("an entry").path();
    let log = std::fs::read_to_string(session.join("events.jsonl")).expect("a log");
    let last = log.lines().last().expect("a record");
    assert!(last.contains("turn.finished"), "{last}");
    assert!(last.contains("interrupted"), "{last}");
    assert!(!log.contains(&last_words), "it waited for the reply");
}

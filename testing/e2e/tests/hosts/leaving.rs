//! A person leaves a session, or loses it, and it goes on or ends as they want.

use super::stopping::{all_at_work, workers};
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
    let host = shown(&home);
    terminal.signal("KILL");
    terminal.wait_for_exit();
    eventually("the host ended", || !runs(host.pid));
    let listed = printed(&home.servo_at(home.path(), &mock, &["session", "ls", "--json"]));
    assert!(!listed.contains(host.session.as_str()), "{listed}");
    assert!(listed.contains(id), "{listed}");
}

//! `servo session ls` says which sessions run, and what they do.

use serde_json::Value;
use servo_agent_core::host::HostState;
use servo_agent_e2e::common::mock::Mock;

use super::terminal::Terminal;
use super::*;

/// The STATUS of each session that a table lists, by title.
fn statuses(table: &str) -> Vec<(String, String)> {
    let mut lines = table.lines();
    let headers = lines.next().expect("the headers");
    let column = |name: &str| headers.find(name).expect("the column");
    let (status, branch) = (
        column("STATUS"),
        headers.find("DIR").unwrap_or(column("BRANCH")),
    );
    let (title, id) = (column("TITLE"), column("ID"));
    let row = |line: &str| {
        (
            line[title..id].trim().to_owned(),
            line[status..branch].trim().to_owned(),
        )
    };
    lines.map(row).collect()
}

fn says_of(title: &str, status: &str) -> Vec<(String, String)> {
    vec![(title.to_owned(), status.to_owned())]
}

#[test]
fn a_session_is_listed_with_what_it_does() {
    let home = Home::new();
    let (reply, last_words) = slowly();
    let mock = Mock::start(vec![reply, calls("touch asked-first"), says("Done.")]);
    let ls = |args: &[&str]| printed(&home.servo_at(home.path(), &mock, args));
    let mut terminal = Terminal::open(home.path(), &mock, &["--permissions", "manual"]);
    terminal.wait_until_ready();
    assert_eq!(
        statuses(&ls(&["session", "ls"])),
        [],
        "it has no session yet"
    );

    terminal.type_at("count for me\r");
    terminal.wait_for("word-3.");
    eventually("it works", || {
        statuses(&ls(&["session", "ls"])) == says_of("count for me", "working")
    });
    terminal.wait_for(&last_words);
    terminal.wait_until_idle();
    eventually("it rests", || {
        statuses(&ls(&["session", "ls"])) == says_of("count for me", "idle")
    });
    terminal.type_at("now do it\r");
    terminal.wait_for("touch asked-first");
    eventually("it waits for the owner", || {
        statuses(&ls(&["session", "ls"])) == says_of("count for me", "needs you")
    });
    let listed: Value = serde_json::from_str(&ls(&["session", "ls", "--json"])).expect("JSON");
    assert_eq!(listed["status"], "active", "what the log says: {listed}");
    let running = &listed["running"];
    assert_eq!(running["state"], "needs_you", "{listed}");
    assert_eq!(running["agents"], 0, "{listed}");
    assert!(running["surfaces"].is_u64(), "{listed}");
    assert!(running["since"].is_string(), "{listed}");

    home.stop_all();
    terminal.wait_for_exit();
    let after = ls(&["session", "ls"]);
    assert_eq!(statuses(&after), says_of("count for me", "interrupted"));
    let listed: Value = serde_json::from_str(&ls(&["session", "ls", "--json"])).expect("JSON");
    assert!(listed.get("running").is_none(), "{listed}");
}

#[test]
fn only_what_runs_is_listed_from_any_folder() {
    let home = Home::new();
    let mock = Mock::start(vec![says("A saved answer."), says("An answer.")]);
    let elsewhere = home.path().join("elsewhere");
    let project = home.path().join("project");
    for folder in [&elsewhere, &project] {
        std::fs::create_dir(folder).expect("a folder");
    }
    // One that is only saved.
    printed(&home.servo_at(&project, &mock, &["run", "-q", "be saved"]));
    let program = harness::binary("servo-fixture");
    let mut terminal = Terminal::of(&program, home.path(), &mock, &[], |command| {
        command.cwd(&project);
    });
    terminal.wait_until_ready();
    terminal.type_at("run on\r");
    terminal.wait_for("An answer.");
    terminal.wait_until_idle();

    let here = printed(&home.servo_at(&elsewhere, &mock, &["session", "ls"]));
    assert_eq!(statuses(&here), []);
    eventually("it rests", || home.host().state == HostState::Idle);
    let running = printed(&home.servo_at(&elsewhere, &mock, &["session", "ls", "--running"]));
    assert_eq!(statuses(&running), says_of("run on", "idle"));
    let folder = project.canonicalize().expect("a folder");
    assert!(
        running.contains(folder.to_str().expect("text")),
        "{running}"
    );
    let all = printed(&home.servo_at(&elsewhere, &mock, &["session", "ls", "--all"]));
    let saved = ("be saved".to_owned(), String::new());
    assert_eq!(statuses(&all)[1], saved, "{all}");

    home.stop_all();
    terminal.wait_for_exit();
    let running = printed(&home.servo_at(&elsewhere, &mock, &["session", "ls", "--running"]));
    assert_eq!(statuses(&running), []);
}

/// Hosts come and go while a listing looks at their files, and one may be killed or hang.
#[test]
fn a_listing_answers_whatever_the_hosts_do() {
    let home = Home::new();
    let mock = Mock::start((0..4).map(|_| says("An answer.")).collect());
    let ls = || {
        let started = Instant::now();
        let listed = home.servo_at(home.path(), &mock, &["session", "ls", "--running"]);
        // Long before a process that hangs would be given up on.
        assert!(started.elapsed() < Duration::from_secs(5), "{listed:?}");
        statuses(&printed(&listed))
    };
    // macOS looks at a program that it has not run before, which takes seconds and is none of
    // the listing's time.
    printed(&home.servo_at(home.path(), &mock, &["--version"]));
    std::thread::scope(|scope| {
        let opening = scope.spawn(|| {
            for round in 0..4 {
                let mut terminal = Terminal::open(home.path(), &mock, &["-p", "say something"]);
                terminal.wait_for("An answer.");
                terminal.wait_until_idle();
                let host = home.host();
                match round % 2 {
                    0 => stop(&host),
                    _ => signal(host.pid, "KILL"),
                }
                eventually("the host ended", || !runs(host.pid));
            }
        });
        while !opening.is_finished() {
            let listed = ls();
            assert!(listed.len() <= 1, "{listed:?}");
        }
        opening.join().expect("the terminals were opened");
    });
    assert_eq!(ls(), [], "neither one that ended nor one that crashed runs");
}

#[test]
fn a_session_that_hangs_is_listed_at_once() {
    let home = Home::new();
    let mock = Mock::start(vec![says("An answer.")]);
    let mut terminal = Terminal::open(home.path(), &mock, &["-p", "say something"]);
    terminal.wait_for("An answer.");
    terminal.wait_until_idle();
    eventually("its file says so", || home.host().state == HostState::Idle);
    let host = home.host();
    signal(host.pid, "STOP");
    let started = Instant::now();
    let listed = home.servo_at(home.path(), &mock, &["session", "ls", "--running"]);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(
        statuses(&printed(&listed)),
        says_of("say something", "idle")
    );
    signal(host.pid, "CONT");
    home.stop_all();
}

#[test]
fn a_start_says_what_else_runs_and_who_needs_the_owner() {
    let home = Home::new();
    let mock = Mock::start(vec![calls("touch once"), says("An answer.")]);
    let args = ["--permissions", "manual", "-p", "change it"];
    let mut asking = Terminal::open(home.path(), &mock, &args);
    asking.wait_for("Command: touch once");
    assert!(!asking.text().contains("other session"));
    eventually("it needs the owner", || {
        home.host().state == HostState::NeedsYou
    });

    let mut second = Terminal::open(home.path(), &mock, &[]);
    second.wait_until_ready();
    second.wait_for("1 other session is running, 1 needs you: servo session ls --running");
    home.stop_all();
    for terminal in [&mut asking, &mut second] {
        terminal.wait_for_exit();
    }
    let mut alone = Terminal::open(home.path(), &mock, &["-p", "say something"]);
    alone.wait_for("An answer.");
    assert!(!alone.text().contains("other session"), "{}", alone.text());
    home.stop_all();
    alone.wait_for_exit();
}

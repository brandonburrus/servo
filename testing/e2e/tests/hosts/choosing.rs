//! A person looks at all of their sessions, and goes from one to another.

use servo_agent_core::host::HostState;

use super::commands::DOWN;
use super::opening::{project, saved, saved_in};
use super::stopping::{answered, refusal};
use super::switching::both;
use super::terminal::Terminal;
use super::*;

const CTRL_C: &str = "\u{3}";
const CTRL_G: &str = "\u{7}";
const CTRL_X: &str = "\u{18}";
const ESC: &str = "\u{1b}";

/// The top edge of the screen.
const LIST: &str = "╭ Sessions ─";

/// Take in the screen until its rows have each of `wanted`, in that order.
fn wait_for_rows(terminal: &mut Terminal, wanted: &[&str]) {
    terminal.until(&format!("listed {wanted:?}"), |text| {
        let mut rows = text.lines();
        wanted
            .iter()
            .all(|wanted| rows.any(|row| row.contains(wanted)))
    });
}

/// Whether no host was ever started here. The runs that store a session leave other things.
fn started_nothing(home: &Home) -> bool {
    !home.servo().join("run/hosts").exists()
}

fn leaves_with(terminal: &mut Terminal, key: &str) {
    terminal.type_at(key);
    assert_eq!(terminal.wait_for_exit(), 0, "{}", terminal.last_words());
}

/// What was not sent stays with its session, which goes on while another one is shown.
#[test]
fn a_person_goes_from_one_session_to_another_and_finds_what_they_wrote() {
    let home = Home::new();
    let (slow, last_words) = slowly();
    let mock = Mock::start(vec![says("An answer."), slow]);
    let (mut terminal, first) = answered(&home, &mock, home.path());
    terminal.type_at("/new\r");
    terminal.wait_for("The previous session is");
    terminal.type_at("take your time\r");
    terminal.wait_for("word-3.");
    let (_, second) = both(&home, &first);

    terminal.type_at("for the second");
    terminal.wait_for("for the second");
    terminal.type_at(CTRL_G);
    wait_for_rows(
        &mut terminal,
        &[LIST, "Running", "Open in this terminal", "say something"],
    );
    terminal.type_at("/something");
    terminal.wait_until_gone("Open in this terminal");
    terminal.type_at("\r");
    terminal.wait_for("An answer.");
    terminal.wait_for("goes on: 1 turn. /sessions shows it.");
    let shown = terminal.text();
    assert!(!shown.contains("for the second"), "{shown}");
    assert!(runs(second.pid));

    terminal.type_at("for the first");
    terminal.wait_for("for the first");
    terminal.type_at(CTRL_G);
    wait_for_rows(&mut terminal, &[LIST, "Open in this terminal"]);
    terminal.type_at("\r");
    terminal.wait_for(&last_words);
    terminal.wait_for("for the second");
    terminal.wait_until_gone("for the first");
    drop(terminal);
    home.stop_all();
}

/// The hosts are gone, and what they came to is still there until the owner looks.
#[test]
fn what_ended_with_nobody_there_waits_in_the_list_until_it_is_opened() {
    let home = Home::new();
    let refused = Reply {
        status: Some(400),
        ..Reply::default()
    };
    let mock = Mock::start(vec![says("The export is ready."), refused]);
    let elsewhere = home.path().join("billing");
    std::fs::create_dir_all(&elsewhere).expect("a folder");
    for (task, state) in [("export it", "The export"), ("break it", "")] {
        let detached = home.servo_at(&elsewhere, &mock, &["run", "--detach", task]);
        assert!(detached.status.success(), "{detached:?}");
        eventually(&format!("it is done: {state}"), || {
            home.hosts()
                .iter()
                .all(|host| host.state == HostState::Idle)
                && mock.requests().len() == if task == "export it" { 1 } else { 2 }
        });
    }
    eventually("both have ended", || {
        let sessions = std::fs::read_dir(home.servo().join("sessions")).expect("sessions");
        sessions
            .map(|entry| entry.expect("an entry").path().join("ended.json"))
            .all(|ended| ended.is_file())
    });
    home.stop_all();

    let mut terminal = Terminal::open(home.path(), &mock, &["--sessions"]);
    wait_for_rows(&mut terminal, &[LIST, "Finished"]);
    wait_for_rows(&mut terminal, &["✗ break it"]);
    wait_for_rows(&mut terminal, &["✓ export it", "/billing"]);
    terminal.wait_for("The export is ready.");
    assert!(home.hosts().is_empty(), "looking starts nothing");

    terminal.type_at("/export");
    terminal.wait_until_gone("break it");
    terminal.type_at("\r");
    terminal.wait_until_ready();
    terminal.wait_for("The export is ready.");
    terminal.type_at(CTRL_G);
    terminal.wait_for("break it");
    wait_for_rows(
        &mut terminal,
        &["Running", "export it", "Finished", "break it"],
    );
    terminal.type_at(ESC);
    terminal.wait_until_gone(LIST);
    drop(terminal);
    home.stop_all();
}

#[test]
fn the_list_says_who_needs_the_owner_and_keeps_up_with_them() {
    let home = Home::new();
    let mock = Mock::start(vec![calls("touch once"), says("An answer.")]);
    let mut list = Terminal::open(home.path(), &mock, &["-s"]);
    list.wait_for("No sessions yet");
    let args = ["--permissions", "manual", "-p", "change it"];
    let mut asking = Terminal::open(home.path(), &mock, &args);
    wait_for_rows(&mut list, &["Needs you", "? change it", "touch once"][..2]);
    list.wait_for("touch once");
    asking.press_until(DOWN, "\u{203a} Once");
    asking.press_until_gone("\r", "Run this command?");
    asking.wait_for("An answer.");
    wait_for_rows(&mut list, &["Running", "change it"]);
    list.wait_until_gone("Needs you");

    // Stopped from the list, which the other terminal hears of.
    list.type_at(CTRL_X);
    list.wait_for("Stop change it?");
    list.type_at("\r");
    list.wait_for("was stopped");
    asking.wait_for_exit();
    wait_for_rows(&mut list, &["Saved in", "change it"]);
    leaves_with(&mut list, ESC);
    eventually("nothing is left", || home.nothing_runs());
}

#[test]
fn the_shell_opens_the_list_on_a_terminal_and_prints_it_anywhere_else() {
    let home = Home::new();
    let mock = Mock::start(vec![says("An answer.")]);
    let id = saved(&home, &mock);
    for (args, key) in [
        (&["-s"][..], ESC),
        (&["session"], CTRL_C),
        (&["--cwd", ".", "--sessions"], ESC),
    ] {
        let mut terminal = Terminal::open(home.path(), &mock, args);
        wait_for_rows(&mut terminal, &[LIST, "Saved in", "say something"]);
        leaves_with(&mut terminal, key);
    }

    let printed_list = printed(&home.servo_at(home.path(), &mock, &["session"]));
    assert!(printed_list.contains(&id), "{printed_list}");
    assert_eq!(
        printed_list,
        printed(&home.servo_at(home.path(), &mock, &["session", "ls"]))
    );
    let nowhere = home.servo_at(home.path(), &mock, &["-s"]);
    assert_eq!(nowhere.status.code(), Some(2));
    let why = refusal(&nowhere);
    assert!(why.contains("servo session ls"), "{why}");
    let other = home.servo_at(home.path(), &mock, &["-s", "-p", "do it"]);
    assert_eq!(other.status.code(), Some(2));
    assert!(started_nothing(&home), "none of it started a session");
}

/// The project is another one than the terminal's, so nothing of it was looked at before.
#[test]
fn a_project_is_asked_about_before_its_session_is_opened_from_the_list() {
    let home = Home::new();
    let mock = Mock::start(vec![says("An answer.")]);
    let folder = project(&home);
    saved_in(&folder, &home, &mock);
    let mut terminal = Terminal::open(home.path(), &mock, &["-s"]);
    terminal.wait_for("No sessions yet");
    terminal.type_at("\t");
    wait_for_rows(&mut terminal, &["Saved in all projects", "say something"]);
    terminal.type_at("\r");
    terminal.wait_for("Trust this project?");
    assert!(started_nothing(&home));
    terminal.press_until_gone(ESC, "Trust this project?");
    terminal.wait_for("its project is not trusted");
    terminal.wait_for(LIST);

    terminal.type_at("\r");
    terminal.wait_for("Trust this project?");
    terminal.press_until(DOWN, "\u{203a} Trust");
    terminal.type_at("\r");
    terminal.wait_until_ready();
    terminal.wait_for("An answer.");
    drop(terminal);
    home.stop_all();
}

/// `/sessions` with words opens the one that has them, and so does its older name.
#[test]
fn words_open_a_session_and_no_words_the_list() {
    let home = Home::new();
    let mock = Mock::start(vec![says("An answer.")]);
    saved(&home, &mock);
    let mut terminal = Terminal::open(home.path(), &mock, &[]);
    terminal.wait_until_ready();
    for line in ["/sessions\r", "/resume\r"] {
        terminal.type_at(line);
        terminal.wait_for(LIST);
        terminal.type_at(ESC);
        terminal.wait_until_gone(LIST);
    }
    terminal.type_at("/sessions something\r");
    terminal.wait_for("An answer.");
    terminal.type_at("/sessions keep\r");
    terminal.wait_for("Kept: nothing is removed");
    drop(terminal);
    home.stop_all();
}

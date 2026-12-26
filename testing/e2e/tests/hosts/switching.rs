//! A person goes from one session to another in the same terminal, and what they leave goes on.

use servo_agent_e2e::common::agents::{self, git};

use super::stopping::{all_at_work, workers};
use super::terminal::Terminal;
use super::*;

/// The host that `left` is about, and the one that a terminal opened after it.
pub(crate) fn both(home: &Home, left: &HostRecord) -> (HostRecord, HostRecord) {
    eventually("there are two", || home.hosts().len() == 2);
    let (mut from, mut to): (Vec<_>, Vec<_>) = home
        .hosts()
        .into_iter()
        .partition(|host| host.session == left.session);
    (from.remove(0), to.remove(0))
}

fn quit(terminal: &mut Terminal) {
    terminal.type_at("/quit\r");
    assert_eq!(terminal.wait_for_exit(), 0, "{}", terminal.last_words());
}

#[test]
fn a_person_goes_to_another_session_and_back_while_the_first_one_works() {
    let home = Home::new();
    let mock = all_at_work();
    let mut terminal = Terminal::open(home.path(), &mock, &["-p", "lead the work"]);
    let workers = workers(home.path());
    let host = home.host();
    let at_work = || runs(host.pid) && workers.iter().all(|pid| runs(*pid));
    let id = &host.session;

    terminal.type_at("/new\r");
    terminal.wait_for("goes on: 1 turn, 1 agent, 1 job. /sessions shows it.");
    let (_, new) = both(&home, &host);
    assert!(at_work());

    terminal.type_at(&format!("/resume {id}\r"));
    terminal.wait_for("lead the work");
    // Nothing was done in that one, so it is not kept and not named.
    eventually("the unused one ended", || !runs(new.pid));
    let shown = terminal.text();
    assert!(!shown.contains(new.session.as_str()), "{shown}");
    assert!(at_work());
    assert_eq!(home.host().pid, host.pid);

    drop(terminal);
    home.stop_all();
    eventually("nothing of it runs", || {
        !workers.iter().any(|pid| runs(*pid))
    });
}

#[test]
fn a_session_is_forked_in_the_middle_of_a_turn_which_goes_on() {
    let home = Home::new();
    let (slow, last_words) = slowly();
    let mock = Mock::start(vec![
        says("The first answer."),
        slow,
        says("The answer of the fork."),
    ]);
    let mut terminal = Terminal::open(home.path(), &mock, &["-p", "say something"]);
    terminal.wait_for("The first answer.");
    terminal.wait_until_idle();
    let source = home.host();
    terminal.type_at("say more\r");
    terminal.wait_for("word-3.");
    terminal.type_at("/fork\r");
    terminal.wait_for("Forked at turn 1. This is the copy");
    terminal.wait_for("goes on: 1 turn.");
    let (_, fork) = both(&home, &source);
    terminal.type_at("say it another way\r");
    terminal.wait_for("The answer of the fork.");
    terminal.wait_until_idle();
    let asked = mock.requests()[2].to_string();
    assert!(!asked.contains("word-3."), "{asked}");

    terminal.type_at(&format!("/resume {}\r", source.session));
    terminal.wait_for(&last_words);
    terminal.wait_for(&format!("The previous session is {}", fork.session));
    drop(terminal);
    home.stop_all();
}

/// A terminal in a repository of its own, which its owner trusts.
fn in_a_repository(home: &Home, mock: &Mock) -> Terminal {
    let repo = home.path().join("proj");
    std::fs::create_dir_all(&repo).expect("a directory");
    git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    git(
        &repo,
        &["commit", "--quiet", "--allow-empty", "-m", "first"],
    );
    let program = harness::binary("servo-fixture");
    let mut terminal = Terminal::of(&program, home.path(), mock, &[], |command| {
        command.cwd(&repo);
    });
    terminal.wait_for("Trust this project?");
    terminal.press_until("\u{1b}[B", "\u{203a} Trust");
    terminal.type_at("\r");
    terminal.wait_until_ready();
    terminal
}

#[test]
fn a_worktree_is_left_at_work_and_removed_with_the_session_in_it() {
    let home = Home::new();
    let mock = Mock::start(vec![says("An answer."), says("Another answer.")]);
    let mut terminal = in_a_repository(&home, &mock);
    terminal.type_at("say something\r");
    terminal.wait_for("An answer.");
    terminal.wait_until_idle();
    let first = home.host();

    terminal.type_at("/worktree new fix\r");
    terminal.wait_for("Opened a new session in");
    terminal.wait_for(&format!("The previous session is {}", first.session));
    let (_, inside) = both(&home, &first);
    assert!(runs(first.pid));
    let worktree = home.servo().join("worktrees/proj/agents/fix");
    assert!(worktree.exists());
    terminal.type_at("say more\r");
    terminal.wait_for("Another answer.");
    terminal.wait_until_idle();

    terminal.type_at("/worktree rm agents/fix\r");
    terminal.wait_for("Remove worktree");
    // It takes no key until it is drawn and there is nothing left to read.
    terminal.catch_up();
    terminal.type_at("\u{1b}[B");
    terminal.press_until_gone("\r", "Remove worktree");
    terminal.wait_for("Removed");
    let shown = terminal.text();
    assert!(!shown.contains("goes on"), "{shown}");
    assert!(!shown.contains("Warning"), "{shown}");
    assert!(!worktree.exists());
    eventually("the session in it ended", || !runs(inside.pid));
    assert!(runs(first.pid), "it works somewhere else");
    quit(&mut terminal);
    home.stop_all();
}

/// The changes of a fork are taken in the original while the fork is open in another
/// terminal, whose process writes that down.
#[test]
fn what_a_fork_did_is_taken_while_it_is_open_in_another_terminal() {
    let home = Home::new();
    let mock = Mock::start(vec![
        says("An answer."),
        agents::runs("echo made > made.txt"),
        says("The fork made it."),
    ]);
    let mut fork = in_a_repository(&home, &mock);
    let made = home.path().join("proj/made.txt");
    fork.type_at("say something\r");
    fork.wait_for("An answer.");
    fork.wait_until_idle();
    let source = home.host();
    fork.type_at("/fork\r");
    fork.wait_for("This is the copy, on branch agents/");
    fork.type_at("make it\r");
    fork.wait_for("The fork made it.");
    fork.wait_until_idle();
    let copy = home
        .hosts()
        .into_iter()
        .find(|host| host.session != source.session);
    let copy = copy.expect("the fork has a process");
    assert!(!made.exists());

    let program = harness::binary("servo-fixture");
    let resume = format!("-r={}", source.session);
    let mut original = Terminal::of(&program, home.path(), &mock, &[&resume], |command| {
        command.cwd(home.path().join("proj"));
    });
    original.wait_for("An answer.");
    original.wait_until_ready();
    original.type_at("/fork take\r");
    original.wait_for("Take from a fork");
    original.wait_for("1 file");
    original.press_until("\r", "All changes");
    original.catch_up();
    original.type_at("t");
    original.wait_for("Took 1 file from agents/");
    assert_eq!(std::fs::read_to_string(&made).expect("a file"), "made\n");
    assert!(runs(copy.pid), "it was open all along");

    fork.type_at("/fork take\r");
    fork.wait_for("has no changes that you do not have.");
    fork.type_at("/fork take --undo\r");
    fork.wait_for("Put back 1 file in ");
    assert!(!made.exists());
    drop(original);
    drop(fork);
    home.stop_all();
}

//! A session that gets a worktree of its own for its first message, with terminals that come
//! and go meanwhile.

use std::process::Output;

use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;

use super::terminal::Terminal;
use super::*;

/// Refuses while `refuse` is there, says that it was asked, and answers once `hold` is gone.
const HOOK: &str = "if [ -e \"$1/refuse\" ]; then echo 'not now' >&2; exit 2; fi
touch \"$1/asked\"
while [ -e \"$1/hold\" ]; do sleep 0.02; done";

/// A project whose sessions get a worktree on their first message, as soon as a hook that
/// the test has in hand lets them.
pub(super) struct Moving {
    pub(super) home: Home,
    pub(super) project: PathBuf,
}

impl Moving {
    pub(super) fn new() -> Self {
        let home = Home::new();
        let project = home.path().join("project");
        std::fs::create_dir_all(&project).expect("a folder");
        let config = serde_json::json!({
            "worktree": {"auto": true},
            "tui": harness::mode_in_the_title_line(),
            "session": {"auto_title": false},
            "hooks": {"handlers": [{
                "event": "worktree_create",
                "type": "command",
                "command": "/bin/sh",
                "args": ["-c", HOOK, "sh", home.path().to_string_lossy()],
                "timeout_s": 60
            }]}
        });
        std::fs::write(home.servo().join("config.json"), config.to_string()).expect("a config");
        let moving = Self { home, project };
        moving.git(&["init", "--quiet", "--initial-branch=main"]);
        moving.git(&["commit", "--quiet", "--allow-empty", "-m", "first"]);
        moving
    }

    fn git(&self, args: &[&str]) -> Output {
        let ran = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&self.project)
            .output()
            .expect("git runs");
        assert!(ran.status.success(), "{ran:?}");
        ran
    }

    /// The one host there is, once the session that was moved is closed.
    pub(super) fn host_after_it(&self) -> HostRecord {
        eventually("the other session is closed", || {
            self.home.hosts().len() == 1
        });
        self.home.host()
    }

    pub(super) fn mark(&self, name: &str) {
        std::fs::write(self.home.path().join(name), "").expect("a mark");
    }

    pub(super) fn clear(&self, name: &str) {
        std::fs::remove_file(self.home.path().join(name)).expect("it was there");
    }

    pub(super) fn is_marked(&self, name: &str) -> bool {
        self.home.path().join(name).exists()
    }

    fn open(&self, mock: &Mock, args: &[&str]) -> Terminal {
        let program = harness::binary("servo-fixture");
        Terminal::of(&program, self.home.path(), mock, args, |command| {
            command.cwd(&self.project);
        })
    }

    /// The first terminal of the project, whose person trusts it, and the host it has.
    fn trusted(&self, mock: &Mock) -> (Terminal, HostRecord) {
        let mut terminal = self.open(mock, &[]);
        terminal.wait_for("Trust this project");
        terminal.press_until("\u{1b}[B", "\u{203a} Trust");
        terminal.type_at("\r");
        terminal.wait_until_ready();
        eventually("its session is open", || self.home.hosts().len() == 1);
        (terminal, self.home.host())
    }

    /// The worktrees git knows of besides the project itself.
    fn worktree_paths(&self) -> Vec<String> {
        let mut listed = Vec::new();
        // Git fails when a worktree goes while it lists them.
        eventually("the worktrees are listed", || {
            let mut git = Command::new("git");
            git.args(["worktree", "list", "--porcelain"]);
            let ran = git.current_dir(&self.project).output().expect("git runs");
            listed = ran.stdout;
            ran.status.success()
        });
        let listed = String::from_utf8(listed).expect("paths");
        let paths = listed
            .lines()
            .filter_map(|line| line.strip_prefix("worktree "));
        paths.skip(1).map(str::to_owned).collect()
    }

    pub(super) fn worktrees(&self) -> usize {
        self.worktree_paths().len()
    }

    /// The logs of the sessions that are stored.
    fn logs(&self) -> Vec<String> {
        let sessions = std::fs::read_dir(self.home.servo().join("sessions"));
        let mut logs = Vec::new();
        for session in sessions.into_iter().flatten().flatten() {
            logs.extend(std::fs::read_to_string(session.path().join("events.jsonl")));
        }
        logs
    }
}

/// How often `log` has a message of the owner's that says `text`.
fn said(log: &str, text: &str) -> usize {
    let is_it = |line: &&str| line.contains("\"user.message\"") && line.contains(text);
    log.lines().filter(is_it).count()
}

/// Both see both answers in the worktree, and the name and the mode that one of them chose
/// before there was a message.
#[test]
fn the_first_message_takes_everyone_to_the_worktree_with_what_was_chosen_before_it() {
    let moving = Moving::new();
    let mock = Mock::start(vec![says("The first answer."), says("The second answer.")]);
    let (mut one, before) = moving.trusted(&mock);
    // What a hook said is in the log, and a session with a log can be named.
    moving.mark("refuse");
    one.type_at("from the one\r");
    one.wait_for("not now");
    one.wait_for("back in the prompt");
    one.type_at(&"\u{7f}".repeat("from the one".len()));
    one.type_at("/rename tidy the shed\r");
    one.wait_for("tidy the shed");
    one.type_at("/permissions manual\r");
    one.wait_for("Manual permissions");
    let mut other = moving.open(&mock, &["session", "resume", before.session.as_str()]);
    other.wait_until_ready();

    moving.clear("refuse");
    moving.mark("hold");
    one.type_at("from the one\r");
    eventually("the hook is asked", || moving.is_marked("asked"));
    other.type_at("from the other\r");
    other.wait_for("from the other");
    assert_eq!(mock.received(), 0, "it is not settled where it goes");
    moving.clear("hold");

    for terminal in [&mut one, &mut other] {
        terminal.wait_for("The first answer.");
        terminal.wait_for("The second answer.");
        terminal.wait_until_idle();
        terminal.wait_for("Manual permissions");
    }
    let after = moving.host_after_it();
    assert_eq!(after.pid, before.pid);
    assert_ne!(after.session, before.session);
    assert_eq!(moving.worktrees(), 1);
    eventually("the other session left nothing", || {
        moving.logs().len() == 1
    });
    let log = &moving.logs()[0];
    for text in ["from the one", "from the other"] {
        assert_eq!(said(log, text), 1, "{text}: {log}");
    }
    assert!(log.contains("tidy the shed"), "{log}");

    one.type_at("/quit\r");
    assert_eq!(one.wait_for_exit(), 0, "{}", one.last_words());
    eventually("the other still shows it", || {
        moving.home.host().surfaces == 1
    });
    other.wait_until_ready();
    other.type_at("/quit\r");
    assert_eq!(other.wait_for_exit(), 0, "{}", other.last_words());
    eventually("the host ended", || !runs(after.pid));
    eventually("nothing is left", || moving.home.nothing_runs());
}

/// The message was still the person's, so nothing is made for it, and the next one that is
/// sent gets the worktree.
#[test]
fn a_terminal_that_is_killed_while_the_worktree_is_made_leaves_none() {
    let moving = Moving::new();
    let mock = Mock::start(vec![says("The first answer.")]);
    let (mut one, before) = moving.trusted(&mock);
    let mut other = moving.open(&mock, &["session", "resume", before.session.as_str()]);
    // It draws before it is there. The session would end with the first one until then.
    eventually("both are there", || moving.home.host().surfaces == 2);
    other.wait_until_ready();
    // It takes a line before the host counts it, and a session that was never used ends with
    // the last terminal that is counted.
    eventually("both are counted", || moving.home.host().surfaces == 2);
    moving.mark("hold");
    one.type_at("from the one\r");
    eventually("the hook is asked", || moving.is_marked("asked"));
    one.signal("KILL");
    one.wait_for_exit();
    moving.clear("hold");

    eventually("only the other is there", || {
        moving.home.host().surfaces == 1
    });
    eventually("its worktree is gone", || moving.worktrees() == 0);
    let still = moving.home.host();
    assert_eq!((still.pid, &still.session), (before.pid, &before.session));
    assert_eq!(mock.received(), 0, "nobody sent anything");

    other.type_at("from the other\r");
    other.wait_for("The first answer.");
    other.wait_until_idle();
    assert_eq!(moving.worktrees(), 1);
    assert_eq!(moving.host_after_it().pid, before.pid);
    eventually("one session is left", || moving.logs().len() == 1);
    let log = &moving.logs()[0];
    assert_eq!(said(log, "from the other"), 1, "{log}");
    assert_eq!(said(log, "from the one"), 0, "{log}");
    other.type_at("/quit\r");
    assert_eq!(other.wait_for_exit(), 0, "{}", other.last_words());
    eventually("nothing is left", || moving.home.nothing_runs());
}

/// Nobody comes back to a session that was never used, so it ends at once. What was being
/// made for its first message is taken away before the process goes.
#[test]
fn an_unused_session_that_ends_while_its_worktree_is_made_leaves_none() {
    let moving = Moving::new();
    let mock = Mock::start(Vec::new());
    let (mut one, before) = moving.trusted(&mock);
    moving.mark("hold");
    one.type_at("from the one\r");
    eventually("the hook is asked", || moving.is_marked("asked"));
    one.signal("KILL");
    one.wait_for_exit();
    eventually("the session ended", || moving.home.hosts().is_empty());
    assert!(runs(before.pid), "the hook still runs");
    moving.clear("hold");
    eventually("its process ended", || !runs(before.pid));
    assert_eq!(moving.worktrees(), 0);
    assert!(moving.home.nothing_runs());
    let logs = moving.logs();
    assert!(logs.iter().all(|log| said(log, "from the one") == 0));
    assert_eq!(mock.received(), 0);
}

/// Whatever the host was at, a message is in the log of one session, in a worktree, or its
/// person has it still. Nothing that is left keeps the next session from its own.
#[test]
fn a_host_that_is_killed_at_any_moment_of_a_move_loses_no_message() {
    const ROUNDS: u32 = 5;
    let moving = Moving::new();
    let mock = Mock::start((0..=ROUNDS).map(|_| says("An answer.")).collect());
    let (mut terminal, _) = moving.trusted(&mock);
    terminal.type_at("/quit\r");
    assert_eq!(terminal.wait_for_exit(), 0);
    let history = || std::fs::read_to_string(moving.home.servo().join("history"));

    // Another moment in each run of the test.
    let offset = std::process::id() % 80;
    for round in 0..ROUNDS {
        let text = format!("message {round} of many");
        let mut terminal = moving.open(&mock, &[]);
        terminal.wait_until_ready();
        eventually("its session is open", || moving.home.hosts().len() == 1);
        let host = moving.home.host();
        terminal.type_at(&text);
        terminal.wait_for(&text);
        terminal.type_at("\r");
        std::thread::sleep(Duration::from_millis((round * 80 + offset).into()));
        signal(host.pid, "KILL");
        assert_eq!(terminal.wait_for_exit(), 1, "{}", terminal.last_words());

        let logs = moving.logs();
        let has_it: Vec<&String> = logs.iter().filter(|log| said(log, &text) > 0).collect();
        assert!(has_it.len() <= 1, "round {round}: {has_it:?}");
        for log in &has_it {
            assert_eq!(said(log, &text), 1, "round {round}: {log}");
            let first = log.lines().next().expect("it began");
            assert!(
                first.contains("/worktrees/project/"),
                "round {round}: {first}"
            );
        }
        let kept = history().expect("a history");
        assert!(kept.contains(&text), "round {round}: {kept}");
        assert!(moving.home.hosts().is_empty());
    }

    let mut terminal = moving.open(&mock, &[]);
    terminal.wait_until_ready();
    terminal.type_at("the last of them\r");
    terminal.wait_for("An answer.");
    terminal.wait_until_idle();
    moving.host_after_it();
    terminal.type_at("/quit\r");
    assert_eq!(terminal.wait_for_exit(), 0, "{}", terminal.last_words());
    eventually("nothing is left", || moving.home.nothing_runs());

    // A worktree that nobody came to work in is listed like any other, and can be removed.
    for worktree in moving.worktree_paths() {
        let removed = harness::command(moving.home.path(), &mock.base_url())
            .args(["worktree", "rm", "--yes", &worktree])
            .current_dir(&moving.project)
            .output()
            .expect("it runs");
        assert!(removed.status.success(), "{removed:?}");
    }
    assert_eq!(moving.worktrees(), 0);
}

/// One process has had both sessions, and goes on with the second when its terminal is
/// closed. Asked to end, it ends that one, though it was started for the other.
#[test]
fn the_session_that_took_the_place_of_another_goes_on_alone_until_a_signal_ends_it() {
    let moving = Moving::new();
    let mock = Mock::start(vec![says("The answer.")]);
    let (mut one, before) = moving.trusted(&mock);
    one.type_at("go there\r");
    one.wait_for("The answer.");
    let now = moving.host_after_it();
    assert_ne!(now.session, before.session);
    assert_eq!(now.pid, before.pid);
    drop(one);
    eventually("nobody shows it", || moving.home.host().surfaces == 0);
    signal(now.pid, "TERM");
    eventually("it ended", || !runs(now.pid));
    assert!(!now.socket.exists() && !before.socket.exists());
    assert!(moving.home.hosts().is_empty());
}

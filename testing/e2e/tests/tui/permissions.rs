//! A person answering for a command before it runs, at a real terminal.

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{says, to};
use servo_agent_e2e::common::scenario::ToolCall;

use super::*;

const ASKED: &str = "Run this command?";
const DOWN: &str = "\u{1b}[B";
const ESC: &str = "\u{1b}";
const CTRL_P: &str = "\u{10}";
const CTRL_Y: &str = "\u{19}";

struct World {
    scratch: tempfile::TempDir,
    mock: Mock,
}

impl World {
    fn new(config: &str, replies: Vec<Reply>) -> Self {
        let scratch = tempfile::TempDir::new().expect("a scratch directory");
        std::fs::create_dir_all(scratch.path().join(".servo")).expect("the home");
        // One with comments in it is left as it is.
        let config = match serde_json::from_str::<Value>(config) {
            Ok(mut read) => {
                read["tui"] = harness::mode_in_the_title_line();
                read.to_string()
            }
            Err(_) => config.to_owned(),
        };
        std::fs::write(scratch.path().join(".servo/config.json"), config).expect("the config");
        Self {
            scratch,
            mock: Mock::start(replies),
        }
    }

    fn manual(replies: Vec<Reply>) -> Self {
        let config = json!({
            "sandbox": {"mode": "none"},
            "permissions": {"mode": "manual"},
        });
        Self::new(&config.to_string(), replies)
    }

    fn path(&self) -> &Path {
        self.scratch.path()
    }

    fn has(&self, name: &str) -> bool {
        self.path().join(name).exists()
    }

    fn wait_for(&self, name: &str) {
        let deadline = Instant::now() + PATIENCE;
        while !self.has(name) {
            assert!(Instant::now() < deadline, "{name} was never made");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.path().join(name), text).expect("a file");
    }

    fn open(&self, args: &[&str]) -> Surface {
        let mut surface = Surface::start_in(self.path(), self.path(), args, &self.mock);
        surface.wait_for(SETTLED);
        surface
    }

    /// The id of the one session there is.
    fn session(&self) -> String {
        std::fs::read_dir(self.path().join(".servo/sessions"))
            .expect("the store")
            .filter_map(Result::ok)
            .find(|entry| entry.path().join("events.jsonl").is_file())
            .expect("a session")
            .file_name()
            .to_string_lossy()
            .into_owned()
    }

    fn servo(&self, args: &[&str]) -> String {
        let output = harness::command_for("servo", self.path(), &self.mock.base_url())
            .args(args)
            .output()
            .expect("servo runs");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    fn done(&self) {
        assert!(
            self.mock.failures().is_empty(),
            "{:?}",
            self.mock.failures()
        );
    }
}

fn runs(command: &str) -> Reply {
    Reply {
        tool_calls: vec![ToolCall {
            name: "bash".to_owned(),
            arguments: json!({"command": command, "description": "Try it"}),
        }],
        ..Reply::default()
    }
}

/// `text`, once the newest result reads like `result`.
fn after(result: &str, text: &str) -> Reply {
    Reply {
        assert: Assert {
            last_tool_result: Some(result.to_owned()),
            ..Assert::default()
        },
        text: Some(text.to_owned()),
        ..Reply::default()
    }
}

fn leave(mut surface: Surface) {
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// No with a reason, once, and for the session; the last one is still in force
/// after the session is opened again, until it is forgotten.
#[test]
pub(super) fn an_answer_for_the_session_outlives_the_process_until_it_is_forgotten() {
    let world = World::manual(vec![
        runs("if true; then touch refused; fi"),
        after(
            "(?s)the user refused .touch refused.: not here",
            "first done",
        ),
        runs("touch once"),
        after("^exit=0", "second done"),
        runs("touch kept"),
        after("^exit=0", "third done"),
        runs("touch kept"),
        after("^exit=0", "fourth done"),
        runs("touch kept"),
        after("^exit=0", "fifth done"),
        runs("touch kept"),
        after("the user refused", "sixth done"),
    ]);
    let mut surface = world.open(&[]);

    surface.type_at("one\r");
    surface.wait_for(ASKED);
    surface.wait_for_selected("No");
    surface.wait_for("Command: if true; then touch refused; fi");
    // A mark that moved says the box takes keys; `Tab` goes to the reason from any mark.
    surface.mark(DOWN, "Once");
    surface.type_at("\t");
    surface.type_at("not here");
    surface.wait_for("not here");
    surface.press_until_gone("\r", ASKED);
    surface.wait_for("first done");
    surface.wait_until_idle();
    assert!(!world.has("refused"));

    surface.type_at("two\r");
    surface.wait_for("Command: touch once");
    surface.mark(DOWN, "Once");
    surface.press_until_gone("\r", ASKED);
    surface.wait_for("second done");
    surface.wait_until_idle();
    assert!(world.has("once"));

    surface.type_at("three\r");
    surface.wait_for("Command: touch kept");
    surface.mark(DOWN, "This session");
    surface.press_until_gone("\r", ASKED);
    surface.wait_for("covers touch kept");
    surface.press_until_gone("\r", "covers touch kept");
    surface.wait_for("third done");
    surface.wait_until_idle();

    surface.type_at("four\r");
    surface.wait_for("fourth done");
    surface.wait_until_idle();
    leave(surface);

    let mut surface = world.open(&["session", "resume"]);
    surface.type_at("five\r");
    surface.wait_for("fifth done");
    surface.wait_until_idle();
    surface.type_at("/permissions\r");
    surface.wait_for("Permissions › Mode");
    surface.type_at(DOWN);
    surface.wait_for("Permissions › Rules");
    surface.type_at("\r");
    surface.wait_for("Allowed for this session");
    surface.wait_for("✓ touch");
    surface.type_at("\u{3}");
    surface.wait_until_gone("Allowed for this session");
    surface.type_at("/permissions forget --all\r");
    surface.wait_for("Forgot 1 answer");
    surface.type_at("six\r");
    surface.wait_for(ASKED);
    surface.type_at(ESC);
    surface.wait_for("sixth done");
    world.done();
    leave(surface);
}

/// A wider glob covers what the suggestion did not, a `deny` added later beats it,
/// and a fork starts without it.
#[test]
fn an_edited_answer_covers_more_until_an_entry_denies_it_and_a_fork_has_none() {
    let world = World::manual(vec![
        runs("mkdir ab"),
        after("^exit=0", "first done"),
        runs("mkdir ac"),
        after("^exit=0", "second done"),
        runs("mkdir ba"),
        after("the user refused", "third done"),
        runs("mkdir ad"),
        after("the user refused", "fork done"),
        runs("mkdir ae"),
        after("refused by the entry", "fourth done"),
    ]);
    let mut surface = world.open(&[]);
    surface.type_at("one\r");
    surface.wait_for("Command: mkdir ab");
    surface.mark(DOWN, "This session");
    surface.press_until_gone("\r", ASKED);
    surface.wait_for("covers mkdir ab");
    // The globs are a box of their own, which takes nothing typed before it was on
    // screen with nothing left to read.
    surface.settle(Duration::from_millis(200));
    surface.type_at(" b");
    surface.wait_for("does not cover mkdir ab");
    surface.type_at("\u{7f}a*");
    surface.wait_for("│ mkdir a*");
    surface.wait_until_gone("does not cover");
    surface.press_until_gone("\r", "Allow for this session");
    surface.wait_for("first done");
    surface.wait_until_idle();
    surface.type_at("two\r");
    surface.wait_for("second done");
    surface.wait_until_idle();
    surface.type_at("three\r");
    surface.wait_for("Command: mkdir ba");
    surface.type_at(ESC);
    surface.wait_for("third done");
    surface.wait_until_idle();
    leave(surface);

    let id = world.session();
    let forked = world.servo(&["session", "fork", &id]);
    let fork = forked
        .rsplit_once("servo session resume ")
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .unwrap_or_else(|| panic!("the fork names how to resume it: {forked}"))
        .to_owned();
    let mut surface = world.open(&["session", "resume", &fork]);
    surface.wait_for("Manual permissions");
    surface.type_at("four\r");
    surface.wait_for("Command: mkdir ad");
    surface.type_at(ESC);
    surface.wait_for("fork done");
    surface.wait_until_idle();
    leave(surface);

    let config = json!({
        "sandbox": {"mode": "none"},
        "permissions": {"mode": "manual", "commands": {"mkdir": "deny"}},
    });
    std::fs::write(world.path().join(".servo/config.json"), config.to_string())
        .expect("the config");
    let mut surface = world.open(&["session", "resume", &id]);
    surface.type_at("five\r");
    surface.wait_for("fourth done");
    surface.wait_until_idle();
    world.done();
    leave(surface);
}

/// The log is what holds an answer, so one is in force after Servo was killed.
#[test]
fn an_answer_and_a_mode_survive_a_killed_servo() {
    let world = World::new(
        "{\"sandbox\": {\"mode\": \"none\"}}",
        vec![
            runs("touch kept"),
            after("^exit=0", "first done"),
            runs("touch kept"),
            runs("mkdir other"),
            after("the user refused", "second done"),
        ],
    );
    let mut surface = world.open(&["--permissions", "manual"]);
    surface.type_at("one\r");
    surface.wait_for("Command: touch kept");
    surface.mark(DOWN, "This session");
    surface.press_until_gone("\r", ASKED);
    surface.wait_for("covers touch kept");
    surface.press_until_gone("\r", "Allow for this session");
    surface.wait_for("first done");
    surface.wait_until_idle();
    surface.child.kill().expect("it is stopped");
    surface.child.wait().expect("it is gone");
    drop(surface);

    let mut surface = world.open(&["session", "resume"]);
    surface.wait_for("Manual permissions");
    surface.type_at("two\r");
    surface.wait_for("Command: mkdir other");
    surface.type_at(ESC);
    surface.wait_for("second done");
    surface.wait_until_idle();
    world.done();
    leave(surface);
}

/// "Always" writes an entry to the owner's file, leaves the rest of it alone, and
/// holds without a reload.
#[test]
pub(super) fn always_writes_an_entry_and_keeps_the_files_comments() {
    let world = World::new(
        "{\n  // no sandbox on this machine\n  \"sandbox\": {\"mode\": \"none\"},\n  \
         \"permissions\": {\"mode\": \"manual\"}\n}\n",
        vec![
            runs("touch kept"),
            after("^exit=0", "first done"),
            runs("touch kept"),
            after("^exit=0", "second done"),
        ],
    );
    let mut surface = world.open(&[]);

    surface.type_at("one\r");
    surface.wait_for(ASKED);
    surface.mark(DOWN, "Always");
    surface.press_until_gone("\r", ASKED);
    surface.wait_for("in your config");
    surface.press_until_gone("\r", "in your config");
    surface.wait_for("first done");
    surface.wait_until_idle();
    surface.type_at("two\r");
    surface.wait_for("second done");
    surface.wait_until_idle();

    let config = std::fs::read_to_string(world.path().join(".servo/config.json")).expect("read");
    assert!(config.contains("// no sandbox on this machine"), "{config}");
    assert!(config.contains("\"allow\""), "{config}");
    world.done();
    leave(surface);
}

/// The mode can change while a turn runs, and applies from the next command.
#[test]
pub(super) fn a_key_and_a_flag_choose_the_mode_and_the_status_row_shows_it() {
    let world = World::new(
        r#"{"sandbox": {"mode": "none"}, "permissions": {"mode": "all"}}"#,
        vec![
            runs("touch started; sleep 3"),
            runs("touch made"),
            after("the user refused", "first done"),
            runs("touch made"),
            after("^exit=0", "second done"),
        ],
    );
    let mut surface = world.open(&[]);
    assert!(!surface.screen.text().contains("Manual"));

    surface.type_at("go\r");
    world.wait_for("started");
    surface.type_at(CTRL_P);
    surface.wait_for("Auto permissions");
    surface.type_at(CTRL_P);
    surface.wait_for("Manual permissions");
    surface.wait_for("Command: touch made");
    surface.type_at(ESC);
    surface.wait_for("first done");
    surface.wait_until_idle();
    surface.type_at("/permissions all\r");
    surface.wait_until_gone("Manual permissions");
    surface.type_at("again\r");
    surface.wait_for("second done");
    surface.wait_until_idle();
    leave(surface);

    let mut surface = world.open(&["--permissions", "manual"]);
    surface.wait_for("Manual permissions");
    // What the owner types is theirs.
    surface.type_at("!touch typed\r");
    surface.wait_until_idle();
    world.wait_for("typed");
    assert!(!surface.screen.text().contains(ASKED));
    world.done();
    leave(surface);
}

/// With `worktree.auto` on, the first prompt moves to another session, and a mode
/// chosen before it goes along.
#[test]
pub(super) fn a_mode_chosen_before_the_first_prompt_holds_in_the_worktree() {
    let config = json!({"sandbox": {"mode": "none"}, "worktree": {"auto": true}});
    let world = World::new(
        &config.to_string(),
        vec![
            runs("touch made"),
            after("the user refused", "answered in the worktree"),
        ],
    );
    let repo = world.path().join("proj");
    std::fs::create_dir_all(&repo).expect("a directory");
    git_in(&repo, &["init", "--quiet", "--initial-branch=main"]);
    git_in(
        &repo,
        &["commit", "--quiet", "--allow-empty", "-m", "first"],
    );
    let mut surface = Surface::start_in(&repo, world.path(), &[], &world.mock);
    surface.trust_the_project();
    surface.wait_for(SETTLED);

    surface.type_at("/permissions manual\r");
    surface.wait_for("Manual permissions");
    surface.type_at("go\r");
    surface.wait_for("Command: touch made");
    assert_eq!(worktrees_of(world.path()).len(), 1);
    surface.wait_for("Asked by permission mode manual");
    surface.type_at(ESC);
    surface.wait_for("answered in the worktree");
    surface.wait_until_idle();
    world.done();
    leave(surface);
}

/// A project can ask for a stricter mode, and the owner can still choose another
/// for their own session.
#[test]
fn the_owner_can_choose_another_mode_than_their_project() {
    let world = World::new("{\"sandbox\": {\"mode\": \"none\"}}", Vec::new());
    world.write(".servo.json", "{\"permissions\": {\"mode\": \"manual\"}}");
    let mut surface = Surface::start_in(world.path(), world.path(), &[], &world.mock);
    surface.trust_the_project();
    surface.wait_for("Manual permissions");
    surface.type_at("/permissions all\r");
    surface.wait_for("All permissions");
    leave(surface);
}

/// A script can take as long as the owner does: the call's time does not run
/// while it waits for them.
#[test]
fn a_scripts_command_waits_for_the_owner_past_the_calls_timeout() {
    let config = json!({
        "sandbox": {"mode": "none"},
        "bash": {"default_timeout_s": 2},
        "permissions": {"commands": {"job start": "ask"}},
    });
    let world = World::new(
        &config.to_string(),
        vec![runs("sh ./x.sh"), after("(?s)^exit=0.*code=0", "it ran")],
    );
    world.write("x.sh", "job start -- touch made; echo code=$?\n");
    let mut surface = world.open(&[]);

    surface.type_at("go\r");
    surface.wait_for(ASKED);
    surface.wait_for("job start -- touch made");
    std::thread::sleep(Duration::from_secs(3));
    surface.mark(DOWN, "Once");
    surface.press_until_gone("\r", ASKED);
    surface.wait_for("it ran");
    world.done();
    leave(surface);
}

/// The sandbox stops a script at a file the line never named, and the owner can
/// let the whole command run again.
#[test]
fn a_guarded_file_a_script_ran_into_is_the_owners_to_allow() {
    if !servo_agent_e2e::common::harness::has_sandbox() {
        return;
    }
    let config = json!({"permissions": {"files": {"migrations/**": "ask"}}});
    let world = World::new(
        &config.to_string(),
        vec![
            runs("sh ./x.sh || true"),
            after("(?s)^exit=0.*Not run again|not run again", "first done"),
            runs("sh ./x.sh || true"),
            after(
                "(?s)^exit=0.*running the whole command again",
                "second done",
            ),
        ],
    );
    std::fs::create_dir_all(world.path().join("migrations")).expect("a folder");
    world.write("migrations/1.sql", "one\n");
    world.write("x.sh", "echo two > migrations/1.sql\n");
    let read = || std::fs::read_to_string(world.path().join("migrations/1.sql")).expect("read");
    let mut surface = world.open(&[]);

    surface.type_at("one\r");
    surface.wait_for("Run this command again?");
    surface.type_at(ESC);
    surface.wait_for("first done");
    surface.wait_until_idle();
    assert_eq!(read(), "one\n");

    surface.type_at("two\r");
    surface.wait_for("Run this command again?");
    surface.mark(DOWN, "Once");
    surface.press_until_gone("\r", "Run this command again?");
    surface.wait_for("second done");
    assert_eq!(read(), "two\n");
    world.done();
    leave(surface);
}

/// Starting an agent is not asked about, and what one runs is.
fn leading(replies: Vec<Reply>) -> World {
    let config = json!({
        "sandbox": {"mode": "none"},
        "permissions": {"mode": "manual", "commands": {"agent": "allow"}},
    });
    World::new(&config.to_string(), replies)
}

/// Two agents ask while the person writes. Nothing comes over the line until they press
/// the key, and what they allow for the session answers for both.
#[test]
pub(super) fn what_two_agents_ask_waits_for_the_owner_and_one_answer_settles_both() {
    let world = leading(vec![
        to(
            "lead it",
            runs("agent start 'sweep up'; agent start 'wipe down'"),
        ),
        to("lead it", says("both are at it")),
        to("sweep up", runs("touch swept")),
        to("sweep up", says("it is swept")),
        to("wipe down", runs("touch wiped")),
        to("wipe down", says("it is wiped")),
        to("lead it", says("noted")),
        to("lead it", says("noted")),
    ]);
    let mut surface = world.open(&[]);

    surface.type_at("lead it\rhalf a");
    surface.wait_for("2 agents need permission");
    surface.type_at(" line");
    surface.wait_for("half a line");
    let screen = surface.screen.text();
    assert!(!screen.contains(ASKED), "{screen}");

    surface.type_at(CTRL_Y);
    surface.wait_for(ASKED);
    surface.wait_for("1 of 2");
    surface.wait_for("Agent:   ");
    surface.mark(DOWN, "This session");
    surface.press_until_gone("\r", ASKED);
    surface.wait_for("covers touch");
    surface.press_until_gone("\r", "Allow for this session");
    world.wait_for("swept");
    world.wait_for("wiped");
    surface.wait_until_gone("need permission");
    surface.wait_for("half a line");
    world.done();
    drop(surface);
}

/// A question goes with the agent that asked it, and the command never runs.
#[test]
fn an_agent_that_is_stopped_takes_its_question_with_it() {
    let world = leading(vec![
        to("lead it", runs("agent start 'sweep up'")),
        to("lead it", says("it is at it")),
        to("sweep up", runs("touch swept")),
        to("lead it", runs("agent stop 1")),
        to("lead it", says("it is stopped")),
        to("lead it", says("noted")),
    ]);
    let mut surface = world.open(&[]);

    surface.type_at("lead it\rcall it off");
    surface.wait_for("1 agent needs permission");
    surface.wait_for("it is at it");
    surface.wait_until_idle();
    surface.type_at("\r");
    surface.wait_for("Servo refused this for agent 1: touch swept");
    surface.wait_until_gone("needs permission");
    surface.wait_for("it is stopped");
    assert!(!world.has("swept"));
    world.done();
    drop(surface);
}

/// A rule that the owner adds on the page is in their config and holds from the next
/// command, and so do a mode and a change to that rule. Nothing takes a reload.
#[test]
fn what_is_changed_on_the_page_holds_from_the_next_command() {
    let world = World::new(
        "{\"sandbox\": {\"mode\": \"none\"}}",
        vec![
            runs("touch refused"),
            after("refused by the entry", "first done"),
            runs("touch made"),
            after("^exit=0", "second done"),
        ],
    );
    let config = || {
        let text = std::fs::read_to_string(world.path().join(".servo/config.json"));
        serde_json::from_str::<serde_json::Value>(&text.expect("the config")).expect("JSON")
    };
    let mut surface = world.open(&[]);
    surface.type_at("/permissions\r");
    surface.wait_for("a Add rule");
    surface.type_at("a");
    surface.wait_for("What is the rule about?");
    surface.type_at("\r");
    surface.wait_for("Which command?");
    surface.type_at("touch\r");
    surface.wait_for("What should happen to touch?");
    surface.type_at("\u{1b}[A");
    surface.press_until_gone("\r", "What should happen to touch?");
    surface.wait_for("Saved in ~/.servo/config.json. It applies from the next command");
    surface.wait_for("Permissions › Rules");
    surface.wait_for("✗ touch");
    assert_eq!(
        config()["permissions"]["commands"],
        json!({"touch": "deny"})
    );

    // What the session would do with a command is said while it is typed.
    surface.type_at("c");
    surface.wait_for("What would happen to this command?");
    surface.type_at("ls && touch x");
    surface.wait_for("It would be refused.");
    surface.wait_for("One refused part refuses the whole line.");
    surface.type_at(ESC);
    surface.wait_until_gone("What would happen to this command?");
    surface.type_at("\u{3}");
    surface.wait_for(SETTLED);
    assert!(!world.has("x"), "nothing of it was run");

    surface.type_at("go\r");
    surface.wait_for("first done");
    surface.wait_until_idle();
    assert!(!world.has("refused"));

    surface.type_at("/permissions\r");
    surface.wait_for("Permissions › Mode");
    surface.type_at(DOWN);
    surface.wait_for("Permissions › Rules");
    surface.type_at("\r");
    surface.wait_for("Permissions › Rules › touch");
    surface.type_at("\r");
    surface.wait_for("Enter Change");
    surface.type_at("\r");
    surface.wait_for("Remove the rule");
    surface.type_at(DOWN);
    surface.type_at(DOWN);
    surface.press_until_gone("\r", "Remove the rule");
    surface.wait_for("Saved in ~/.servo/config.json. It applies from the next command");
    surface.type_at("\u{3}");
    surface.wait_for(SETTLED);
    assert_eq!(
        config()["permissions"]["commands"],
        json!({"touch": "allow"})
    );
    surface.type_at("again\r");
    surface.wait_for("second done");
    surface.wait_until_idle();
    assert!(world.has("made"));
    world.done();
    leave(surface);
}

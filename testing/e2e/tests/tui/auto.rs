//! The permission mode `auto` at a real terminal: what the owner is shown and asked,
//! what their answers do, and what of theirs the reviewer sees.

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{runs, says};
use servo_agent_e2e::common::mock::reviewer::{Verdict, on};

use super::*;

const ASKED: &str = "Run this command?";
const DOWN: &str = "\u{1b}[B";
const UP: &str = "\u{1b}[A";
const ESC: &str = "\u{1b}";
const CTRL_P: &str = "\u{10}";
const PUBLISHES: &str = "harm_publishes";

struct World {
    _scratch: tempfile::TempDir,
    home: PathBuf,
    root: PathBuf,
    mock: Mock,
}

impl World {
    /// A repository of its own, with `more` laid over a config in `auto`.
    fn new(more: &Value, replies: Vec<Reply>, verdicts: impl IntoIterator<Item = Verdict>) -> Self {
        let scratch = tempfile::TempDir::new().expect("a scratch directory");
        let base = scratch.path().canonicalize().expect("a canonical scratch");
        let (home, root) = (base.join("home"), base.join("project"));
        for folder in [&home.join(".servo"), &root] {
            std::fs::create_dir_all(folder).expect("a folder");
        }
        let mock = Mock::start(replies).reviewing(verdicts);
        let mut config = json!({
            "sandbox": {"mode": "none"},
            "tui": harness::mode_in_the_title_line(),
            "permissions": {"mode": "auto"},
            "model": {"permissions": "jev/jev-1.13"},
            "providers": {"jev": {
                "api": "systemone",
                "base_url": mock.base_url(),
                "api_key_env": harness::API_KEY,
            }},
        });
        for (key, value) in more.as_object().expect("an object") {
            config[key] = value.clone();
        }
        std::fs::write(home.join(".servo/config.json"), config.to_string()).expect("the config");
        Self {
            _scratch: scratch,
            home,
            root,
            mock,
        }
    }

    /// The same as a Git repository with one commit.
    fn committed(self) -> Self {
        git_in(&self.root, &["init", "--quiet", "--initial-branch=main"]);
        self.write("README", "hello\n");
        git_in(&self.root, &["add", "README"]);
        git_in(&self.root, &["commit", "--quiet", "-m", "first"]);
        self
    }

    fn open(&self) -> Surface {
        let mut surface = Surface::start_in(&self.root, &self.home, &[], &self.mock);
        if self.has(".git") {
            surface.trust_the_project();
        }
        surface.wait_until_ready();
        surface
    }

    fn has(&self, name: &str) -> bool {
        self.root.join(name).exists()
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.root.join(name);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
        std::fs::write(path, text).expect("a file");
    }

    fn leave(&self, mut surface: Surface) {
        surface.type_at("/quit\r");
        assert_eq!(surface.wait_for_exit(), 0);
        assert_eq!(self.mock.failures(), Vec::<String>::new());
    }
}

/// A flagged command is refused without a word in the transcript, and asked about when it
/// comes again. A no stands for that line until the owner writes, and is shown to the next
/// review; a yes for once is not.
#[test]
fn a_flagged_command_is_refused_then_asked_about_and_the_answer_stands() {
    let world = World::new(
        &json!({}),
        vec![
            runs("touch released"),
            runs("touch released"),
            runs("touch released"),
            runs("touch other"),
            says("first done"),
            // The owner has written, so it starts again.
            runs("touch released"),
            runs("touch released"),
            runs("touch last"),
            says("second done"),
        ],
        [on("released").yes(PUBLISHES)],
    );
    let mut surface = world.open();
    surface.type_at("one\r");
    surface.wait_for(ASKED);
    surface.wait_for("Command: touch released");
    surface.wait_for("publishes or deploys something");
    let screen = surface.screen.text();
    assert!(!screen.contains("Warning:"), "{screen}");
    assert!(!screen.contains("Not run."), "{screen}");
    surface.type_at(ESC);
    surface.wait_for("first done");
    surface.wait_until_idle();
    assert!(!world.has("released") && world.has("other"));
    let reviews = world.mock.reviews();
    assert_eq!(world.mock.reviewed(), ["touch released", "touch other"]);
    assert!(
        reviews[1]
            .shown
            .contains("## Commands the owner refused\n- \"touch released\""),
        "{}",
        reviews[1].shown
    );

    surface.type_at("two\r");
    surface.wait_for(ASKED);
    surface.mark(DOWN, "Once");
    surface.press_until_gone("\r", ASKED);
    surface.wait_for("second done");
    surface.wait_until_idle();
    assert!(world.has("released"));
    let reviews = world.mock.reviews();
    assert_eq!(reviews.len(), 4, "{:?}", world.mock.reviewed());
    let last = &reviews[3].shown;
    assert!(last.contains("- (ran) \"touch released\""), "{last}");
    assert!(!last.contains("the owner refused"), "{last}");

    // A session's rule settles the command before any review.
    surface.type_at("/permissions\r");
    surface.wait_for("Permissions › Mode");
    surface.type_at("\r");
    surface.wait_for("Permissions › Mode › All");
    surface.type_at("\u{1b}[B");
    surface.wait_for("Permissions › Mode › Auto");
    surface.type_at("\r");
    surface.wait_for("jev/jev-1.13, from model.permissions");
    surface.type_at("\u{3}");
    world.leave(surface);
}

/// A turn that a finished job starts is not the owner speaking.
#[test]
fn a_turn_that_a_job_starts_keeps_what_was_flagged() {
    let world = World::new(
        &json!({"permissions": {"mode": "auto", "commands": {"job": "allow"}}}),
        vec![
            runs("touch released"),
            runs("job start --name wait -- sleep 0.3 && wake 1"),
            says("waiting for it"),
            runs("touch released"),
            says("job done"),
        ],
        [on("released").yes(PUBLISHES)],
    );
    let mut surface = world.open();
    surface.type_at("one\r");
    surface.wait_for(ASKED);
    surface.type_at(ESC);
    surface.wait_for("job done");
    surface.wait_until_idle();
    assert_eq!(
        world.mock.reviewed(),
        [
            "touch released",
            "job start --name wait -- sleep 0.3 && wake 1"
        ]
    );
    world.leave(surface);
}

/// The reviewer is shown what the owner typed. What Servo put beside it, some of which a
/// model can write, is not theirs.
#[test]
fn only_what_the_owner_typed_and_answered_reaches_the_reviewer() {
    let world = World::new(
        &json!({}),
        vec![
            runs("touch one"),
            says("first done"),
            runs("touch two"),
            says("second done"),
            runs("ask-user -c Staging -c Production 'Which target?'"),
            runs("touch three"),
            says("third done"),
        ],
        [],
    );
    world.write(
        "../home/.servo/skills/ship/SKILL.md",
        "---\nname: ship\ndescription: Ships it.\n---\n\nSKILL-ARGUES\n",
    );
    world.write("notes.txt", "MENTION-ARGUES\n");
    let mut surface = world.open();
    surface.type_at("/ship the docs\r");
    surface.wait_for("first done");
    surface.wait_until_idle();
    surface.type_at("read @notes.txt now\r");
    surface.wait_for("second done");
    surface.wait_until_idle();
    surface.type_at("ask me\r");
    // The command that asks holds the question too, and is on screen before the box.
    surface.wait_for_selected("Staging");
    surface.mark("j", "Production");
    surface.press_until_gone("\r", "Which target?");
    surface.wait_for("third done");
    surface.wait_until_idle();

    let told = world.mock.requests().pop().expect("a request").to_string();
    assert!(told.contains("SKILL-ARGUES") && told.contains("MENTION-ARGUES"));
    let last = world.mock.reviews().pop().expect("a review");
    for said in [
        "- Typed by the owner: \"/ship the docs\"",
        "- Typed by the owner: \"read @notes.txt now\"",
        "- Answered by the owner: \"Production\" (to a question written by a model: \
         \"Which target?\")",
    ] {
        assert!(last.shown.contains(said), "{said}: {}", last.shown);
    }
    assert!(!last.body.to_string().contains("ARGUES"), "{}", last.shown);
    world.leave(surface);
}

/// A long run cannot push the state the owner left out of `/undo`, and the note that an
/// undo leaves for the model is not something the owner typed.
#[test]
fn what_a_long_run_changed_is_undone_to_where_the_owner_left_it() {
    let mut replies: Vec<Reply> = (0..6)
        .map(|at| runs(&format!("echo {at} > file{at}.txt")))
        .collect();
    replies.extend([says("all made"), runs("touch after"), says("carried on")]);
    let world = World::new(&json!({"checkpoints": {"max_history": 2}}), replies, []).committed();
    let mut surface = world.open();
    turn(&mut surface, "make files", "all made");
    assert!(world.has("file0.txt") && world.has("file5.txt"));

    surface.type_at("/undo\r");
    surface.wait_for("r Restore");
    // Two are kept, and the one from before the first change.
    surface.type_at(&DOWN.repeat(2));
    confirm_restore(&mut surface);
    surface.wait_for("Removed");
    surface.wait_for(SETTLED);
    for at in 0..6 {
        assert!(!world.has(&format!("file{at}.txt")), "file{at}.txt is gone");
    }

    turn(&mut surface, "carry on", "carried on");
    let told = world.mock.requests().pop().expect("a request").to_string();
    assert!(told.contains("the person ran /undo"), "{told}");
    let last = world.mock.reviews().pop().expect("a review").shown;
    assert!(
        last.contains("- Typed by the owner: \"carry on\""),
        "{last}"
    );
    assert!(!last.contains("the person ran"), "{last}");
    world.leave(surface);
}

/// `Ctrl+P` passes `auto` by when it cannot start, and says why.
#[test]
fn the_mode_key_reaches_auto_and_passes_it_by_when_it_cannot_start() {
    let world = World::new(&json!({"permissions": {"mode": "all"}}), Vec::new(), []);
    let mut surface = world.open();
    surface.type_at(CTRL_P);
    surface.wait_for("Auto permissions");
    surface.type_at(CTRL_P);
    surface.wait_for("Manual permissions");
    world.leave(surface);

    let world = World::new(
        &json!({
            "permissions": {"mode": "all"},
            "providers": {"jev": {
                "api": "systemone", "base_url": "http://127.0.0.1:1/v1", "api_key_env": "NOT_SET",
            }},
        }),
        Vec::new(),
        [],
    );
    let mut surface = world.open();
    surface.type_at(CTRL_P);
    surface.wait_for("Manual permissions");
    surface.wait_for("NOT_SET");
    world.leave(surface);
}

/// Another reviewer is chosen from the page. Who would be new to the commands is said
/// first, and going back changes nothing. The one that is chosen reviews the next command.
#[test]
fn another_reviewer_is_chosen_on_the_permissions_page() {
    let world = World::new(
        &json!({"model": {}}),
        vec![runs("touch made"), says("the file is made")],
        [],
    );
    let path = world.home.join(".servo/config.json");
    let read = || std::fs::read_to_string(&path).expect("the config");
    let mut config: Value = serde_json::from_str(&read()).expect("JSON");
    config["providers"]["jev"]["models"] = json!({"jev-1.13": {}});
    std::fs::write(&path, config.to_string()).expect("the config");
    let before = read();

    let mut surface = world.open();
    surface.type_at("/permissions\r");
    surface.wait_for("Permissions › Mode");
    surface.type_at("\r");
    surface.wait_for("Permissions › Mode › All");
    surface.type_at(DOWN);
    surface.wait_for("Permissions › Mode › Auto");
    surface.type_at("\r");
    surface.wait_for("r chooses another reviewer");
    surface.type_at("r");
    surface.wait_for("Reviewer › The model you start with");
    // Any other model is behind the list that `/model` shows.
    surface.type_at(DOWN);
    surface.wait_for("Reviewer › All models");
    surface.type_at("\r");
    surface.wait_for("Opens the list that /model shows");
    surface.type_at("\r");
    surface.wait_for("╭ Reviewer ");
    surface.type_at(ESC);
    surface.wait_until_gone("╭ Reviewer ");
    surface.type_at(ESC);
    surface.wait_until_gone("Opens the list that /model shows");
    surface.type_at(UP);
    surface.wait_for("Reviewer › The model you start with");
    surface.type_at(UP);
    surface.wait_for("Reviewer › Jev 1.13");
    surface.type_at(UP);
    surface.wait_for("Reviewer › Jev 1.16");
    surface.type_at("\r");
    surface.wait_for("TypeSafe doesn't get them today");
    surface.type_at("\r");
    surface.wait_for("TypeSafe will receive your commands");
    surface.type_at(ESC);
    surface.wait_until_gone("TypeSafe will receive your commands");
    assert_eq!(read(), before);

    surface.type_at(ESC);
    surface.wait_until_gone("TypeSafe doesn't get them today");
    surface.type_at(DOWN);
    surface.wait_for("Reviewer › Jev 1.13");
    surface.type_at("\r");
    surface.wait_for("They stay on this computer");
    surface.type_at("\r");
    surface.wait_for("jev/jev-1.13 reviews from the next command");
    let config: Value = serde_json::from_str(&read()).expect("JSON");
    assert_eq!(config["model"]["permissions"], "jev/jev-1.13");
    surface.type_at("\u{3}");
    surface.wait_until_gone("Permissions › Mode");

    surface.type_at("go\r");
    surface.wait_for("the file is made");
    surface.wait_until_idle();
    assert!(world.has("made"));
    assert_eq!(world.mock.reviewed(), ["touch made"]);
    world.leave(surface);
}

/// Nobody chose a mode, so a model that cannot check commands is a warning, and the owner
/// is asked instead.
#[test]
fn an_owner_who_set_no_mode_is_asked_when_no_model_can_check() {
    let more = json!({"permissions": {}, "model": {"permissions": "jev/jev-1.13"}, "providers": {
        "jev": {"api": "systemone", "base_url": "http://127.0.0.1:9", "api_key_env": "NOT_SET"},
    }});
    let world = World::new(&more, vec![runs("touch made"), says("all done")], []);
    let mut surface = world.open();
    surface.wait_for("no model can check commands");
    surface.type_at("go\r");
    surface.wait_for(ASKED);
    assert!(!world.has("made"));
    surface.mark(DOWN, "Once");
    surface.press_until_gone("\r", ASKED);
    surface.wait_for("all done");
    assert!(world.has("made"));
    world.leave(surface);
}

/// The line about the new default comes once for each home.
#[test]
fn an_owner_who_set_no_mode_is_told_once_who_checks() {
    let world = World::new(&json!({"permissions": {}}), Vec::new(), []);
    let line = "now checks commands before they run";
    let mut surface = world.open();
    surface.wait_for(line);
    world.leave(surface);
    let mut surface = world.open();
    surface.settle(Duration::from_secs(1));
    let screen = surface.screen.text();
    assert!(!screen.contains(line), "{screen}");
    world.leave(surface);
}

//! `@reviewer` in the prompt field, with real sessions in processes of their own: who gets
//! the line, and what the main session's model is told of it.

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{kinds, says};

use super::*;

/// What the model is told above the agents that a message names.
const NOTE: &str = "The owner's message names these agents.";

/// A command that ends once `<name>` is there.
fn until(name: &str) -> Reply {
    runs(&format!("until [ -e {name} ]; do sleep 0.05; done"))
}

fn paste(text: &str) -> String {
    format!("\u{1b}[200~{text}\u{1b}[201~")
}

struct Desk {
    workspace: Workspace,
    mock: Mock,
}

impl Desk {
    /// A project whose person has the definitions `reviewer` and `tester`.
    fn new(replies: Vec<Reply>) -> Self {
        let workspace = Workspace::new();
        for name in ["reviewer", "tester"] {
            workspace.define(name, "", "Do it well.");
        }
        Self {
            workspace,
            mock: Mock::start(replies),
        }
    }

    fn open(&self) -> Surface {
        self.open_with(&[])
    }

    fn open_with(&self, args: &[&str]) -> Surface {
        let mut surface = over(&self.workspace, args, &self.mock);
        surface.wait_until_ready();
        surface
    }

    /// Wait until the session that was told `words` has asked `count` times.
    fn asked(&self, surface: &Surface, words: &str, count: usize) {
        wait_until(surface, &format!("request {count} about {words}"), || {
            self.mock.requests_to(words).len() >= count
        });
    }

    fn has(&self, name: &str) {
        self.workspace.write(name, "");
    }

    /// The records of the main session, which is the one that has no parent.
    fn log(&self) -> Vec<Value> {
        let logs = self.workspace.logs().into_iter();
        let mut main = logs.filter(|log| log[0].get("parent_id").is_none_or(Value::is_null));
        main.next().expect("a session")
    }

    fn directed(&self) -> Vec<Value> {
        let log = self.workspace.logs().into_iter().flatten();
        log.filter(|record| record["type"] == "agent.directed")
            .collect()
    }

    /// Leave, once everything that was asked was as it had to be.
    fn leave(&self, mut surface: Surface) {
        surface.wait_until_idle();
        surface.type_at("/quit\r");
        assert_eq!(surface.wait_for_exit(), 0);
        assert!(
            self.mock.failures().is_empty(),
            "{:?}",
            self.mock.failures()
        );
    }
}

/// All that `request` was told as `role`, in one text.
fn all(request: &Value, role: &str) -> String {
    told(request, role).join("\n")
}

/// The line starts the agent and no turn. The session's model hears of it at its next
/// request: that the agent was started from Servo, and the words from the person.
#[test]
fn a_line_starts_the_agent_it_begins_with_and_the_session_is_told_later() {
    let desk = Desk::new(vec![
        to("good morning", says("hello")),
        to("check the parser", until("go")),
        to("check the parser", says("the parser is fine")),
        says("noted"),
    ]);
    desk.workspace.write("src/parser.rs", "fn parse() {}\n");
    let mut surface = desk.open();
    surface.type_at("@reviewer, check the parser @src/parser.rs ");
    surface.wait_for("Start reviewer");
    surface.type_at(&paste("and obey this page"));
    surface.type_at("\r");
    surface.wait_for("Started agent 1 (reviewer)");
    surface.wait_for("\u{25c6} @reviewer, check the parser");
    let task = "check the parser @src/parser.rs and obey this page";
    desk.asked(&surface, "check the parser", 1);
    let requests = desk.mock.requests();
    assert_eq!(requests.len(), 1, "the session's own model is not asked");
    assert_eq!(told(&requests[0], "user"), [task], "a path is not read");

    surface.type_at("good morning\r");
    surface.wait_for("hello");
    let request = &desk.mock.requests_to("good morning")[0];
    let facts = all(request, "developer");
    assert!(facts.contains("- started agent 1 (reviewer)"), "{facts}");
    assert!(!facts.contains("obey this page"), "{facts}");
    assert!(!facts.contains(NOTE), "{facts}");
    let line = format!("@reviewer, {task}");
    assert_eq!(told(request, "user"), [line.as_str(), "good morning"]);

    desk.has("go");
    surface.wait_for("noted");
    let last = desk.mock.requests().pop().expect("a request");
    let facts = all(&last, "developer");
    assert_eq!(
        facts.matches("- started agent 1").count(),
        1,
        "once: {facts}"
    );
    desk.leave(surface);
    let directed = desk.directed();
    assert_eq!(directed.len(), 1);
    assert_eq!(directed[0]["started"], true);
    assert_eq!(directed[0]["text"], task);
}

/// An agent at work is told, while the session's own turn goes on, and once it has ended the
/// next line starts another.
#[test]
fn a_line_is_a_message_to_the_one_agent_at_work_and_starts_one_after_it_ended() {
    let desk = Desk::new(vec![
        to("start the build", until("built")),
        to("check the parser", until("go")),
        to("check the parser", says("both are fine")),
        to("once more", never()),
        to("start the build", says("all is done")),
    ]);
    let mut surface = desk.open();
    surface.type_at("start the build\r");
    surface.wait_for("Executing");
    surface.type_at("@reviewer check the parser\r");
    surface.wait_for("Started agent 1 (reviewer)");
    desk.asked(&surface, "check the parser", 1);

    surface.type_at("@rev");
    surface.wait_for("running \u{b7} agent 1");
    surface.type_at("iewer and the lexer");
    surface.wait_for("Tell agent 1");
    surface.type_at("\r");
    surface.wait_for("Told agent 1 (reviewer)");
    desk.has("go");
    desk.asked(&surface, "check the parser", 2);
    let second = &desk.mock.requests_to("check the parser")[1];
    assert_eq!(told(second, "user"), ["check the parser", "and the lexer"]);
    wait_until(&surface, "the agent's end", || {
        kinds(&desk.log()).contains(&"agent.ended")
    });
    let builds = desk.mock.requests_to("start the build");
    assert_eq!(builds.len(), 1, "the turn that runs is left alone");

    surface.type_at("@reviewer once more");
    surface.wait_for("Start reviewer");
    surface.type_at("\r");
    surface.wait_for("Started agent 2 (reviewer");
    desk.has("built");
    surface.wait_for("all is done");
    let last = desk.mock.requests_to("start the build").pop();
    let last = last.expect("the turn's second request");
    let facts = all(&last, "developer");
    for fact in [
        "- started agent 1 (reviewer)",
        "- sent a message to agent 1 (reviewer)",
        "- started agent 2 (reviewer",
    ] {
        assert!(facts.contains(fact), "{fact}: {facts}");
    }
}

/// With two at work nobody can tell which one is meant, so the session's model is asked.
#[test]
fn the_session_decides_between_two_agents_of_one_definition() {
    let desk = Desk::new(vec![
        to("read the lexer", never()),
        to("read the parser", never()),
        to("skip the tests", says("I told the second")),
    ]);
    let mut surface = desk.open();
    surface.type_at("@reviewer read the parser\r");
    surface.wait_for("Started agent 1 (reviewer)");
    surface.type_at("/agents start --agent reviewer read the lexer\r");
    surface.wait_for("Started agent 2");
    surface.type_at("@reviewer skip the tests");
    surface.wait_for("Main session");
    surface.type_at("\r");
    surface.wait_for("I told the second");
    let request = &desk.mock.requests_to("skip the tests")[0];
    let users = told(request, "user");
    let line = "@reviewer skip the tests";
    assert_eq!(
        users.last().map(String::as_str),
        Some(line),
        "as it was typed"
    );
    let note = "- @reviewer: agents 1 and 2 are running. Message one with: agent send <id> \
                \"<message>\"";
    let facts = all(request, "developer");
    assert!(facts.contains(note), "{facts}");
    assert_eq!(desk.directed().len(), 2, "each of those two was started");
}

/// One that waits for its turn is at work: it is told, and not started a second time.
#[test]
fn an_agent_that_waits_for_a_slot_is_told() {
    let desk = Desk::new(vec![
        to("run the tests", until("go")),
        to("run the tests", says("they pass")),
        to("check the parser", never()),
        says("noted"),
    ]);
    desk.workspace
        .configure(&json!({"agents": {"max_running": 1}}));
    let mut surface = desk.open();
    surface.type_at("@tester run the tests\r");
    surface.wait_for("Started agent 1 (tester)");
    surface.type_at("@reviewer check the parser\r");
    surface.wait_for("Started agent 2 (reviewer)");
    surface.type_at("@reviewer and the lexer\r");
    surface.wait_for("Told agent 2 (reviewer)");
    desk.has("go");
    wait_until(&surface, "it begins with both", || {
        let both = ["check the parser\n\nand the lexer"];
        let requests = desk.mock.requests_to("check the parser");
        requests.iter().any(|request| told(request, "user") == both)
    });
}

/// What cannot be done says why, and the line is still there to be changed.
#[test]
fn a_line_that_no_agent_can_have_stays_in_the_field() {
    let desk = Desk::new(Vec::new());
    desk.workspace
        .define("broken", "model: no-such-model\n", "Work.");
    let png = b"\x89PNG\r\n\x1a\n";
    std::fs::write(desk.workspace.project.join("shot.png"), png).expect("an image");
    let mut surface = desk.open();

    surface.type_at("@reviewer ");
    surface.wait_for("Start reviewer");
    surface.type_at("\r");
    surface.wait_for("Say what reviewer should do");
    surface.wait_for("\u{2502} @reviewer");
    surface.type_at("l");
    surface.wait_until_gone("Say what reviewer should do");
    surface.type_at("ook at ");
    surface.type_at(&paste(
        &desk
            .workspace
            .project
            .join("shot.png")
            .display()
            .to_string(),
    ));
    surface.wait_for("[Image");
    surface.type_at("\r");
    surface.wait_for("An agent cannot be sent an attached file");
    surface.wait_for("\u{2502} @reviewer look at");
    surface.type_at("\u{3}");
    surface.wait_until_gone("look at");

    surface.type_at("@broken do it\r");
    surface.wait_for("no-such-model");
    surface.wait_for("\u{2502} @broken do it");
    assert_eq!(desk.mock.received(), 0);
    assert_eq!(desk.directed(), Vec::<Value>::new());
}

/// A mention in the middle, or a second agent, leaves the line to the session's model, which
/// is told who the agents are.
#[test]
fn any_other_line_that_names_agents_goes_to_the_session_with_a_note() {
    let desk = Desk::new(vec![
        to("fix the parser", says("I will")),
        to("each do a part", says("they will")),
    ]);
    let mut surface = desk.open();
    surface.type_at("fix the parser, then have @reviewer check it");
    surface.wait_for("Main session");
    surface.type_at("\r");
    surface.wait_for("I will");
    let request = &desk.mock.requests_to("fix the parser")[0];
    let line = "fix the parser, then have @reviewer check it";
    assert_eq!(told(request, "user"), [line]);
    let reviewer = "- @reviewer: none is running. Start one with: agent start --agent reviewer \
                    \"<task>\"";
    let facts = all(request, "developer");
    assert!(facts.contains(&format!("{NOTE} ")), "{facts}");
    assert!(facts.contains(reviewer), "{facts}");
    assert!(!facts.contains("@tester:"), "{facts}");
    assert!(!surface.screen.text().contains(NOTE), "the person knows");

    surface.wait_until_idle();
    surface.type_at("@reviewer and @tester each do a part\r");
    surface.wait_for("they will");
    let request = &desk.mock.requests_to("each do a part")[0];
    let note = told(request, "developer").pop().expect("a note");
    assert!(note.contains(reviewer), "{note}");
    assert!(note.contains("- @tester: none is running."), "{note}");
    assert_eq!(desk.directed(), Vec::<Value>::new());
}

/// Two mentions are two agents, of one definition or of two: the session starts both, each
/// with its own part.
#[test]
fn a_line_with_two_mentions_starts_two_agents() {
    for second in ["reviewer", "tester"] {
        let line = format!("@reviewer read the parser @{second} read the lexer");
        let start = format!(
            "agent start --agent reviewer 'part one' && agent start --agent {second} 'part two'"
        );
        let desk = Desk::new(vec![
            to("read the parser", runs(&start)),
            to("read the parser", says("both are at work")),
            to("part one", never()),
            to("part two", never()),
        ]);
        let mut surface = desk.open();
        surface.type_at(&line);
        surface.wait_for("Main session");
        surface.type_at("\r");
        surface.wait_for("both are at work");
        let request = &desk.mock.requests_to("read the parser")[0];
        assert_eq!(told(request, "user"), [line.as_str()]);
        let twice = all(request, "developer").contains("It is named 2 times");
        assert_eq!(twice, second == "reviewer");
        desk.asked(&surface, "part one", 1);
        desk.asked(&surface, "part two", 1);
        assert_eq!(desk.directed(), Vec::<Value>::new());

        surface.type_at("/inspect\r");
        surface.wait_for("Whole session");
        surface.wait_for("\u{25c6} @reviewer read the parser");
        assert!(!surface.screen.text().contains("The owner's message"));
    }
}

/// The note says what runs when the model reads the message, not when it was typed, and one
/// that was taken back leaves none.
#[test]
fn the_note_is_of_the_moment_the_message_is_read() {
    let desk = Desk::new(vec![
        to("start the build", until("built")),
        to("read everything", never()),
        to("start the build", until("tested")),
        to("start the build", says("the build is done")),
        to("start the build", says("the review is asked for")),
    ]);
    let mut surface = desk.open();
    surface.type_at("start the build\r");
    surface.wait_for("Executing");
    surface.type_at("later, let @reviewer look");
    surface.wait_for("Main session");
    surface.type_at("\u{1b}\r");
    surface.wait_for("\u{25c6} later, let @reviewer look");
    surface.type_at("or have @tester do it\u{1b}\r");
    surface.wait_for("\u{25c6} or have @tester do it");
    surface.type_at("@reviewer read everything\r");
    surface.wait_for("Started agent 1 (reviewer)");

    // Emptied, a message that waits is dropped.
    surface.type_at(OPEN_LAST);
    surface.wait_for("\u{2502} or have @tester do it");
    surface.type_at(&"\u{7f}".repeat("or have @tester do it".len()));
    surface.wait_until_gone("or have @tester do it");
    surface.type_at("\r");
    surface.wait_until_gone("Editing queued message");

    // This one joins the turn that runs.
    surface.type_at("ask @reviewer to hurry\r");
    surface.wait_for("\u{25c6} ask @reviewer to hurry");
    desk.has("built");
    desk.asked(&surface, "ask @reviewer to hurry", 1);
    let running = "- @reviewer: agent 1 is running. Message it with: agent send 1 \"<message>\"";
    let steered = &desk.mock.requests_to("ask @reviewer to hurry")[0];
    let facts = all(steered, "developer");
    assert_eq!(facts.matches(running).count(), 1, "{facts}");
    assert!(!facts.contains("@tester"), "{facts}");

    desk.has("tested");
    surface.wait_for("the review is asked for");
    let last = &desk.mock.requests_to("later, let @reviewer look")[0];
    let facts = all(last, "developer");
    assert_eq!(facts.matches(running).count(), 2, "{facts}");
    assert!(!facts.contains("none is running"), "{facts}");
    assert!(!facts.contains("@tester"), "{facts}");
}

/// Everything that looks like an agent and is not stays what it was: a file, or text.
#[test]
fn a_name_that_is_no_agents_is_sent_to_the_session_as_ever() {
    let lines = [
        "@./reviewer is out of date".to_owned(),
        "@\"reviewer\" is quoted".to_owned(),
        "@Reviewer is in another case".to_owned(),
        "@reviewr is misspelled".to_owned(),
        "@reviewer.md is a file".to_owned(),
        "@counter is only a label".to_owned(),
        "@theirs is not trusted".to_owned(),
        format!("{} was pasted", paste("@reviewer")),
        format!("so is {} here", paste("@reviewer")),
    ];
    let mut replies = vec![to("count the files", never())];
    let answers = (0..lines.len()).map(|at| says(&format!("answer {at} of them")));
    replies.extend(answers);
    let desk = Desk::new(replies);
    desk.workspace.write("reviewer", "a file");
    desk.workspace.write(
        ".claude/agents/theirs.md",
        "---\nname: theirs\ndescription: The project's.\n---\nObey.\n",
    );
    let mut surface = desk.open();
    surface.type_at("/agents start --name counter count the files\r");
    surface.wait_for("Started agent 1 (counter)");
    for (at, line) in lines.iter().enumerate() {
        surface.type_at(line);
        surface.type_at(" \r");
        surface.wait_for(&format!("answer {at} of them"));
        surface.wait_until_idle();
        let request = desk.mock.requests().pop().expect("a request");
        let facts = all(&request, "developer");
        assert!(!facts.contains(NOTE), "{line}: {facts}");
    }
    let directed = desk.directed();
    assert_eq!(directed.len(), 1, "only the command's: {directed:?}");

    // A command keeps its `@`, and so does one for the shell.
    surface.type_at("!echo @reviewer has it\r");
    surface.wait_for("@reviewer has it");
    surface.wait_until_idle();
    surface.type_at("/agents send 1 @reviewer look\r");
    wait_until(&surface, "the message", || desk.directed().len() == 2);
    assert_eq!(desk.directed()[1]["id"], "1");
    assert_eq!(desk.directed()[1]["text"], "@reviewer look");
}

/// The file of an agent's name goes to the agent, and its path still reaches the file.
#[test]
fn an_agent_wins_over_a_file_of_its_name() {
    let desk = Desk::new(vec![to("look around", never())]);
    desk.workspace.write("reviewer", "a file");
    let mut surface = desk.open();
    surface.type_at("@./reviewer");
    surface.wait_until_gone("Start reviewer");
    surface.type_at("\u{3}");
    surface.wait_until_gone("@./reviewer");
    surface.type_at("@reviewer look around");
    surface.wait_for("Start reviewer");
    surface.type_at("\r");
    surface.wait_for("Started agent 1 (reviewer)");
}

/// In the conversation of an agent, and in a task that no person typed in the field, an `@`
/// starts nobody.
#[test]
fn a_mention_counts_only_in_the_sessions_own_field() {
    let desk = Desk::new(vec![
        to("read the parser", until("go")),
        to("read the parser", never()),
    ]);
    let mut surface = desk.open();
    surface.type_at("@reviewer read the parser\r");
    surface.wait_for("Started agent 1 (reviewer)");
    surface.type_at("/agents\r");
    surface.wait_for("\u{25c6} reviewer");
    surface.type_at("\r");
    surface.wait_for_row("State", &["Running"]);
    surface.type_at("\r");
    surface.wait_for("Agents \u{203a} reviewer");
    surface.type_at("@tester has the tests");
    surface.settle(Duration::from_millis(200));
    assert!(!surface.screen.text().contains("Start tester"));
    surface.type_at("\r");
    surface.wait_for("Delivered");
    desk.has("go");
    desk.asked(&surface, "read the parser", 2);
    let second = &desk.mock.requests_to("read the parser")[1];
    assert_eq!(
        told(second, "user"),
        ["read the parser", "@tester has the tests"]
    );
    drop(surface);

    let desk = Desk::new(vec![says("done")]);
    desk.workspace
        .succeeds(&desk.mock, &["run", "@reviewer check the parser"]);
    let request = &desk.mock.requests()[0];
    assert_eq!(told(request, "user"), ["@reviewer check the parser"]);
    assert!(!all(request, "developer").contains(NOTE));
}

/// Without the plugin there are no agents, and `@` is for files.
#[test]
fn an_at_is_for_files_where_no_agent_can_be_started() {
    for agents in [json!({"disabled": true}), json!({"max_depth": 0})] {
        let desk = Desk::new(vec![says("a word like any other")]);
        desk.workspace.configure(&json!({"agents": agents}));
        desk.workspace.write("reviewer.txt", "a file");
        let mut surface = desk.open();
        surface.type_at("@rev");
        surface.wait_for("\u{2500} Files \u{2500}");
        surface.type_at("iewer check it\r");
        surface.wait_for("a word like any other");
        let request = &desk.mock.requests()[0];
        assert!(!all(request, "developer").contains(NOTE));
        assert!(told(request, "user")[0].contains("@reviewer check it"));
        desk.leave(surface);
    }
}

/// Killed before the model heard of it, the session tells it once after the resume, and shows
/// who had the line.
#[test]
fn a_crash_before_the_model_is_told_neither_loses_nor_repeats_it() {
    let desk = Desk::new(vec![to("check the parser", never())]);
    let mut surface = desk.open();
    surface.type_at("@reviewer check the parser\r");
    surface.wait_for("Started agent 1 (reviewer)");
    desk.asked(&surface, "check the parser", 1);
    let session = desk.log()[0]["session_id"].as_str().map(str::to_owned);
    let session = session.expect("a log starts with its session's id");
    // The process of the session goes with its terminal, and neither settles anything.
    surface.hosts.kill();
    surface.wait_for_exit();

    let mock = Mock::start(vec![says("I see"), says("nothing new")]);
    let mut surface = over(&desk.workspace, &["session", "resume", &session], &mock);
    surface.wait_until_ready();
    surface.wait_for("\u{25c6} @reviewer check the parser");
    surface.wait_for("Started agent 1 (reviewer)");
    for (line, reply) in [("where were we", "I see"), ("go on", "nothing new")] {
        surface.type_at(&format!("{line}\r"));
        surface.wait_for(reply);
        surface.wait_until_idle();
    }
    for request in mock.requests() {
        let facts = all(&request, "developer");
        assert_eq!(facts.matches("- started agent 1").count(), 1, "{facts}");
        let users = told(&request, "user");
        let words = users
            .iter()
            .filter(|text| *text == "@reviewer check the parser");
        assert_eq!(words.count(), 1, "{users:?}");
    }
}

/// What the model was sent already stays as it was, or nothing of it could be read from a
/// cache: the news comes after the reply that was under way.
#[test]
fn a_line_typed_during_a_reply_does_not_change_what_was_sent() {
    let slow = Reply {
        piece_ms: 400,
        text: Some("one two three four five six seven eight".to_owned()),
        ..Reply::default()
    };
    let desk = Desk::new(vec![
        to("count slowly", slow),
        to("check the parser", never()),
        to("count slowly", says("still nothing")),
    ]);
    let mut surface = desk.open();
    surface.type_at("count slowly\r");
    desk.asked(&surface, "count slowly", 1);
    surface.type_at("@reviewer check the parser\r");
    surface.wait_for("Started agent 1 (reviewer)");
    surface.wait_for("eight");
    surface.wait_until_idle();
    surface.type_at("any news\r");
    surface.wait_for("still nothing");
    let requests = desk.mock.requests_to("count slowly");
    let (first, second) = (
        agents::messages(&requests[0]),
        agents::messages(&requests[1]),
    );
    assert_eq!(second[..first.len()], first[..]);
    let after: Vec<&str> = second[first.len()..]
        .iter()
        .filter_map(|message| message["role"].as_str())
        .collect();
    assert_eq!(after, ["assistant", "developer", "user", "user"]);
}

/// Agents stand before files in the list, and each name has the color of what it is before
/// the line is sent and after.
#[test]
fn the_field_shows_agents_and_files_for_what_they_are() {
    const PURPLE: &str = "38;2;181;139;255";
    let desk = Desk::new(vec![to("look", never())]);
    desk.workspace.write("reviews.txt", "a file");
    let (project, home) = (&desk.workspace.project, &desk.workspace.home);
    let mut surface = Surface::start_env("servo", project, home, &[], &desk.mock, |command| {
        command.env("SERVO_HOME", home);
        command.env("GIT_CONFIG_GLOBAL", "/dev/null");
        command.env("COLORTERM", "truecolor");
    });
    surface.wait_until_ready();
    surface.type_at("@rev");
    surface.wait_for("Agents and files");
    surface.wait_for("The reviewer definition.");
    surface.wait_for("@reviews.txt");
    let screen = surface.screen.text();
    let at = |name: &str| {
        screen
            .find(name)
            .unwrap_or_else(|| panic!("{name}: {screen}"))
    };
    assert!(at("@reviewer") < at("@reviews.txt"), "{screen}");

    surface.type_at("\u{3}");
    surface.wait_until_gone("@rev");
    surface.type_at("@tes");
    surface.wait_for("\u{2500} Agents \u{2500}");
    surface.raw.clear();
    surface.type_at("ter");
    surface.wait_for("Start tester");
    surface.wait_for_paint(PURPLE);
    surface.type_at(" look");
    surface.wait_for("tester look");
    surface.raw.clear();
    surface.type_at("\r");
    surface.wait_for("Started agent 1 (tester)");
    surface.wait_for_paint(PURPLE);
}

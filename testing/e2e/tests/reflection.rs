//! Reflection through the real binary: the owner corrects Servo once, turns it on, and a later
//! session starts with what they said.

#![cfg(unix)]

use std::process::Command;

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{
    Terminal, Workspace, offers, runs, says, to, told, tool_result, wait_until,
};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;

const CORRECTION: &str = "Always use pnpm here, never npm";
const LESSON: &str = "Use pnpm in this project, never npm";

/// A model that costs next to nothing, since one without a price reads no session.
fn configure(work: &Workspace, mock: &Mock, reflection: &Value) {
    work.configure(&json!({
        "sandbox": {"mode": "none"},
        "session": {"auto_title": false},
        "model": {"default": "mock/reader"},
        "providers": {"mock": {
            "api": "chat_completions",
            "base_url": mock.base_url(),
            "api_key_env": "MOCK_API_KEY",
            "models": {"reader": {
                "context_window": 100_000,
                "pricing": {"input_per_mtok": 0.1, "output_per_mtok": 0.1}
            }}
        }},
        "reflection": reflection,
    }));
}

fn servo(work: &Workspace, mock: &Mock) -> Command {
    let mut command = work.command(mock);
    for name in ["SERVO_MODEL", "SERVO_BASE_URL", "SERVO_API_KEY_ENV"] {
        command.env_remove(name);
    }
    command
}

fn terminal(work: &Workspace, mock: &Mock) -> Terminal {
    Terminal::start(&servo(work, mock))
}

/// Type `text` by hand and send it. All at once would look like a paste, and a paste proves nothing.
fn types(open: &mut Terminal, text: &str) {
    for key in text.chars() {
        open.press(&key.to_string());
    }
    open.press("\r");
}

/// Accept the suggestion that is shown into the files of the open checkout, not into a branch.
fn accept_in_open_files(open: &mut Terminal) {
    open.press("b");
    open.wait_for("Accept in your open files");
    open.press("\r");
}

/// Hours ago, as `date` of macOS or of Linux says it.
fn hours_ago(hours: u8) -> String {
    let said = |args: &[&str]| {
        let mut date = Command::new("date");
        let output = date.args(args).arg("+%Y-%m-%dT%H:%M:%S.000Z").output();
        let output = output.expect("date runs");
        output.status.success().then_some(output.stdout)
    };
    let text = said(&["-u", &format!("-v-{hours}H")])
        .or_else(|| said(&["-u", "-d", &format!("{hours} hours ago")]))
        .expect("the time");
    String::from_utf8(text).expect("text").trim().to_owned()
}

/// Rewrite the log of the only session as one that ended hours ago. Gives the numbers of the
/// owner's messages.
fn age(work: &Workspace, task: &str) -> Vec<u64> {
    let id = work.session_of(task);
    let folder = work.home.join("sessions").join(id);
    let log = folder.join("events.jsonl");
    let text = std::fs::read_to_string(&log).expect("the log");
    let (mut aged, mut messages) = (String::new(), Vec::new());
    let ago = hours_ago(5);
    for line in text.lines() {
        let mut event: Value = serde_json::from_str(line).expect("an event");
        event["ts"] = ago.clone().into();
        if event["type"] == "user.message" {
            assert!(event["keyed"].is_array(), "it was typed by hand: {event}");
            messages.extend(event["seq"].as_u64());
        }
        aged.push_str(&format!("{event}\n"));
    }
    std::fs::write(&log, aged).expect("the log");
    let index = folder.join("meta.json");
    let text = std::fs::read_to_string(&index).expect("the index");
    let mut meta: Value = serde_json::from_str(&text).expect("JSON");
    meta["updated_at"] = ago.into();
    std::fs::write(&index, meta.to_string()).expect("the index");
    messages
}

/// This one takes over a minute, since the first look comes that long after a session starts.
#[test]
fn what_was_corrected_once_is_there_in_a_later_session() {
    let work = Workspace::new();
    let first = Mock::start(vec![says("pnpm it is")]);
    configure(&work, &first, &json!({}));
    let mut open = terminal(&work, &first);
    open.wait_for("reader");
    types(&mut open, CORRECTION);
    open.wait_for("pnpm it is");
    open.enter("/quit");
    open.wait_to_end();
    let message = age(&work, CORRECTION)[0];

    let seen = json!({"lessons": [{
        "kind": "said", "quotes": [{"n": message, "text": CORRECTION}],
        "failed": null, "passed": null, "memory": null, "known": null, "costly": null,
    }], "used": []});
    let written = json!({"notes": [{
        "id": 0, "keep": true, "name": "use-pnpm", "about": LESSON, "details": "",
        "all_said": true, "changes": "new",
    }]});
    let second = Mock::start(vec![
        says("hello there"),
        says(&seen.to_string()),
        says(&written.to_string()),
        says("I know"),
    ]);
    configure(&work, &second, &json!({}));
    let mut open = terminal(&work, &second);
    open.wait_for("reader");
    open.enter("/reflect");
    open.wait_for("Reflection is off, so no session is read");
    open.press("s");
    open.wait_for("How often it looks");
    open.press("\r");
    open.wait_for("Off keeps the memories");
    open.press("\x1b[A");
    open.press("\r");
    open.wait_for("Saved for all your projects");
    let config = std::fs::read_to_string(work.home.join("config.json")).expect("the config");
    let config: Value = serde_json::from_str(&config).expect("JSON");
    assert_eq!(config["reflection"]["auto"], true);
    open.press("\x1b");
    open.wait_for("Nothing to look at yet");
    open.press("\x1b");
    open.wait_until_gone("Nothing to look at yet");
    // What is sent before the command is over waits for it.
    open.press("");
    open.enter("hi");
    open.wait_for("hello there");
    assert_eq!(second.received(), 1, "nothing is read at once");
    std::thread::sleep(std::time::Duration::from_secs(55));
    wait_until("the session is read", || second.received() == 3);

    let asked = second.requests();
    let read = told(&asked[1], "user").concat();
    assert!(read.contains(CORRECTION), "{read}");
    let evidence = told(&asked[2], "user").concat();
    assert!(evidence.contains(CORRECTION), "{evidence}");
    assert!(
        !evidence.contains("pnpm it is"),
        "nothing of the model's: {evidence}"
    );

    open.enter("/reflect");
    open.wait_for("use-pnpm");
    open.wait_for("You said");
    open.press("\x1b");
    let next = servo(&work, &second)
        .args(["run", "which one"])
        .output()
        .expect("servo runs");
    assert!(next.status.success(), "{next:?}");
    let listed = told(&second.requests()[3], "user").concat();
    assert!(listed.contains(LESSON), "{listed}");
    assert!(second.failures().is_empty(), "{:?}", second.failures());
}

/// The owner asks for the open session at once, and with reflection off.
#[test]
fn the_open_session_is_read_when_its_owner_asks() {
    let work = Workspace::new();
    let first = Mock::start(vec![says("pnpm it is")]);
    configure(&work, &first, &json!({}));
    let mut open = terminal(&work, &first);
    open.wait_for("reader");
    open.enter("/reflect here");
    open.wait_for("It has no message yet");
    types(&mut open, CORRECTION);
    open.wait_for("pnpm it is");
    open.enter("/quit");
    open.wait_to_end();
    let message = age(&work, CORRECTION)[0];

    let seen = json!({"lessons": [{
        "kind": "said", "quotes": [{"n": message, "text": CORRECTION}],
        "failed": null, "passed": null, "memory": null, "known": null, "costly": null,
    }], "used": []});
    let written = json!({"notes": [{
        "id": 0, "keep": true, "name": "use-pnpm", "about": LESSON, "details": "",
        "all_said": true, "changes": "new",
    }]});
    let second = Mock::start(vec![says(&seen.to_string()), says(&written.to_string())]);
    configure(&work, &second, &json!({}));
    let id = work.session_of(CORRECTION);
    let mut again = servo(&work, &second);
    again.args(["session", "resume", &id]);
    let mut open = Terminal::start(&again);
    open.wait_for("pnpm it is");
    open.enter("/reflect here");
    open.wait_for("Reading this session");
    open.wait_for("This session was read: 1 memory");
    assert_eq!(second.received(), 2);
    open.enter("/reflect here");
    open.wait_for("Nothing happened in this session since");
    open.enter("/reflect");
    open.wait_for("use-pnpm");
    assert_eq!(second.received(), 2, "nothing is paid for twice");
    assert!(second.failures().is_empty(), "{:?}", second.failures());
}

/// What reads other sessions says so, and turned off it is gone.
#[test]
fn the_plugin_says_what_it_reads_and_can_be_off() {
    let work = Workspace::new();
    let mock = Mock::start(Vec::new());
    configure(&work, &mock, &json!({}));
    let listed = servo(&work, &mock)
        .args(["plugin", "ls", "--json"])
        .output()
        .expect("servo runs");
    let listed = String::from_utf8_lossy(&listed.stdout).into_owned();
    let rows = listed.lines().map(|line| {
        let row: Value = serde_json::from_str(line).expect("JSON");
        (row["id"].clone(), row["reads_sessions"].clone())
    });
    let readers: Vec<Value> = rows
        .filter(|(_, reads)| *reads == true)
        .map(|(id, _)| id)
        .collect();
    assert_eq!(readers, ["reflection"]);

    configure(&work, &mock, &json!({"disabled": true}));
    let mut open = terminal(&work, &mock);
    open.wait_for("reader");
    open.enter("/reflect");
    open.wait_for("there is no /reflect");
}

/// Two suggestions wait: a line for the project's `AGENTS.md`, and a command to be asked about.
fn two_wait() -> Workspace {
    let work = Workspace::repo();
    work.write("AGENTS.md", "# Rules\n\n- Be kind\n");
    work.git(&["add", "AGENTS.md"]);
    work.git(&["commit", "--quiet", "-m", "rules"]);
    let one = |id: &str, rank: u8, does: Value| json!({"id": id, "session": "ses_gone", "at": 1_798_000_000, "does": does, "rank": rank});
    let line = json!({"line": {"line": LESSON, "folder": null, "instead_of": null}});
    let rule = json!({"rule": {"pattern": "git push", "denies": false}});
    let project = work.project.to_string_lossy().into_owned();
    let waits = json!({"projects": {project: [one("a", 0, line), one("b", 1, rule)]}});
    let folder = work.home.join("plugins/reflection");
    std::fs::create_dir_all(&folder).expect("a folder");
    std::fs::write(folder.join("suggestions.json"), waits.to_string()).expect("the suggestions");
    work
}

#[test]
fn what_is_accepted_is_written_and_works_in_the_next_session() {
    let work = two_wait();
    let mock = Mock::start(vec![says("hello there"), says("I know")]);
    configure(&work, &mock, &json!({"auto": true}));
    work.succeeds(&mock, &["trust", "grant"]);
    let mut open = terminal(&work, &mock);
    open.wait_for("reader");
    open.enter("hi");
    open.wait_for("hello there");
    open.wait_for("has some suggestions, review them with /reflect");
    open.enter("/reflect");
    open.wait_for("To decide");
    open.wait_for("+ - Use pnpm in this project");
    open.wait_for("The session that it came from was deleted");
    accept_in_open_files(&mut open);
    open.wait_for("Done, and not committed");
    open.wait_for("Accepted");
    let agents = std::fs::read_to_string(work.project.join("AGENTS.md")).expect("the file");
    assert_eq!(agents, format!("# Rules\n\n- Be kind\n- {LESSON}\n"));
    open.press("k");
    open.wait_for("first rule for commands");
    open.press("\r");
    open.wait_until_gone("To decide");
    let config = std::fs::read_to_string(work.project.join(".servo.json")).expect("the file");
    let config: Value = serde_json::from_str(&config).expect("JSON");
    assert_eq!(config["permissions"]["commands"]["git push"], "ask");
    open.press("\x1b");
    open.wait_until_gone("Accepted");
    open.enter("/quit");
    open.wait_to_end();

    // It starts without a question about its trust, and the model reads the line.
    let next = servo(&work, &mock)
        .args(["run", "which one"])
        .output()
        .expect("servo runs");
    assert!(next.status.success(), "{next:?}");
    let request = mock.requests()[1].to_string();
    assert!(request.contains(LESSON), "{request}");
}

/// The file is written by the host, so the project stays trusted and the next session starts
/// without a question.
#[test]
fn an_accepted_agent_definition_is_known_in_the_next_session() {
    const TEXT: &str = "---\nname: race-reviewer\ndescription: Looks for race conditions\n\
        read_only: true\n---\n\nLook only for race conditions.\n";
    let work = two_wait();
    let project = work.project.to_string_lossy().into_owned();
    let agent = json!({"agent": {"name": "race-reviewer", "about": "Looks for race conditions",
        "text": TEXT, "old": null, "file": ".servo/agents/race-reviewer.md", "read_only": true}});
    let waits = json!({"projects": {project: [
        {"id": "a", "session": "ses_gone", "at": 1_798_000_000, "does": agent, "rank": 2},
    ]}});
    let file = work.home.join("plugins/reflection/suggestions.json");
    std::fs::write(file, waits.to_string()).expect("the suggestions");
    let mock = Mock::start(vec![says("I know")]);
    configure(&work, &mock, &json!({}));
    work.succeeds(&mock, &["trust", "grant"]);
    let mut open = terminal(&work, &mock);
    open.wait_for("reader");
    open.enter("/reflect");
    open.wait_for("new agent");
    open.wait_for("This agent changes no files.");
    open.wait_for("It works once the branch is merged");
    accept_in_open_files(&mut open);
    open.wait_for("Done, and not committed");
    open.press("\x1b");
    open.wait_until_gone("Done, and not committed");
    open.enter("/quit");
    open.wait_to_end();
    let file = work.project.join(".servo/agents/race-reviewer.md");
    assert_eq!(std::fs::read_to_string(file).expect("the file"), TEXT);

    let next = servo(&work, &mock).args(["run", "who is there"]).output();
    assert!(next.expect("servo runs").status.success());
    let request = mock.requests()[0].to_string();
    assert!(request.contains("race-reviewer"), "{request}");
}

/// As above, for a skill.
#[test]
fn an_accepted_skill_can_be_loaded_in_the_next_session() {
    const TEXT: &str = "---\nname: add-field\ndescription: Adds a field to a wire type\n---\n\n\
        Run `task schema`.\n";
    let work = two_wait();
    let project = work.project.to_string_lossy().into_owned();
    let skill = json!({"skill": {"name": "add-field", "about": "Adds a field to a wire type",
        "text": TEXT, "old": null, "file": ".servo/skills/add-field/SKILL.md"}});
    let waits = json!({"projects": {project: [
        {"id": "a", "session": "ses_gone", "at": 1_798_000_000, "does": skill, "rank": 2},
    ]}});
    let file = work.home.join("plugins/reflection/suggestions.json");
    std::fs::write(file, waits.to_string()).expect("the suggestions");
    let mock = Mock::start(vec![says("I know")]);
    configure(&work, &mock, &json!({}));
    work.succeeds(&mock, &["trust", "grant"]);
    let mut open = terminal(&work, &mock);
    open.wait_for("reader");
    open.enter("/reflect");
    open.wait_for("new skill");
    open.wait_for("It works once the branch is merged");
    accept_in_open_files(&mut open);
    open.wait_for("Done, and not committed");
    open.press("\x1b");
    open.wait_until_gone("Done, and not committed");
    open.enter("/quit");
    open.wait_to_end();
    let file = work.project.join(".servo/skills/add-field/SKILL.md");
    assert_eq!(std::fs::read_to_string(file).expect("the file"), TEXT);

    let next = servo(&work, &mock).args(["run", "add one"]).output();
    assert!(next.expect("servo runs").status.success());
    let request = mock.requests()[0].to_string();
    assert!(request.contains("Adds a field to a wire type"), "{request}");
}

/// As above, for a hook, whose program is found by its name.
#[test]
fn an_accepted_hook_runs_at_the_end_of_a_turn() {
    let work = two_wait();
    let project = work.project.to_string_lossy().into_owned();
    let waits = json!({"projects": {project: [
        {"id": "a", "session": "ses_gone", "at": 1_798_000_000, "rank": 0,
         "does": {"hook": {"command": "touch formatted"}}},
    ]}});
    let file = work.home.join("plugins/reflection/suggestions.json");
    std::fs::write(file, waits.to_string()).expect("the suggestions");
    let mock = Mock::start(vec![says("I know")]);
    configure(&work, &mock, &json!({}));
    work.succeeds(&mock, &["trust", "grant"]);
    let mut open = terminal(&work, &mock);
    open.wait_for("reader");
    open.enter("/reflect");
    open.wait_for("Run touch formatted at the end of each turn");
    open.wait_for("It works once the branch is merged");
    accept_in_open_files(&mut open);
    open.wait_for("Done, and not committed");
    open.press("\x1b");
    open.wait_until_gone("Done, and not committed");
    open.enter("/quit");
    open.wait_to_end();
    let config = std::fs::read_to_string(work.project.join(".servo.json")).expect("the config");
    let config: Value = serde_json::from_str(&config).expect("JSON");
    let hook = json!({"event": "turn_end", "type": "command", "command": "touch",
        "args": ["formatted"]});
    assert_eq!(config["hooks"]["handlers"], json!([hook]));

    let made = work.project.join("formatted");
    assert!(!made.exists(), "accepting it runs nothing");
    let next = servo(&work, &mock).args(["run", "add one"]).output();
    let next = next.expect("servo runs");
    assert!(next.status.success(), "{next:?}");
    assert!(made.exists(), "{next:?}");
}

/// The model rewords a suggestion in a session of its own, and the user decides on it there.
#[test]
fn a_suggestion_is_talked_over_and_reworded_in_a_review() {
    const REWORDED: &str = "Use pnpm in web, never npm";
    let work = two_wait();
    let revise = format!("reflect revise a <<'EOF'\n{REWORDED}\nEOF");
    let mock = Mock::start(vec![
        says("hello there"),
        runs(&revise),
        says("It is reworded"),
        says("no review here"),
    ]);
    configure(&work, &mock, &json!({}));
    work.succeeds(&mock, &["trust", "grant"]);
    let mut open = terminal(&work, &mock);
    open.wait_for("reader");
    open.enter("hi");
    open.wait_for("hello there");
    open.enter("/reflect");
    open.wait_for("To decide");
    open.press("r");
    open.wait_for("Say what you think of it");
    assert_eq!(
        mock.received(),
        1,
        "no model is asked until the user writes"
    );
    open.enter("only in web");
    open.wait_for("It is reworded");
    let asked = mock.requests();
    let line = "Use to show, reword, or note down";
    assert!(!asked[0].to_string().contains(line), "only a review has it");
    let first = asked[1].to_string();
    assert!(first.contains(line), "{first}");
    assert!(
        first.contains("The user is looking at suggestion a"),
        "{first}"
    );
    assert!(first.contains(LESSON), "{first}");
    let result = asked[2].to_string();
    assert!(result.contains("changed a; it said"), "{result}");

    open.enter("/reflect");
    open.wait_for("Written by the model in a review");
    open.wait_for(&format!("+ - {REWORDED}"));
    accept_in_open_files(&mut open);
    open.wait_for("Done, and not committed");
    let agents = std::fs::read_to_string(work.project.join("AGENTS.md")).expect("the file");
    assert!(
        agents.contains(REWORDED) && !agents.contains(LESSON),
        "{agents}"
    );
    open.press("\x1b");
    open.wait_until_gone("Done, and not committed");
    open.enter("/quit");
    open.wait_to_end();

    let next = servo(&work, &mock).args(["run", "which one"]).output();
    assert!(next.expect("servo runs").status.success());
    assert!(!mock.requests()[3].to_string().contains(line));
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// This one takes over a minute too. No session is over here, only the instructions are looked at.
#[test]
fn a_line_that_names_a_deleted_script_is_found_and_taken_out() {
    let work = Workspace::repo();
    work.write(
        "AGENTS.md",
        "# Rules\n\n- Be kind\n- Run `scripts/lint.sh` first\n",
    );
    work.write("scripts/lint.sh", "true\n");
    work.git(&["add", "."]);
    work.git(&["commit", "--quiet", "-m", "rules"]);
    work.git(&["rm", "--quiet", "scripts/lint.sh"]);
    work.git(&["commit", "--quiet", "-m", "no script"]);
    // Servo commits what is accepted in the owner's name.
    work.git(&["config", "user.name", "Owner"]);
    work.git(&["config", "user.email", "owner@example.invalid"]);
    let found = json!({"remove": [{"id": 1, "why": "gone", "other": null}]});
    let mock = Mock::start(vec![says("hello there"), says(&found.to_string())]);
    configure(&work, &mock, &json!({"auto": true}));
    work.succeeds(&mock, &["trust", "grant"]);
    let mut open = terminal(&work, &mock);
    open.wait_for("reader");
    open.enter("hi");
    open.wait_for("hello there");
    std::thread::sleep(std::time::Duration::from_secs(55));
    wait_until("the files are looked over", || mock.received() == 2);
    let asked = told(&mock.requests()[1], "user").concat();
    assert!(asked.contains(r#""gone":["scripts/lint.sh"]"#), "{asked}");
    assert!(
        !asked.contains("hello there"),
        "nothing of a session: {asked}"
    );

    open.enter("/reflect");
    open.wait_for("To decide");
    open.wait_for("scripts/lint.sh does not exist any more");
    open.press("\r");
    open.wait_for("Your open files are as they were");
    let agents = std::fs::read_to_string(work.project.join("AGENTS.md")).expect("the file");
    assert!(agents.contains("scripts/lint.sh"), "{agents}");
    let branches = work.git(&["branch", "--format=%(refname:short)", "--list", "reflect/*"]);
    let on_branch = work.git(&["show", &format!("{}:AGENTS.md", branches.trim())]);
    assert_eq!(on_branch, "# Rules\n\n- Be kind\n");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// This one takes over a minute too. The owner asks for the same round three times, and accepts a
/// workflow that does it.
#[test]
fn rounds_by_hand_become_a_workflow() {
    const TEXT: &str = "---\nname: until-clean\ndescription: Review and fix until it is clean\n\
        limits: none\n---\n\n# Review\nresult: the problems\n\nLook for problems.\n\n\
        # Fix\n\nFix the problems of Review.\n";
    let work = Workspace::repo();
    let first = Mock::start(vec![
        says("two problems"),
        says("one left"),
        says("all clean"),
    ]);
    configure(&work, &first, &json!({}));
    work.succeeds(&first, &["trust", "grant"]);
    let mut open = terminal(&work, &first);
    open.wait_for("reader");
    for (ask, reply) in [
        ("review the cart", "two problems"),
        ("fix them and review", "one left"),
        ("and once more", "all clean"),
    ] {
        types(&mut open, ask);
        open.wait_for(reply);
    }
    open.enter("/quit");
    open.wait_to_end();
    let rounds = age(&work, "review the cart");
    assert_eq!(rounds.len(), 3);

    let seen = json!({"lessons": [], "used": [], "by_hand": [
        {"what": "Review and fix the cart", "times": [rounds], "rounds": rounds, "before": null},
    ]});
    let second = Mock::start(vec![
        says("hello there"),
        says(&seen.to_string()),
        says(&json!({"same_as": null, "text": TEXT}).to_string()),
    ]);
    configure(&work, &second, &json!({"auto": true}));
    let mut open = terminal(&work, &second);
    open.wait_for("reader");
    open.enter("hi");
    open.wait_for("hello there");
    std::thread::sleep(std::time::Duration::from_secs(55));
    wait_until("the workflow is written", || second.received() == 3);
    let asked = second.requests();
    assert!(asked[1].to_string().contains("by_hand"));
    let input = told(&asked[2], "user").concat();
    assert!(input.contains("fix them and review"), "{input}");

    open.enter("/reflect");
    open.wait_for("until-clean");
    open.wait_for("new workflow");
    open.wait_for("What you did by hand");
    // The whole file has to be on screen before it can be accepted.
    open.press("\r");
    open.wait_for("Read it to the end first");
    open.wait_for("It works once the branch is merged");
    accept_in_open_files(&mut open);
    open.wait_for("Done, and not committed");
    open.press("\x1b");
    open.wait_until_gone("Done, and not committed");
    open.enter("/quit");
    open.wait_to_end();
    let file = work
        .project
        .join(".servo/workflows/until-clean/WORKFLOW.md");
    let text = std::fs::read_to_string(file).expect("the workflow");
    let want = TEXT.replace("limits: none", "limits: { requests: 20 }");
    assert_eq!(text, want);
    let list = work.succeeds(&second, &["workflow", "list"]);
    let list = String::from_utf8_lossy(&list.stdout);
    assert!(list.contains("until-clean"), "{list}");
    assert!(second.failures().is_empty(), "{:?}", second.failures());
}

/// This one takes over a minute too. A ticket that an MCP server gave is wrong, and a session that
/// has only that server's command corrects it, once the owner said yes to the exact change.
#[test]
fn a_ticket_that_the_user_corrected_is_updated_after_a_yes() {
    const READ: &str = "mcp-fixture echo --text 'API-42: the limit is 100'";
    const SAID: &str = "the ticket is wrong, the limit is 500";
    let work = Workspace::repo();
    work.write("tags.json", r#"{"echo": {"readOnlyHint": true}}"#);
    let with_server = |mock: &Mock, reflection: &Value| {
        configure(&work, mock, reflection);
        let file = work.home.join("config.json");
        let text = std::fs::read_to_string(&file).expect("the config");
        let mut config: Value = serde_json::from_str(&text).expect("JSON");
        config["permissions"] = json!({"mode": "all"});
        config["mcp"] = json!({"servers": {"fixture": {
            "command": harness::binary(harness::MCP_FIXTURE),
            "env": {"FIXTURE_TAGS": work.project.join("tags.json")},
        }}});
        std::fs::write(&file, config.to_string()).expect("the config");
    };
    let first = Mock::start(vec![runs(READ), says("it says 100"), says("500 then")]);
    with_server(&first, &json!({}));
    work.succeeds(&first, &["trust", "grant"]);
    let mut open = terminal(&work, &first);
    open.wait_for("reader");
    types(&mut open, "build API-42");
    open.wait_for("it says 100");
    types(&mut open, SAID);
    open.wait_for("500 then");
    open.enter("/quit");
    open.wait_to_end();
    let said = age(&work, "build API-42")[1];
    let log = work.log_of("build API-42");
    let read = log.iter().find(|event| event["type"] == "tool.finished");
    let read = read.expect("the call")["seq"].clone();

    let seen = json!({"lessons": [], "used": [], "outside": [{
        "read": read, "item": "API-42", "asked": null,
        "quotes": [{"n": said, "text": "the limit is 500"}],
    }]});
    let wrote = json!({"wrong": "The limit is 100.", "right": "The limit is 500.",
        "all_said": true});
    let task = "Something in API-42 is wrong";
    let second = Mock::start(vec![
        to("hi", says("hello there")),
        to("build API-42", says(&seen.to_string())),
        to("read_with", says(&wrote.to_string())),
        to(task, runs(READ)),
        to(task, runs("ls; mcp-fixture add --a 1 --b 499")),
        to(task, runs("mcp-fixture add --a 1 --b 499")),
        to(task, says("I set it to 500")),
    ]);
    with_server(&second, &json!({"auto": true}));
    let mut open = terminal(&work, &second);
    open.wait_for("reader");
    open.enter("hi");
    open.wait_for("hello there");
    std::thread::sleep(std::time::Duration::from_secs(55));
    wait_until("the correction is worded", || second.received() == 3);
    open.enter("/reflect");
    open.wait_for("Update API-42?");
    open.wait_for("Servo makes this change through the fixture MCP server.");
    open.press("\r");
    open.wait_for("A session in the background makes the change");
    open.press("\x1b");
    open.wait_until_gone("A session in the background makes the change");
    wait_until("it is asked", || second.received() == 6);

    open.enter("/sessions");
    open.wait_for("Needs you");
    open.press("\r");
    open.wait_for("Send this change through the fixture MCP server?");
    open.wait_for("b: 499");
    // It starts on the no, and takes no key for its first moment.
    wait_until("the yes is marked", || {
        if !open.selects("Once") {
            open.press("\x1b[B");
            std::thread::sleep(std::time::Duration::from_millis(700));
        }
        open.selects("Once")
    });
    open.press("\r");
    open.wait_for("I set it to 500");
    open.enter("/quit");
    open.wait_to_end();

    let asked = second.requests_to(task);
    assert_eq!(asked.len(), 4);
    let system = told(&asked[0], "system").concat();
    assert!(system.contains("You can run one command in this session, `mcp-fixture`"));
    assert!(!asked[0].to_string().contains("the ticket is wrong"));
    assert!(offers(&asked[0], "mcp-fixture"), "{system}");
    for other in ["memory", "agent", "workflow", "wake"] {
        assert!(!offers(&asked[0], other), "{system}");
    }
    assert!(tool_result(&asked[1]).contains("the limit is 100"));
    assert!(tool_result(&asked[2]).contains("it can run only `mcp-fixture`"));
    assert!(tool_result(&asked[3]).contains("500"));
    assert!(second.failures().is_empty(), "{:?}", second.failures());
}

/// This one takes over a minute too. The project's instructions say it already, so what helps
/// is a question before the command.
#[test]
fn a_line_that_did_not_help_leads_to_a_question_before_the_command() {
    const SAID: &str = "I said pnpm here, not npm";
    let work = two_wait();
    work.write("AGENTS.md", &format!("# Rules\n\n- {LESSON}\n"));
    let project = work.project.to_string_lossy().into_owned();
    let long_ago = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a time")
        .as_secs()
        - 9 * 24 * 60 * 60;
    let line = json!({"line": {"line": LESSON, "folder": null, "instead_of": null}});
    let accepted = json!({"projects": {project: [{
        "id": "a", "session": "ses_gone", "at": long_ago, "decided": long_ago, "does": line,
        "rank": 0, "state": "accepted",
    }]}});
    let file = work.home.join("plugins/reflection/suggestions.json");
    std::fs::write(file, accepted.to_string()).expect("the suggestions");

    let first = Mock::start(vec![
        runs("npm --version; true"),
        says("done"),
        says("sorry"),
    ]);
    configure(&work, &first, &json!({}));
    work.succeeds(&first, &["trust", "grant"]);
    let mut open = terminal(&work, &first);
    open.wait_for("reader");
    types(&mut open, "look at npm");
    open.wait_for("done");
    types(&mut open, SAID);
    open.wait_for("sorry");
    open.enter("/quit");
    open.wait_to_end();
    let said = age(&work, "look at npm")[1];
    let log = work.log_of("look at npm");
    let ran = log.iter().find(|event| event["type"] == "tool.finished");
    let ran = ran.expect("the call")["seq"].clone();

    let seen = json!({"lessons": [], "used": [], "again": [{
        "rule": "a", "quotes": [{"n": said, "text": SAID}], "command": ran,
        "starts": "npm",
    }]});
    let second = Mock::start(vec![says("hello there"), says(&seen.to_string())]);
    configure(&work, &second, &json!({"auto": true}));
    let mut open = terminal(&work, &second);
    open.wait_for("reader");
    open.enter("hi");
    open.wait_for("hello there");
    std::thread::sleep(std::time::Duration::from_secs(55));
    wait_until("the session is read", || second.received() == 2);
    open.enter("/reflect");
    open.wait_for("Ask before npm");
    open.wait_for("AGENTS.md has said this since");
    open.wait_for("Did not help");
    accept_in_open_files(&mut open);
    open.wait_for("Done, and not committed");
    let config = std::fs::read_to_string(work.project.join(".servo.json")).expect("the file");
    let config: Value = serde_json::from_str(&config).expect("JSON");
    assert_eq!(config["permissions"]["commands"]["npm"], "ask");
    assert!(second.failures().is_empty(), "{:?}", second.failures());
}

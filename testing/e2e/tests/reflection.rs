//! Reflection through the real binary: the owner corrects Servo once, turns it on, and a later
//! session starts with what they said.

#![cfg(unix)]

use std::process::Command;

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{Terminal, Workspace, runs, says, told, wait_until};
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
    open.press("\r");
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
    open.wait_for("It works from the next session on");
    open.press("\r");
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
    open.press("\r");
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
    open.wait_for("Done, and not committed");
    let agents = std::fs::read_to_string(work.project.join("AGENTS.md")).expect("the file");
    assert_eq!(agents, "# Rules\n\n- Be kind\n");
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
    open.wait_for("You start it in /workflows");
    open.press("\r");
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

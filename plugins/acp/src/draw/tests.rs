use servo_agent_plugin_sdk::view::BlockPart;

use super::*;

fn block(id: &str, state: &str, kind: Value) -> Block {
    let mut block = kind;
    let more = json!({"id": id, "order": 1, "state": state, "text": "In [words]"});
    for (key, value) in more.as_object().expect("it is one") {
        if block.get(key).is_none() {
            block[key] = value.clone();
        }
    }
    serde_json::from_value(block).expect("it is a block")
}

fn add(id: &str, part: BlockPart, add: &str) -> ViewText {
    let part = json!(part);
    serde_json::from_value(json!({"id": id, "part": part, "add": add})).expect("it is more text")
}

fn as_json(said: Vec<SessionUpdate>) -> Vec<Value> {
    said.iter().map(|said| json!(said)).collect()
}

/// What is said, when it is only text.
fn words(said: Vec<SessionUpdate>) -> Vec<String> {
    let said = as_json(said).into_iter();
    said.map(|said| {
        let text = said["content"]["text"].as_str();
        text.unwrap_or_else(|| panic!("no text: {said}")).to_owned()
    })
    .collect()
}

fn reply(id: &str, state: &str, markdown: &str) -> Block {
    block(id, state, json!({"kind": "reply", "markdown": markdown}))
}

fn command(state: &str, ran: &str, more: Value) -> Block {
    let mut command = json!({"kind": "command", "command": "make\nmake test", "ran": ran});
    for (key, value) in more.as_object().expect("it is one") {
        command[key] = value.clone();
    }
    block("5.0", state, command)
}

fn output(end: &str) -> Value {
    json!({"output": {"end": end, "bytes": end.len()}})
}

#[test]
fn a_reply_is_said_as_it_grows() {
    let mut drawing = Drawing::default();
    assert_eq!(words(drawing.block(&reply("1.0", "live", "Hel"))), ["Hel"]);
    assert_eq!(
        words(drawing.more(&add("1.0", BlockPart::Markdown, "lo"))),
        ["lo"]
    );
    assert_eq!(words(drawing.block(&reply("1.0", "done", "Hello."))), ["."]);
    // What is over is not said again, and more of it is nothing.
    assert!(drawing.block(&reply("1.0", "done", "Hello.")).is_empty());
    assert!(
        drawing
            .more(&add("1.0", BlockPart::Markdown, "x"))
            .is_empty()
    );
    // The next one stands apart from it.
    assert_eq!(
        words(drawing.block(&reply("2.0", "done", "Next"))),
        ["\n\nNext"]
    );
}

#[test]
fn a_reply_with_other_words_is_said_whole() {
    let mut drawing = Drawing::default();
    drawing.block(&reply("1.0", "live", "Hello"));
    let said = as_json(drawing.block(&reply("1.0", "live", "Goodbye")));
    assert_eq!(said[0]["content"]["text"], "\n\nGoodbye");
    assert_eq!(said[0]["messageId"], "1.0-again");
}

#[test]
fn thoughts_are_apart_from_replies() {
    let mut drawing = Drawing::default();
    let thought = block("1.0", "done", json!({"kind": "thought", "markdown": "Hm"}));
    let said = as_json(drawing.block(&thought));
    assert_eq!(said[0]["sessionUpdate"], "agent_thought_chunk");
    assert_eq!(words(drawing.block(&reply("2.0", "done", "Yes"))), ["Yes"]);
}

#[test]
fn a_reply_that_broke_off_is_named() {
    let mut drawing = Drawing::default();
    drawing.block(&reply("1.0", "live", "Hel"));
    let said = words(drawing.removed("1.0".parse().expect("an ID")));
    assert!(said[0].contains("broke off"), "{said:?}");
    assert!(drawing.removed("9.0".parse().expect("an ID")).is_empty());
}

#[test]
fn a_message_of_the_owner_names_its_files() {
    let blob = json!("sha256:0");
    let user = json!({
        "kind": "user", "msg_id": null, "message": "Look",
        "attachments": [
            {"media_type": "image/png", "blob": blob, "name": "cat.png"},
            {"media_type": "image/png", "blob": blob},
        ],
    });
    let mut drawing = Drawing::default();
    let said = as_json(drawing.block(&block("1.0", "done", user.clone())));
    assert_eq!(said[0]["sessionUpdate"], "user_message_chunk");
    assert_eq!(said[0]["content"]["text"], "Look\n\n`cat.png`\n\n`a file`");
    assert!(drawing.block(&block("1.0", "done", user)).is_empty());
}

#[test]
fn what_comes_from_outside_is_quoted() {
    let outside = json!({
        "kind": "outside", "msg_id": null, "from": "issue *1*", "message": "a\nb\u{202e}",
    });
    let said = words(Drawing::default().block(&block("1.0", "done", outside)));
    assert_eq!(said, ["From issue \\*1\\*:\n\n> a\n> b\\u{202e}"]);
}

#[test]
fn other_blocks_are_one_plain_line_each() {
    let mut drawing = Drawing::default();
    let mut say =
        |id: &str, state: &str, kind: Value| words(drawing.block(&block(id, state, kind)));
    let warning = json!({"kind": "warning", "hint": "do this"});
    assert_eq!(say("1.0", "done", warning), ["In \\[words\\]. Do this"]);
    let failure = json!({"kind": "failure"});
    assert_eq!(say("2.0", "done", failure), ["\n\nIn \\[words\\]"]);
    let note = json!({"kind": "note", "about": "model"});
    assert!(say("3.0", "live", note.clone()).is_empty());
    assert_eq!(say("3.0", "done", note), ["\n\nIn \\[words\\]"]);
    let end = json!({"kind": "turn_end", "reason": "completed"});
    assert!(say("4.0", "done", end).is_empty());
    let newer = json!({"kind": "something_new"});
    assert_eq!(say("5.0", "done", newer), ["\n\nIn \\[words\\]"]);
    let asked = json!({
        "kind": "question", "question_id": "q", "call_id": "c", "question": "Why?",
    });
    assert!(say("6.0", "done", asked).is_empty());
}

#[test]
fn a_command_is_an_entry_that_changes() {
    let mut drawing = Drawing::default();
    assert!(
        drawing
            .block(&command("live", "writing", json!({})))
            .is_empty()
    );
    let said = as_json(drawing.block(&command("live", "running", json!({}))));
    assert_eq!(said[0]["sessionUpdate"], "tool_call");
    assert_eq!(said[0]["title"], "make");
    assert_eq!(said[0]["status"], "in_progress");

    assert!(
        drawing
            .more(&add("5.0", BlockPart::Output, "one\n"))
            .is_empty()
    );
    assert!(drawing.is_behind());
    let said = as_json(drawing.catch_up());
    assert_eq!(said[0]["content"][1]["content"]["text"], "```\none\n```");
    assert!(!drawing.is_behind() && drawing.catch_up().is_empty());

    let mut over = output("one\ntwo\n");
    over["exit_code"] = json!(2);
    over["description"] = json!("Build it");
    let said = as_json(drawing.block(&command("done", "failed", over)));
    assert_eq!(said[0]["sessionUpdate"], "tool_call_update");
    assert_eq!(said[0]["status"], "failed");
    assert_eq!(said[0]["title"], "Build it");
    let content = said[0]["content"].to_string();
    assert!(
        content.contains("make test") && content.contains("two"),
        "{content}"
    );
    assert!(content.contains("Exit code 2."), "{content}");
}

#[test]
fn how_a_command_ended_is_said() {
    let said = |ran: &str, more: Value| {
        let said = as_json(Drawing::default().block(&command("done", ran, more)));
        json!(said).to_string()
    };
    assert!(said("job", json!({"job": "j1"})).contains("It goes on as job j1."));
    assert!(said("failed", json!({"timed_out": true})).contains("ran out of time"));
    assert!(said("failed", json!({"signal": 9})).contains("Ended by signal 9."));
    assert!(said("stopped", json!({})).contains("Interrupted."));
    let problem = json!({"problem": {"message": "it is refused", "hint": "ask"}});
    assert!(said("refused", problem).contains("it is refused. Ask"));
    let binary = json!({"output": {"end": "", "bytes": 7, "binary": true}});
    assert!(said("ok", binary).contains("[7 bytes that are not text]"));
    let long = json!({"output": {"start": "first", "end": "last", "bytes": 9, "more": true}});
    assert!(said("ok", long).contains("first\\n[...]\\nlast"));
}

#[test]
fn a_long_output_keeps_its_end() {
    let mut drawing = Drawing::default();
    drawing.block(&command("live", "running", json!({})));
    for _ in 0..3 {
        drawing.more(&add("5.0", BlockPart::Output, &"é".repeat(OUTPUT_MOST / 2)));
    }
    let said = json!(as_json(drawing.catch_up())).to_string();
    assert!(said.contains("[...]"));
    assert!(said.len() < 3 * OUTPUT_MOST, "{}", said.len());
}

#[test]
fn a_terminal_gets_each_piece_once() {
    let mut drawing = Drawing::new(Output::Terminal("terminal_output"));
    let printed = |said: &[Value]| -> String {
        let data = said
            .iter()
            .filter_map(|it| it["_meta"]["terminal_output"]["data"].as_str());
        data.collect()
    };
    let said = as_json(drawing.block(&command("live", "running", output("one\n"))));
    assert_eq!(
        said[0]["_meta"]["terminal_info"]["terminal_id"], "5.0",
        "{said:?}"
    );
    assert_eq!(printed(&said), "one\n");
    let said = as_json(drawing.more(&add("5.0", BlockPart::Output, "two\n")));
    assert_eq!(printed(&said), "two\n");
    assert!(!drawing.is_behind());

    let mut over = output("one\ntwo\nthree\n");
    over["exit_code"] = json!(1);
    let said = as_json(drawing.block(&command("done", "failed", over)));
    assert_eq!(printed(&said), "three\n\nExit code 1.\n");
    let exit = said.iter().find_map(|it| it["_meta"].get("terminal_exit"));
    assert_eq!(exit.expect("it ended")["exit_code"], 1);
}

#[test]
fn a_terminal_that_missed_something_is_told() {
    let mut drawing = Drawing::new(Output::Terminal("terminal_output"));
    drawing.block(&command("live", "running", output("one\n")));
    let said = as_json(drawing.block(&command("live", "running", output("nine\n"))));
    let said = json!(said).to_string();
    assert!(said.contains("[...]\\nnine"), "{said}");
    let mut drawing = Drawing::new(Output::Terminal("terminal_output"));
    drawing.block(&command("live", "running", json!({})));
    drawing.more(&add("5.0", BlockPart::Output, &"line\n".repeat(400)));
    // The block holds only the end, which the terminal has.
    let said = as_json(drawing.block(&command("live", "running", output("line\nline\n"))));
    assert!(!json!(said).to_string().contains("line\\nline"), "{said:?}");
}

#[test]
fn a_command_that_is_taken_away_did_not_run() {
    let mut drawing = Drawing::default();
    drawing.block(&command("live", "waiting", json!({})));
    let said = as_json(drawing.removed("5.0".parse().expect("an ID")));
    assert_eq!(said[0]["status"], "failed");
    assert!(said[0].to_string().contains("It did not run."));
}

#[test]
fn a_command_that_went_on_as_a_job_can_change_again() {
    let mut drawing = Drawing::default();
    drawing.block(&command("done", "ok", json!({})));
    let said = as_json(drawing.block(&command("done", "job", json!({"job": "j2"}))));
    assert_eq!(said[0]["sessionUpdate"], "tool_call_update");
    assert!(said[0].to_string().contains("job j2"));
}

#[test]
fn a_block_that_was_passed_over_is_not_said() {
    let mut drawing = Drawing::default();
    let known = reply("1.0", "done", "Known");
    drawing.pass_over(&known);
    assert!(drawing.block(&known).is_empty());
}

#[test]
fn a_thought_stays_one_whatever_is_said_meanwhile() {
    let thought = |markdown| {
        block(
            "1.0",
            "live",
            json!({"kind": "thought", "markdown": markdown}),
        )
    };
    let mut drawing = Drawing::default();
    drawing.block(&thought("Let"));
    drawing.line("A line of its own.");
    let more = as_json(drawing.more(&add("1.0", BlockPart::Markdown, " me")));
    assert_eq!(more[0]["sessionUpdate"], "agent_thought_chunk");
    drawing.interrupted();
    let more = as_json(drawing.more(&add("1.0", BlockPart::Markdown, " see")));
    assert_eq!(more[0]["sessionUpdate"], "agent_thought_chunk");
    // It was not a reply that broke off.
    drawing.line("Another.");
    let id = thought("").id;
    assert!(drawing.removed(id).is_empty());

    // A reply is one that did, also behind a line of its own.
    drawing.block(&reply("2.0", "live", "Hel"));
    drawing.interrupted();
    let id = reply("2.0", "live", "").id;
    assert_eq!(drawing.removed(id).len(), 1);
}

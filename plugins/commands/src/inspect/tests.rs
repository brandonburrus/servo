use std::sync::Arc;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::{
    AgentState, Browser, BrowserRowKind, BrowserSource, Event, EventPayload, InspectedAgent,
    InspectedMessage, InspectedStep, Inspection, Message, MsgId, PageContent, PagePart, Pricing,
    PromptReport, PromptSection, SentAside, SentRequest, SentRequests, SentReview, SessionId,
    SessionMeta, SessionStatus, Sheet, StepKind, StoredRecord, ToolDefinition,
};

use super::*;
use crate::testing::{Fake, Said, does_its_work};

/// The clock of every fixture, which counts seconds from here.
const START: u64 = 1_000_000;

/// A step of `kind` made of `events`, each a second and a `seq` it says for itself.
fn step(kind: StepKind, text: &str, events: Vec<(u64, Value)>) -> InspectedStep {
    let mut step = InspectedStep::new(kind, text);
    for (at, mut event) in events {
        event["seq"] = json!(at);
        event["ts"] = json!("2026-12-26T10:00:00.000Z");
        let kind = event["type"].as_str().expect("a type").to_owned();
        let mut record = StoredRecord::new(at, kind, Some(event.to_string().into()));
        record.at_ms = Some(START + at * 1_000);
        record.clock = format!("10:00:{at:02}");
        step.records.push(record);
        let event: Event = serde_json::from_value(event).expect("an event");
        step.events.push(Arc::new(event));
    }
    if let Some(first) = step.records.first() {
        step.at_ms = first.at_ms;
        step.clock.clone_from(&first.clock);
    }
    step
}

fn under(mut step: InspectedStep, head: usize) -> InspectedStep {
    step.under = Some(head);
    step
}

fn created() -> InspectedStep {
    let event = json!({"type": "session.created", "schema_version": 8, "session_id": "s_1",
        "cwd": "/work", "model": "large", "provider": "acme", "api": "chat_completions",
        "executor": "none", "servo_version": "1.2.3", "plugins": [],
        "system_prompt_sha256": "aa", "system_prompt_blob": "sha256:aa"});
    step(StepKind::Session, "", vec![(1, event)])
}

fn prompt() -> InspectedStep {
    let mut prompt = step(StepKind::SystemPrompt, "Be brief.\nUse bash.", vec![]);
    prompt.requests = 2;
    prompt
}

fn tools() -> InspectedStep {
    let text = serde_json::to_string(&ToolDefinition::bash()).expect("tools");
    step(StepKind::Tools, &text, vec![])
}

/// A message whose turn goes from the second `from` to `to`.
fn message(text: &str, from: u64, to: u64) -> InspectedStep {
    let said = json!({"type": "user.message", "msg_id": "m", "content":
        [{"type": "text", "text": text}]});
    let begun = json!({"type": "turn.started", "turn_id": "t"});
    let ended = json!({"type": "turn.finished", "turn_id": "t", "reason": "completed"});
    step(
        StepKind::Message,
        text,
        vec![(from, said), (from, begun), (to, ended)],
    )
}

fn request(model: &str) -> Value {
    json!({"type": "model.request", "turn_id": "t", "req_id": "r", "attempt": 1,
        "provider": "acme", "api": "chat_completions", "encoder_version": 8, "model": model,
        "params": {}, "system_prompt_sha256": "aa", "body_sha256": "bb", "body_len": 1})
}

fn response(blocks: Value, latency_ms: u64) -> Value {
    json!({"type": "model.response", "req_id": "r", "msg_id": "m", "blocks": blocks,
        "finish_reason": "stop", "latency_ms": latency_ms, "interrupted": false,
        "usage": {"input_tokens": 2_000, "output_tokens": 100, "cached_tokens": 1_500}})
}

fn started(call: &str, command: &str) -> Value {
    json!({"type": "tool.started", "call_id": call, "description": "d", "command": command,
        "timeout_s": 30})
}

fn finished(call: &str, exit: i32, ms: u64, output: &str) -> Value {
    json!({"type": "tool.finished", "call_id": call, "exit_code": exit, "timed_out": false,
        "interrupted": false, "duration_ms": ms, "output_inline": output,
        "output_bytes": output.len(), "output_lines": output.lines().count(), "binary": false,
        "shell_reset": false, "cwd": "/work"})
}

fn asking(call: &str, line: &str) -> Value {
    json!({"type": "permission.requested", "permission_id": "p", "call_id": call, "line": line,
    "items": [
        {"kind": "command", "words": ["./reset", null], "verdict": "ask",
            "cause": {"type": "mode", "mode": "manual"}},
        {"kind": "command", "words": ["ls"], "verdict": "allow",
            "cause": {"type": "entry", "entry": "ls"}},
        {"kind": "file", "path": "/etc/hosts", "access": "write", "verdict": "ask",
            "cause": {"type": "entry", "entry": "/etc/**", "source": "/work/servo.toml"}},
    ]})
}

fn answering(answer: &str) -> Value {
    json!({"type": "permission.resolved", "permission_id": "p", "answer": answer, "by": "user"})
}

fn vetoed(call: &str) -> Value {
    json!({"type": "tool.vetoed", "call_id": call, "plugin": "guard", "reason": "It is too risky"})
}

/// The command `command` that a reply to the request at `seq` asked for, with what came
/// of it.
fn command(seq: u64, says: &str, command: &str, then: Vec<(u64, Value)>) -> InspectedStep {
    let arguments = json!({"command": command, "description": says}).to_string();
    let blocks = json!([{"type": "tool_call", "call_id": "c", "name": "bash",
        "arguments_raw": arguments}]);
    let mut events = vec![(seq, request("large")), (seq + 1, response(blocks, 1_000))];
    events.extend(then);
    let mut step = step(StepKind::Command, says, events);
    step.request = Some(seq);
    step
}

fn reply(seq: u64, model: &str, text: &str) -> InspectedStep {
    let blocks = json!([{"type": "text", "text": text}]);
    let events = vec![(seq, request(model)), (seq + 1, response(blocks, 2_500))];
    let mut step = step(StepKind::Reply, text, events);
    step.request = Some(seq);
    step
}

/// One message whose commands come out each way there is, and one that is answered.
fn steps() -> Vec<InspectedStep> {
    vec![
        created(),
        prompt(),
        tools(),
        message("Fix the build", 2, 20),
        under(
            command(
                3,
                "Build it",
                "make",
                vec![
                    (5, started("c", "make")),
                    (6, finished("c", 0, 4_000, "all good\n")),
                ],
            ),
            3,
        ),
        under(
            command(
                7,
                "Test it",
                "make test",
                vec![
                    (9, started("c", "make test")),
                    (10, finished("c", 2, 50, "1 FAILED")),
                ],
            ),
            3,
        ),
        under(
            command(
                11,
                "Reset staging",
                "./reset staging",
                vec![
                    (13, asking("c", "./reset staging")),
                    (16, answering("deny")),
                    (16, vetoed("c")),
                ],
            ),
            3,
        ),
        under(
            command(17, "Push it", "git push -f", vec![(19, vetoed("c"))]),
            3,
        ),
        message("Thanks", 30, 34),
        under(reply(31, "large", "Done.\nAll is well."), 8),
    ]
}

fn messages() -> Vec<InspectedMessage> {
    vec![InspectedMessage::new(
        MsgId::from("m"),
        "user",
        1,
        "user.message",
    )]
}

fn inspection() -> Inspection {
    let mut inspection = Inspection::default();
    inspection.messages = messages();
    inspection.steps = steps();
    inspection
}

fn prices() -> PriceTable {
    PriceTable::new().with_model(
        "acme",
        "large",
        Pricing::per_mtok(2.0, 10.0).expect("a price"),
    )
}

fn book() -> Book {
    Book::new(inspection(), &prices(), None)
}

/// The rows of the view `view`, each as what it says and the cells the view shows of it.
fn listed(browser: &Browser, view: &str) -> Vec<(String, Vec<String>)> {
    let at = browser
        .views
        .iter()
        .position(|each| each.name == view)
        .expect("the view");
    let of = &browser.views[at];
    browser
        .rows
        .iter()
        .filter(|row| row.views.contains(&at))
        .map(|row| {
            let text = match &row.other {
                Some(other) if of.other => other.clone(),
                _ => row.text.clone(),
            };
            let cells = of.columns.iter().map(|at| row.cells[*at].text.clone());
            (text, cells.filter(|cell| !cell.is_empty()).collect())
        })
        .collect()
}

fn texts(browser: &Browser, view: &str) -> Vec<String> {
    listed(browser, view)
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}

/// Everything `parts` say, one part a line.
fn words(parts: &[PagePart]) -> String {
    let mut said = String::new();
    for part in parts {
        let line = match part {
            PagePart::Text { text, .. }
            | PagePart::Note { text }
            | PagePart::KeyHint { text }
            | PagePart::Command { text }
            | PagePart::Output { text }
            | PagePart::Link { text, .. } => text.clone(),
            PagePart::Heading { text, note, .. } => match note {
                Some(note) => format!("# {text}: {note}"),
                None => format!("# {text}"),
            },
            PagePart::Field { name, value, .. } | PagePart::Bar { name, value, .. } => {
                format!("{name} = {value}")
            }
            PagePart::Record { seq, kind, .. } => format!("record {seq} {kind}"),
            PagePart::Fold {
                name, open, parts, ..
            } => {
                let sign = if *open { "v" } else { ">" };
                format!("{sign} {name}\n{}", words(parts))
            }
            other => format!("{other:?}"),
        };
        said.push_str(&line);
        said.push('\n');
    }
    said
}

#[track_caller]
fn says(parts: &[PagePart], what: &[&str]) {
    let words = words(parts);
    for what in what {
        assert!(words.contains(what), "{what:?} is not in:\n{words}");
    }
}

fn row_of(browser: &Browser, text: &str) -> usize {
    browser
        .rows
        .iter()
        .position(|row| row.text == text)
        .unwrap_or_else(|| panic!("no row says {text:?}"))
}

/// Every step is a row that says how it came out, under the message it answers.
#[test]
fn every_step_is_a_row_that_says_how_it_came_out() {
    let browser = book().browser();
    let rows = listed(&browser, "Everything");
    let rows: Vec<(&str, String)> = rows
        .iter()
        .map(|(text, cells)| (text.as_str(), cells.join(" | ")))
        .collect();
    assert_eq!(
        rows,
        [
            ("Whole session", "22.0s  $0.0250".to_owned()),
            ("System prompt", "~4 tokens".to_owned()),
            ("Tool definitions", browser.rows[2].cells[2].text.clone()),
            ("Fix the build", "18.0s  $0.0200".to_owned()),
            ("Build it", "4.0s | ✓".to_owned()),
            ("Test it", "50ms | exit 2".to_owned()),
            ("Reset staging", "3.0s | You said no".to_owned()),
            ("Push it", "Blocked".to_owned()),
            ("Thanks", "4.0s  $0.0050".to_owned()),
            ("Done.", String::new()),
        ]
    );
    let kinds: Vec<_> = browser.rows.iter().map(|row| row.kind).collect();
    assert_eq!(kinds[0], BrowserRowKind::Whole);
    assert_eq!(kinds[3], BrowserRowKind::Head);
    assert_eq!(browser.rows[4].under, Some(3));
    assert_eq!(browser.rows[9].under, Some(8));
    assert_eq!(browser.start, 9, "it opens where the session is");
    let facts: Vec<_> = browser.rows[0]
        .facts
        .iter()
        .map(|fact| &fact.text)
        .collect();
    assert_eq!(
        facts,
        [
            "2 messages",
            "22.0s",
            "$0.0250",
            "1 blocked",
            "1 refused",
            "1 failed"
        ]
    );
}

/// The other views are the steps that a person came for: what ran, what went wrong, and
/// what was asked about, which says the command line itself.
#[test]
fn the_views_are_what_ran_what_went_wrong_and_what_was_asked() {
    let browser = book().browser();
    let commands = ["Build it", "Test it", "Reset staging", "Push it"];
    assert_eq!(texts(&browser, "Commands"), commands);
    assert_eq!(texts(&browser, "Problems"), commands[1..]);
    assert_eq!(
        listed(&browser, "Permissions"),
        [
            ("./reset staging".to_owned(), vec!["You said no".to_owned()]),
            ("git push -f".to_owned(), vec!["Blocked".to_owned()]),
        ]
    );
}

/// An app is told of each command who let it run, also of those that nobody was asked about.
#[test]
fn an_app_is_told_who_let_each_command_run() {
    let ran = |by: &str| {
        let mut start = started("c", by);
        start["allowed"] = json!({"by": by});
        command(3, by, by, vec![(5, start), (6, finished("c", 0, 1, ""))])
    };
    let ways = [
        "read_only",
        "entry",
        "mode",
        "project_edit",
        "reviewer",
        "session",
        "owner",
    ];
    let mut inspection = inspection();
    inspection.steps.extend(ways.map(ran));
    let allowed = |browser: &Browser| {
        let rows = listed(browser, "Permissions").into_iter();
        rows.map(|(_, cells)| cells.concat()).collect::<Vec<_>>()
    };
    let plain = Book::new(inspection.clone(), &prices(), None);
    assert_eq!(allowed(&plain.browser()), ["You said no", "Blocked"]);
    let told = Book::new(inspection, &prices(), None).for_app();
    assert_eq!(
        allowed(&told.browser()),
        [
            "You said no",
            "Blocked",
            "Read only",
            "Rule",
            "Mode",
            "Project edit",
            "Reviewer",
            "You",
            "You"
        ]
    );
}

/// The view of cost has each step's own share: a reply's request is on the first step it
/// made, and the time of a command on the command.
#[test]
fn the_view_of_cost_has_each_steps_share() {
    let browser = book().browser();
    let rows = listed(&browser, "Cost & time");
    let cells = |text: &str| {
        let row = rows.iter().find(|(said, _)| said == text);
        row.expect("the row").1.join(" ")
    };
    assert_eq!(cells("Build it"), "2.0k 100 5.0s $0.0050");
    assert_eq!(cells("Reset staging"), "2.0k 100 4.0s $0.0050");
    assert_eq!(cells("Fix the build"), "8.0k 400 18.0s $0.0200");
    assert_eq!(cells("Whole session"), "10.0k 500 22.0s $0.0250");
    let time = &browser.rows[row_of(&browser, "Build it")].cells[6];
    assert_eq!(time.value, Some(5_000));
}

/// The steps that one request made share its figures, and it is counted once.
#[test]
fn a_request_that_made_two_steps_is_counted_once() {
    let mut inspection = inspection();
    let mut second = reply(31, "large", "And more");
    second.under = Some(8);
    inspection.steps.push(second);
    let book = Book::new(inspection, &prices(), None);
    let browser = book.browser();
    let rows = listed(&browser, "Cost & time");
    assert!(!rows.iter().any(|(text, _)| text == "And more"));
    assert!(
        rows.contains(&(
            "Thanks".to_owned(),
            ["2.0k", "100", "4.0s", "$0.0050"]
                .map(str::to_owned)
                .to_vec()
        ))
    );
    let shared = book.read(10, Sheet::Details);
    says(
        &shared,
        &[
            "Tokens in = 2,000, 75% from cache",
            "Cost = $0.0050",
            "One request made 2 steps",
        ],
    );
}

/// An app also shows how full a step left the context, which commands of a session a row is,
/// and nothing of that is in the terminal.
#[test]
fn an_app_is_told_what_a_step_added_and_which_call_it_was() {
    let mut inspection = inspection();
    let mut last = reply(40, "large", "Done.");
    let mut said: Value = serde_json::to_value(&*last.events[1]).expect("an event");
    said["usage"] = json!({"input_tokens": 31_000, "output_tokens": 820});
    last.events[1] = Arc::new(serde_json::from_value(said).expect("an event"));
    inspection.steps.push(under(last, 8));
    let row = inspection.steps.len() - 1;

    let told = Book::new(inspection.clone(), &prices(), None).for_app();
    says(
        &told.read(row, Sheet::Details),
        &["Context after = 31.8k", "Added = 29.7k"],
    );
    let ids = |book: &Book| -> Vec<String> {
        let rows = book.browser().rows.into_iter();
        rows.map(|row| row.id).filter(|id| !id.is_empty()).collect()
    };
    assert!(
        ids(&told).iter().any(|id| id.ends_with(":c")),
        "{:?}",
        ids(&told)
    );

    let plain = Book::new(inspection, &prices(), None);
    let parts = format!("{:?}", plain.read(row, Sheet::Details));
    assert!(!parts.contains("Context after"), "{parts}");
    assert_eq!(ids(&plain), Vec::<String>::new());
}

/// A model with no known price costs an unknown amount, not nothing, and a total that
/// leaves it out says so.
#[test]
fn an_unknown_price_is_said() {
    let mut inspection = inspection();
    inspection.steps[9] = under(reply(31, "secret", "Done."), 8);
    let book = Book::new(inspection, &prices(), None);
    let rows = listed(&book.browser(), "Cost & time");
    assert!(
        rows.iter()
            .any(|(text, cells)| text == "Done." && cells.contains(&"Unknown".into()))
    );
    says(&book.read(9, Sheet::Details), &["Cost = Unknown"]);
    says(&book.read(8, Sheet::Details), &["# Cost: Unknown"]);
    let whole = book.read(0, Sheet::Details);
    says(
        &whole,
        &[
            "# Cost: $0.0200",
            "leaves out 1 request to a model with no known price",
        ],
    );
}

/// The whole session says where its time and money went, with a way to the steps that took
/// the most of each.
#[test]
fn the_whole_session_says_where_time_and_money_went() {
    let parts = book().read(0, Sheet::Details);
    says(
        &parts,
        &[
            "# Time: 22.0s",
            "Model = 6.5s",
            "Commands = 4.0s",
            "Waiting for you = 3.0s",
            "Servo and the rest = 8.4s",
            "Model = $0.0250 for 5 requests",
            "Tokens in = 10,000, 75% from cache",
            "Folder = /work",
            "Model = acme/large",
        ],
    );
    let slowest = parts.iter().find_map(|part| match part {
        PagePart::Link { row, text, .. } => Some((*row, text.trim())),
        _ => None,
    });
    assert_eq!(slowest, Some((Some(4), "5.0s  Build it")));
}

/// A command's details are its line, how it came out, what it printed, and who let it run
/// or kept it from running.
#[test]
fn a_commands_details_say_what_became_of_it() {
    let book = book();
    says(
        &book.read(4, Sheet::Details),
        &[
            "make\n",
            "# Result: Worked, 4.0s",
            "all good",
            "Ran for = 4.0s, of 30s allowed",
        ],
    );
    says(
        &book.read(5, Sheet::Details),
        &[
            "# Result: Failed, exit 2, 50ms",
            "1 FAILED",
            "Folder = /work",
        ],
    );
    let refused = book.read(6, Sheet::Details);
    says(
        &refused,
        &[
            "./reset staging",
            "# You were asked, and said no",
            "Servo asked because the permission mode is manual, and no entry covers ./reset …; \
             and the entry \"/etc/**\" in /work/servo.toml asks about writing /etc/hosts.",
            "Answered = 10:00:16, after 3.0s",
            "# What the agent was told",
            "It is too risky",
            "Your answer = 3.0s",
        ],
    );
    says(
        &book.read(7, Sheet::Details),
        &["# Blocked, not run", "By = plugin guard"],
    );
}

/// What a command came to, for each way it can end that the fixture has not.
#[test]
fn a_command_that_did_not_end_says_so() {
    let mut stopped = finished("c", 0, 5, "");
    stopped["interrupted"] = json!(true);
    let mut slow = finished("c", 0, 5, "");
    slow["timed_out"] = json!(true);
    let mut killed = finished("c", 0, 5, "");
    killed["exit_code"] = Value::Null;
    killed["signal"] = json!(9);
    let mut handed = finished("c", 0, 5, "");
    handed["exit_code"] = Value::Null;
    handed["job"] = json!("3");
    let cases = [
        (vec![(9, started("c", "x")), (9, handed)], "Job 3"),
        (vec![(9, started("c", "x")), (9, stopped)], "Interrupted"),
        (vec![(9, started("c", "x")), (9, slow)], "Timed out"),
        (vec![(9, started("c", "x")), (9, killed)], "signal 9"),
        (vec![(9, started("c", "x"))], "No result"),
        (vec![(9, asking("c", "x"))], "Waiting for you"),
        (vec![], "Not run"),
    ];
    for (events, came) in cases {
        let mut inspection = inspection();
        inspection.steps[4] = under(command(3, "Try it", "x", events), 3);
        let book = Book::new(inspection, &prices(), None);
        assert_eq!(book.browser().rows[4].cells[2].text, came);
        assert!(!book.read(4, Sheet::Details).is_empty());
    }
}

/// A command that came up more than once, and went wrong once, leads to the other times.
#[test]
fn the_same_command_leads_to_its_other_runs() {
    let mut inspection = inspection();
    let again = vec![
        (9, started("c", "make test")),
        (10, finished("c", 0, 50, "")),
    ];
    inspection.steps[4] = under(command(3, "Test first", "make test", again), 3);
    let parts = Book::new(inspection, &prices(), None).read(5, Sheet::Details);
    says(
        &parts,
        &[
            "# The same command in this session",
            "(this one)",
            "No output",
        ][..2],
    );
    let rows: Vec<_> = parts
        .iter()
        .filter_map(|part| match part {
            PagePart::Link { row: Some(row), .. } => Some(*row),
            _ => None,
        })
        .collect();
    assert_eq!(rows, [4, 5]);
}

/// The prompt is read whole, with each contribution under its name when the session still
/// has that prompt, and a tool with each of its arguments.
#[test]
fn the_prompt_and_the_tools_are_read_whole() {
    let mut report = PromptReport::default();
    report.text = "Be brief.\nUse bash.".to_owned();
    report.sections = vec![
        PromptSection::new("core.base", 0, 9),
        PromptSection::new("core.index", 10, 19),
    ];
    let named = Book::new(inspection(), &prices(), Some(report));
    says(
        &named.read(1, Sheet::Details),
        &[
            "with 2 requests",
            "# core.base\nBe brief.",
            "# core.index\nUse bash.",
        ],
    );
    let book = book();
    says(&book.read(1, Sheet::Details), &["Be brief.\nUse bash."]);
    says(
        &book.read(2, Sheet::Details),
        &[
            "with no request yet",
            "# bash",
            "# command: string, required",
            "# As sent, in JSON",
        ],
    );
}

/// The records of a step are the ones it was made of. A message and the whole session list
/// every record of theirs, each a way to its step.
#[test]
fn the_records_of_a_message_lead_to_their_steps() {
    let book = book();
    let own = words(&book.read(4, Sheet::Records));
    assert_eq!(
        own,
        "record 3 model.request\nrecord 4 model.response\nrecord 5 tool.started\nrecord 6 tool.finished\n"
    );
    let all = book.read(3, Sheet::Records);
    let to = all.iter().find_map(|part| match part {
        PagePart::Link { row, sheet, text } if text.contains("tool.started") => {
            Some((*row, *sheet))
        }
        _ => None,
    });
    assert_eq!(to, Some((Some(4), Some(Sheet::Records))));
    says(
        &book.read(0, Sheet::Records),
        &["Pick one to open its step", "session.created"],
    );
}

/// What was sent for a step: how much of it is what, each message, and the exact body when
/// the log can vouch for it.
#[test]
fn the_request_of_a_step_is_read_with_what_is_new_in_it() {
    let sent = |seq| {
        let mut sent = SentRequest::new(seq, "acme", "large");
        sent.system_prompt = "Be brief.\n\nSkills: a, b, c, d".to_owned();
        sent.sections = vec![
            PromptSection::new("core.base", 0, 9),
            PromptSection::new("skills.index", 11, 29),
        ];
        sent.tools = ToolDefinition::bash();
        sent.settings = vec![("reasoning_effort".to_owned(), json!("high"))];
        let text = |text: &str| Message::user(text);
        sent.messages = vec![text("Fix the build"), text("Thanks")];
        sent.earlier = 1;
        sent.body = (seq == 31).then(|| r#"{"model":"large"}"#.to_owned());
        sent.unverified = (seq != 31).then(|| "the hash differs".to_owned());
        match seq {
            7 => Err(servo_agent_plugin_sdk::Error::Other(
                "its prompt is gone".into(),
            )),
            _ => Ok(sent),
        }
    };
    let mut inspection = inspection();
    inspection.sent = SentRequests::new(sent);
    let book = Book::new(inspection, &prices(), None);
    let browser = book.browser();
    assert!(browser.rows[9].sheets.contains(&Sheet::Request));
    assert!(!browser.rows[3].sheets.contains(&Sheet::Request));

    let read = book.read(9, Sheet::Request);
    says(
        &read,
        &[
            "Request = 5 of 5, to acme/large",
            "Settings = reasoning_effort high",
            "Checked = matches",
            "System prompt = ~2",
            "Skills = ~4",
            "> System prompt",
            "> Tool definition: bash",
            "> 1 earlier message",
            "v 2 You\nThanks",
        ],
    );
    says(
        &book.read(9, Sheet::RequestBody),
        &["17 bytes", r#"{"model":"large"}"#],
    );
    says(
        &book.read(4, Sheet::Request),
        &["Checked = could not be confirmed", "v System prompt"],
    );
    says(&book.read(4, Sheet::RequestBody), &["the hash differs"]);
    says(&book.read(5, Sheet::Request), &["its prompt is gone"]);
    assert!(book.read(3, Sheet::Request).is_empty());
}

fn agents() -> Inspection {
    let mut inspection = inspection();
    let mut reader = InspectedAgent::new("reader");
    reader.state = Some(AgentState::Finished);
    reader.steps = vec![
        created(),
        message("Read it all", 10, 40),
        under(reply(11, "large", "I read it"), 1),
        under(
            command(
                20,
                "Peek",
                "cat x",
                vec![
                    (22, started("c", "cat x")),
                    (23, finished("c", 1, 6_000, "no such file")),
                ],
            ),
            1,
        ),
    ];
    let mut lost = InspectedAgent::new("lost");
    lost.parent = Some(0);
    lost.unread = Some("there is no log of it".to_owned());
    let start = |label: &str, agent: usize, id: &str| {
        let queued = json!({"type": "agent.queued", "id": id, "label": label,
            "spec": {"task": format!("Task of {label}"), "max_depth": 1}});
        let mut step = step(StepKind::Agent, label, vec![(9, queued)]);
        step.agent = Some(agent);
        step.under = Some(3);
        step
    };
    let started = start("reader", 0, "a1");
    let mut inner = start("lost", 1, "a2");
    inner.under = Some(1);
    reader.steps.push(inner);
    inspection.steps.push(started);
    let report = json!({"type": "agent.report", "msg_id": "m", "content": "I read it",
        "agents": [{"id": "a1"}]});
    inspection
        .steps
        .push(step(StepKind::Message, "I read it", vec![(41, report)]));
    inspection.agents = vec![reader, lost];
    inspection
}

/// An agent is one row that is gone into, and what it did counts for the session: its
/// problems in the views, its cost, and the time that only it worked.
#[test]
fn an_agent_is_gone_into_and_counts_for_the_session() {
    let book = Book::new(agents(), &prices(), None);
    let browser = book.browser();
    let opener = row_of(&browser, "Agent reader");
    let inner = row_of(&browser, "Agent lost");
    let peek = row_of(&browser, "Peek");
    assert_eq!(browser.rows[peek].within, Some(opener));
    assert_eq!(browser.rows[inner].within, Some(opener));
    assert_eq!(browser.rows[opener].within, None);
    assert_eq!(browser.rows[opener].cells[0].text, "1 problem");
    assert_eq!(browser.rows[inner].cells[0].text, "Log problem");
    assert!(texts(&browser, "Problems").contains(&"Peek".to_owned()));
    let facts: Vec<_> = browser.rows[0]
        .facts
        .iter()
        .map(|fact| &*fact.text)
        .collect();
    assert_eq!(facts[..3], ["2 messages", "2 agents", "38.0s"]);
    assert_eq!(
        browser.rows[row_of(&browser, "Read it all")]
            .title
            .as_deref(),
        Some("Its task")
    );

    says(
        &book.read(0, Sheet::Details),
        &[
            "# Who worked when",
            "reader = 30.0s",
            "Only agents working = 16.0s",
            "This session = $0.0250 for 5 requests",
            "reader = $0.0100 for 2 requests",
            "7.0s  reader: Peek",
        ],
    );
    says(
        &book.read(opener, Sheet::Details),
        &[
            "# Finished: after 30.0s, 2 requests, $0.0100",
            "# Its task\nTask of reader",
            "# Its answer\nI read it",
            "# Problems in it",
            "✗ Peek",
        ],
    );
    says(
        &book.read(inner, Sheet::Details),
        &["Problem with the log: there is no log of it"],
    );
    let report = row_of(&browser, "Agent reader answered");
    says(
        &book.read(report, Sheet::Details),
        &["I read it", "Open agent reader"],
    );
}

/// Other records of the log are rows in words, and what is behind one is the record.
#[test]
fn other_records_are_told_in_words() {
    let retry = json!({"type": "model.retry", "req_id": "r", "attempt": 1,
        "error_kind": "overloaded", "status": 529, "retry_in_ms": 1_500});
    let cases = [
        (
            retry,
            "Request failed, tried again after 1.5s: overloaded (529)",
            true,
        ),
        (
            json!({"type": "model.error", "req_id": "r", "error_kind": "server", "message": "down"}),
            "Request failed: down",
            true,
        ),
        (
            json!({"type": "model.changed", "provider": "acme", "model": "small", "api": "x"}),
            "Model changed to acme/small",
            false,
        ),
        (
            json!({"type": "model.changed", "provider": "spare", "model": "small", "api": "x",
                "reason": "backup", "from": {"provider": "acme", "model": "big"},
                "error_kind": "overloaded"}),
            "Model changed to spare/small: acme is overloaded",
            true,
        ),
        (
            json!({"type": "model.backup_skipped", "provider": "spare", "model": "small",
                "reason": "no key"}),
            "Skipped spare/small: no key",
            true,
        ),
        (
            json!({"type": "reasoning.changed", "reasoning_effort": "high"}),
            "Reasoning effort set to high",
            false,
        ),
        (
            json!({"type": "reasoning.changed"}),
            "Reasoning effort left to the provider",
            false,
        ),
        (
            json!({"type": "permission.mode_changed", "mode": "manual"}),
            "Permission mode set to manual",
            false,
        ),
        (
            json!({"type": "permission.remembered", "kind": "command", "pattern": "ls *"}),
            "Allowed from here on: ls *",
            false,
        ),
        (
            json!({"type": "permission.forgotten"}),
            "What was allowed for this session is asked again",
            false,
        ),
        (
            json!({"type": "session.warning", "code": "x", "message": "careful"}),
            "careful",
            true,
        ),
        (
            json!({"type": "session.notice", "kind": "compaction", "message": "shorter"}),
            "shorter",
            false,
        ),
        (
            json!({"type": "session.moved", "from": "/a", "to": "/b"}),
            "Moved to /b",
            false,
        ),
        (
            json!({"type": "fork.taken", "snapshot": "a", "to": "/b", "files": ["c"]}),
            "1 file was taken into /b",
            false,
        ),
        (
            json!({"type": "fork.untaken", "snapshot": "a"}),
            "The last take was reversed",
            false,
        ),
        (
            json!({"type": "session.read_only"}),
            "Read-only from here on",
            false,
        ),
        (
            json!({"type": "message.queued", "queue_id": "q", "text": "later"}),
            "Message that waits: later",
            false,
        ),
        (
            json!({"type": "plugin.error", "plugin": "x", "point": "turn_end", "message": "oops"}),
            "Plugin x failed: oops",
            true,
        ),
        (
            json!({"type": "mcp.elicitation.requested", "server": "v", "request_id": "1",
                "mode": "form", "message": "name?"}),
            "v asks: name?",
            false,
        ),
        (
            json!({"type": "mcp.elicitation.resolved", "server": "v", "request_id": "1",
                "mode": "form", "action": "accept", "source": "user"}),
            "v asked, and got: accept",
            false,
        ),
        (
            json!({"type": "agent.queued", "id": "a", "label": "reader",
                "spec": {"task": "t", "max_depth": 1}}),
            "Agent reader was given more to do",
            false,
        ),
        (
            answering("deny"),
            "Refused for an agent or a shell: why",
            true,
        ),
        (
            answering("once"),
            "Allowed for an agent or a shell: why",
            false,
        ),
        (
            json!({"type": "from.the.future", "some": "thing"}),
            "from.the.future",
            false,
        ),
    ];
    for (event, text, problem) in cases {
        let mut inspection = inspection();
        inspection.steps[9] = step(StepKind::Event, "why", vec![(31, event)]);
        let book = Book::new(inspection, &prices(), None);
        let browser = book.browser();
        assert_eq!(browser.rows[9].text, text);
        assert_eq!(browser.rows[9].views.contains(&2), problem, "{text}");
        says(&book.read(9, Sheet::Details), &["record 31"]);
    }
}

/// Servo's own requests are told by what they were for, and priced like any other.
#[test]
fn servos_own_request_has_its_cost() {
    let aside = json!({"type": "model.side_request", "req_id": "r", "purpose": "summary",
        "provider": "acme", "model": "large", "finish_reason": "stop", "latency_ms": 700,
        "usage": {"input_tokens": 1_000, "output_tokens": 0}});
    let mut inspection = inspection();
    inspection.steps[9] = step(StepKind::Event, "", vec![(31, aside)]);
    let book = Book::new(inspection, &prices(), None);
    let rows = listed(&book.browser(), "Cost & time");
    let own = rows.last().expect("a row");
    assert_eq!(own.0, "Servo's own request: summary");
    assert_eq!(own.1.join(" "), "1.0k 0 700ms $0.0020");
    says(
        &book.read(9, Sheet::Details),
        &["answered in 700ms", "Cost = $0.0020"],
    );
}

/// One of Servo's own requests shows what was sent and what came back, and one from before that
/// was kept says so.
#[test]
fn servos_own_request_shows_what_was_sent() {
    let about = |purpose: &str| {
        let aside = json!({"type": "model.side_request", "req_id": "side_1", "purpose": purpose,
            "provider": "acme", "model": "large", "finish_reason": "stop", "latency_ms": 700,
            "usage": {"input_tokens": 1_000, "output_tokens": 0}});
        let mut inspection = inspection();
        inspection.steps[9] = step(StepKind::Event, "", vec![(31, aside)]);
        inspection
    };
    let sends = |mut inspection: Inspection, sent: SentAside| {
        let read = move |_: &servo_agent_plugin_sdk::ReqId| Ok(Some(sent.clone()));
        inspection.sent = SentRequests::default().with_asides(read);
        Book::new(inspection, &prices(), None)
    };
    let title = SentAside::new(
        Some("You write titles.".to_owned()),
        "What can you do?",
        Some("What Servo can do".to_owned()),
    );
    let book = sends(about("title"), title);
    let row = &book.browser().rows[9];
    assert_eq!(
        (row.text.as_str(), row.mark.text.as_str()),
        ("Named the session", "✦")
    );
    let details = book.read(9, Sheet::Details);
    says(
        &details,
        &[
            "Servo asked a model for a short title, from your first message.\n\
             # Its answer\nWhat Servo can do\n\
             # What it was sent\nWhat can you do?\n\
             # How it was told to answer\nYou write titles.",
            "Cost = $0.0020",
        ],
    );
    assert!(!words(&details).contains("record 31"), "r shows it");
    says(&book.read(9, Sheet::Records), &["record 31"]);

    // A long one is folded, and a side question came after the conversation.
    let long = "x".repeat(3_000);
    let side = SentAside::new(None, long, Some(" ".to_owned()));
    let book = sends(about("btw"), side);
    let details = book.read(9, Sheet::Details);
    says(
        &details,
        &[
            "You asked this with /btw.",
            "It answered with no text.",
            "After the system prompt and the conversation up to here:",
        ],
    );
    let folded = |part: &PagePart| matches!(part, PagePart::Fold { open: false, .. });
    assert_eq!(details.iter().filter(|part| folded(part)).count(), 1);
    assert!(!words(&details).contains("How it was told"));

    for (purpose, name, why) in [
        (
            "btw",
            "Answered a side question",
            "Sessions from older versions",
        ),
        (
            "ask",
            "Asked another session",
            "with the command that asked",
        ),
        ("handoff", "Wrote a handoff message", "begins a new session"),
        ("goal", "Checked the goal", "whether the goal is met"),
        ("review", "Reviewed a command", "whether a command may run"),
        ("compaction", "Summarized earlier messages", "to summarize"),
        ("other", "Servo's own request: other", "for itself"),
    ] {
        let book = Book::new(about(purpose), &prices(), None);
        assert_eq!(book.browser().rows[9].text, name);
        says(&book.read(9, Sheet::Details), &[why]);
    }
    let mut broken = about("title");
    broken.sent = SentRequests::default()
        .with_asides(|_| Err(servo_agent_plugin_sdk::Error::Other("no access".to_owned())));
    let book = Book::new(broken, &prices(), None);
    says(&book.read(9, Sheet::Details), &["no access"]);
}

/// A compaction shows what each summarizer was sent, and its answer only where no summary does.
#[test]
fn a_compaction_shows_what_the_summarizer_was_sent() {
    let mut inspection = compacted();
    inspection.sent = SentRequests::default().with_asides(|_| {
        Ok(Some(SentAside::new(
            Some("Summarize".to_owned()),
            "All of it",
            Some("A summary".to_owned()),
        )))
    });
    let book = Book::new(inspection, &prices(), None);
    let names = |row: usize| -> Vec<String> {
        let parts = book.read(row, Sheet::Details).into_iter();
        parts
            .filter_map(|part| match part {
                PagePart::Fold { name, .. } => Some(name),
                _ => None,
            })
            .collect()
    };
    assert_eq!(
        names(11),
        [
            "The conversation, 1 of 2",
            "How it was told to answer, 1 of 2",
            "The conversation, 2 of 2",
            "How it was told to answer, 2 of 2",
        ]
    );
    assert_eq!(
        names(10),
        [
            "The conversation",
            "How it was told to answer",
            "Its answer"
        ]
    );
    let old = Book::new(compacted(), &prices(), None);
    let old = words(&old.read(11, Sheet::Details));
    assert_eq!(old.matches("What was sent is not here").count(), 1, "{old}");
}

fn summarized(at: u64, messages: &[&str], text: &str) -> (u64, Value) {
    let edit = json!({"type": "context.edit", "op": "summarize", "msg_ids": messages,
        "text": text});
    (at, edit)
}

fn summarizer(at: u64) -> (u64, Value) {
    let asked = json!({"type": "model.side_request", "req_id": format!("side_{at}"),
        "purpose": "compaction", "provider": "acme", "model": "large",
        "finish_reason": "stop", "latency_ms": 700,
        "usage": {"input_tokens": 1_000, "output_tokens": 0}});
    (at, asked)
}

/// The session with one compaction that failed, and one that put two summaries in place of
/// the first message and the command after it.
fn compacted() -> Inspection {
    let warned = json!({"type": "session.warning", "code": "compaction",
        "message": "compaction failed and changed nothing: no route", "hint": "retry it"});
    let mut inspection = inspection();
    let said = json!({"type": "user.message", "msg_id": "m_2", "content": []});
    inspection.steps[3] = step(StepKind::Message, "Fix the build", vec![(2, said)]);
    let failed = step(StepKind::Compaction, "", vec![summarizer(35), (36, warned)]);
    let mut done = step(
        StepKind::Compaction,
        "",
        vec![
            summarizer(37),
            summarizer(38),
            summarized(39, &["m_2"], "They want a build."),
            summarized(40, &["m_4"], "It was built."),
        ],
    );
    done.replaced_bytes = 8_000;
    inspection.steps.extend([under(failed, 8), under(done, 8)]);
    inspection.steps[3].replaced_by = Some(11);
    inspection.steps[4].replaced_by = Some(11);
    inspection
}

/// A compaction says what the model gets now, what it stood in for, and what that came to,
/// and what it replaced says so and leads to it.
#[test]
fn a_compaction_says_what_it_replaced() {
    let book = Book::new(compacted(), &prices(), None);
    let browser = book.browser();
    let all = listed(&browser, "Everything");
    let (text, cells) = &all[11];
    assert_eq!(text, "Compacted 2 steps");
    assert_eq!(cells.last().unwrap(), "~2.0k → ~7 tokens");
    says(
        &book.read(11, Sheet::Details),
        &[
            "# Summary 1 of 2\nThey want a build.",
            "# Summary 2 of 2\nIt was built.",
            "# What it replaced: no longer sent, but still here\n◆ Fix the build\n$ Build it",
            "Before = ~2.0k",
            "After = ~7",
            "Model = acme/large, 2 requests in 1.4s",
            "Cost = $0.0040",
        ],
    );
    assert!(browser.rows[3].faded && browser.rows[4].faded);
    assert!(!browser.rows[5].faded && !browser.rows[11].faded);
    says(
        &book.read(4, Sheet::Details),
        &["No longer sent to the model.\nA summary took its place at 10:00:37 ›\nmake"],
    );
    says(
        &book.read(0, Sheet::Details),
        &["Compacting = 2.1s", "Compacting = $0.0060 for 3 requests"],
    );
}

/// A compaction between two turns is work too, and the summaries it waited for at the same
/// time are counted once.
#[test]
fn a_compaction_after_a_turn_counts_as_time() {
    let book = Book::new(compacted(), &prices(), None);
    // Its turn took 4 seconds, and the summaries came after it.
    says(&book.read(8, Sheet::Details), &["# Time: 6.1s"]);
    let mut together = compacted();
    let ended = together.steps[11].records[0].at_ms;
    together.steps[11].records[1].at_ms = ended;
    let book = Book::new(together, &prices(), None);
    says(
        &book.read(8, Sheet::Details),
        &["# Time: 5.4s", "Compacting = 1.4s"],
    );
}

/// One that changed nothing says why, and is a problem.
#[test]
fn a_compaction_that_failed_says_why() {
    let book = Book::new(compacted(), &prices(), None);
    let browser = book.browser();
    let row = row_of(&browser, "Compaction");
    let bad = listed(&browser, "Problems");
    let (_, cells) = bad.iter().find(|(text, _)| text == "Compaction").unwrap();
    assert_eq!(cells.last().unwrap(), "Failed");
    says(
        &book.read(row, Sheet::Details),
        &[
            "Nothing changed. The model still gets every message.\n# Why\nno route\n",
            "Fix: retry it",
            "Model = acme/large, answered in 700ms",
        ],
    );
    let failed = |inspection| {
        let book = Book::new(inspection, &prices(), None);
        let facts = book.browser().rows[0].facts.clone();
        facts.iter().any(|fact| fact.text == "2 failed")
    };
    assert!(failed(compacted()));
    assert!(!failed(inspection()));
}

/// In a request after a compaction, a summary is not something the person said, and what
/// follows it is not new because it moved.
#[test]
fn a_request_after_a_compaction_says_what_moved() {
    let mut inspection = compacted();
    inspection.sent = SentRequests::new(|seq| {
        let mut sent = SentRequest::new(seq, "acme", "large");
        let summary = "[summary of earlier context]\nThey want a build.";
        sent.messages = ["before", summary, "old one", "old two", "Thanks"]
            .map(Message::user)
            .to_vec();
        sent.earlier = 1;
        sent.again = vec![2, 3];
        Ok(sent)
    });
    let book = Book::new(inspection, &prices(), None);
    let read = book.read(9, Sheet::Request);
    says(
        &read,
        &[
            "> 1 earlier message\n> 1 You\nbefore",
            "v 2 Summary in place of 1 step\n",
            "> 2 earlier messages\n> 3 You\nold one\n\n> 4 You\nold two",
            "v 5 You\nThanks",
        ],
    );
    let after = read.iter().find_map(|part| match part {
        PagePart::Fold { name, preview, .. } if name == "2 earlier messages" => Some(preview),
        _ => None,
    });
    assert!(after.unwrap().contains("now after the summary"));
}

/// A search reads what a row says, what a command printed, and the prompt, whatever the
/// case, and not what the page itself says about them.
#[test]
fn a_search_reads_everything_there_is() {
    let book = book();
    assert_eq!(book.find("failed"), [5]);
    assert_eq!(book.find("STAGING"), [6]);
    assert_eq!(book.find("use bash"), [1]);
    assert_eq!(book.find("too risky"), [6, 7]);
    assert_eq!(book.find("most expensive"), Vec::<usize>::new());
}

/// A problem with the log is on the page's edge and where its records are read, so the
/// missing lines are not mistaken for lines that were never written.
#[test]
fn a_log_that_could_not_be_read_says_why() {
    let mut unread = inspection();
    unread.unread = Some("line 2 of the log is not a record".to_owned());
    let book = Book::new(unread, &prices(), None);
    let facts = &book.browser().rows[0].facts;
    assert!(facts.iter().any(|fact| fact.text == "log problem"));
    for (row, sheet) in [(0, Sheet::Details), (4, Sheet::Records)] {
        says(&book.read(row, sheet), &["Problem with the log: line 2"]);
    }
}

/// The times and amounts are short enough for a column.
#[test]
fn figures_are_short() {
    use super::figures::{count, covered, money, time};
    let times = [820, 57_649, 245_000, 7_380_000].map(time);
    assert_eq!(times, ["820ms", "57.6s", "4m 05s", "2h 03m"]);
    assert_eq!(
        [999, 12_345, 1_234_567].map(count),
        ["999", "12.3k", "1.2M"]
    );
    let cents = servo_agent_plugin_sdk::COST_UNITS_PER_USD as u128 / 100;
    assert_eq!([2 * cents, 152 * cents].map(money), ["$0.0200", "$1.52"]);
    assert_eq!(covered(vec![(5, 9), (0, 3), (2, 4), (6, 7)]), 8);
}

/// `/inspect` opens the page on the session, and prints nothing.
#[tokio::test]
async fn inspect_opens_a_page_to_look_through() {
    let said = Said::new();
    Inspect { prices: prices() }
        .run("", &said, Fake::inspecting(inspection()))
        .await
        .expect("the session is inspected");
    let [shown] = said.pages().try_into().expect("one page");
    assert_eq!(shown.title, "Inspect");
    let PageContent::Browser { browser, sheets } = shown.content else {
        panic!("it is a page to look through");
    };
    assert_eq!(browser, book().browser());
    assert_eq!(sheets.find("staging"), [6]);
    assert!(said.said().is_empty(), "the conversation is left alone");
}

/// After it comes the id of a call, and the page is on the command that it ran.
#[tokio::test]
async fn inspect_opens_on_the_command_that_is_named() {
    let said = Said::new();
    let steps = vec![
        command(1, "First", "ls", vec![(3, started("one", "ls"))]),
        command(4, "Second", "pwd", vec![(6, started("two", "pwd"))]),
        reply(7, "large", "Done"),
    ];
    let mut session = inspection();
    session.steps = steps;
    session.agents.clear();
    let run = async |args| {
        Inspect { prices: prices() }
            .run(args, &said, Fake::inspecting(session.clone()))
            .await
            .expect("the session is inspected");
    };
    run(" two ").await;
    run("three").await;
    let [shown] = said.pages().try_into().expect("one page");
    let PageContent::Browser { browser, .. } = shown.content else {
        panic!("it is a page to look through");
    };
    assert_eq!(browser.start, 1);
    assert_eq!(said.said(), ["This session has no command with that id"]);
}

/// `cost` opens on what everything cost, or what one message or one agent did.
#[tokio::test]
async fn inspect_opens_on_what_something_cost() {
    let mut session = agents();
    session.agents[0].session = Some(SessionId::new("read"));
    session.agents[1].session = Some(SessionId::new("lost"));
    let said = Said::new();
    for args in ["cost", "cost m", "cost read", "cost lost", "cost else"] {
        Inspect { prices: prices() }
            .run(args, &said, Fake::inspecting(session.clone()))
            .await
            .expect("the session is inspected");
    }
    let shown: Vec<Browser> = said
        .pages()
        .into_iter()
        .map(|page| match page.content {
            PageContent::Browser { browser, .. } => browser,
            _ => panic!("it is a page to look through"),
        })
        .collect();
    let all = Book::new(session.clone(), &prices(), None).browser();
    let first = |text: &str| row_of(&all, text);
    let starts: Vec<usize> = shown.iter().map(|browser| browser.start).collect();
    let expected = [
        all.start,
        first("Fix the build"),
        first("Read it all") - 1,
        first("Agent lost"),
    ];
    assert_eq!(starts, expected);
    for browser in &shown {
        assert_eq!(browser.views[browser.view].name, "Cost & time");
    }
    assert_eq!(
        said.said(),
        ["This session has no message or agent with that id"]
    );
}

/// A session with nothing committed has nothing to look through: the person is told
/// so in the conversation and no empty page is opened over it.
#[tokio::test]
async fn inspect_says_so_when_there_is_nothing_to_look_through() {
    let said = Said::new();
    Inspect { prices: prices() }
        .run("", &said, Fake::inspecting(Inspection::default()))
        .await
        .expect("an empty session is not a failure");
    assert!(said.pages().is_empty());
    assert_eq!(said.said(), ["This session has no messages yet"]);
}

/// A session that cannot be inspected is a command that fails with the session's
/// reason, and a surface with no pages fails with its own.
#[tokio::test]
async fn inspect_fails_with_the_reason_of_whatever_cannot_do_it() {
    let inspect = Inspect { prices: prices() };
    let said = Said::new();
    let error = inspect
        .run("", &said, Fake::ready())
        .await
        .expect_err("the session cannot be inspected");
    assert!(error.to_string().contains("cannot be inspected"), "{error}");
    assert!(said.pages().is_empty());

    let bare = Said::new().without_pages();
    let error = inspect
        .run("", &bare, Fake::inspecting(inspection()))
        .await
        .expect_err("the surface has no page");
    assert!(error.to_string().contains("cannot show a page"), "{error}");
}

/// That there is nothing to look through is the answer to what was asked.
#[tokio::test]
async fn saying_that_there_are_no_messages_is_work_done() {
    let surface = Said::new();
    let session = Fake::inspecting(Inspection::default());
    assert!(
        does_its_work("inspect", "", &surface, session).await,
        "{:?}",
        surface.said()
    );
}

fn review(result: &str, answers: Value) -> Value {
    let mut review = json!({"type": "permission.reviewed", "call_id": "c", "line": "git push -f",
        "context": "commands", "result": result, "latency_ms": 400, "flag_above": 0.22,
        "answers": answers, "req_ids": ["side_1"], "wording": 1});
    if result == "flag" {
        review["reason"] = json!("it rewrites shared Git history");
    }
    review
}

fn reviewer_asked() -> Value {
    json!({"type": "model.side_request", "req_id": "side_1", "purpose": "review",
        "provider": "acme", "model": "large", "finish_reason": "stop", "latency_ms": 300,
        "usage": {"input_tokens": 1_000, "output_tokens": 0}})
}

/// A session with one command, and what became of it.
fn alone(then: Vec<(u64, Value)>) -> Book {
    let steps = vec![
        created(),
        message("Push it", 2, 9),
        under(command(3, "Push", "git push -f", then), 1),
    ];
    let mut inspection = Inspection::default();
    inspection.steps = steps;
    inspection.sent = SentRequests::new(|seq| Ok(SentRequest::new(seq, "acme", "large")))
        .with_reviews(|_| {
            Ok(SentReview::new(
                "Judge it",
                "The command: git push -f",
                vec![("harm.rewrites_history".to_owned(), "Does it?".to_owned())],
                "{\"kept\": true}",
            ))
        });
    Book::new(inspection, &prices(), None)
}

/// What the reviewer said of a command is with the command, and so is what it was sent.
#[test]
fn a_command_that_was_held_back_says_what_the_reviewer_said() {
    let answers = json!([
        {"id": "harm.publishes", "yes": false, "probability": 0.1},
        {"id": "harm.rewrites_history", "yes": true, "probability": 0.93},
        {"id": "harm.loses_work", "yes": false, "probability": 0.2},
        {"id": "asked_for", "yes": false, "probability": 0.4},
    ]);
    let book = alone(vec![
        (5, reviewer_asked()),
        (5, review("flag", answers.clone())),
        (
            6,
            json!({"type": "tool.vetoed", "call_id": "c", "plugin": "permissions",
            "reason": "Find a safer way"}),
        ),
    ]);
    let browser = book.browser();
    let row = &browser.rows[2];
    assert_eq!(row.cells[2].text, "Held back");
    let facts: Vec<_> = browser.rows[0]
        .facts
        .iter()
        .map(|fact| &fact.text)
        .collect();
    assert!(facts.contains(&&"1 held back".to_owned()), "{facts:?}");
    assert_eq!(listed(&browser, "Problems").len(), 1);
    assert_eq!(listed(&browser, "Permissions").len(), 1);
    assert!(row.sheets.contains(&Sheet::Review) && row.sheets.contains(&Sheet::ReviewBody));

    let details = book.read(2, Sheet::Details);
    says(
        &details,
        &[
            "# Held back by the reviewer, not run",
            "It rewrites shared Git history.",
            "Yes, 93% = Rewrites history",
            "No, 40% = You asked for exactly this",
            "No, up to 20% = The other 2 concerns",
            "Reviewer = answered in 400ms, counts a yes from 22%",
            "It saw = the command, your messages, facts about the project, and earlier commands",
            "# What the agent was told",
            "Find a safer way",
            "Review = 400ms, 1,000 tokens, ",
        ],
    );
    says(&book.read(0, Sheet::Details), &["Model = $", "Reviews = $"]);
    says(
        &book.read(2, Sheet::Review),
        &["Model = acme/large", "The command: git push -f", "Judge it"],
    );
    says(&book.read(2, Sheet::ReviewBody), &["{\"kept\": true}"]);

    // It came again, so the person was asked instead.
    let again = json!({"type": "permission.requested", "permission_id": "p", "call_id": "c",
        "line": "git push -f", "items": [{"kind": "command", "words": ["git"], "verdict": "ask",
            "cause": {"type": "reviewer", "reason": "it rewrites shared Git history",
                "flagged": 2, "failed": false}}]});
    let book = alone(vec![(5, again.clone()), (7, answering("once"))]);
    says(
        &book.read(2, Sheet::Details),
        &[
            "Servo asked because the agent ran the same command again after it was held back: it \
           rewrites shared Git history.",
        ],
    );
    let book = alone(vec![
        (5, reviewer_asked()),
        (5, review("flag", answers)),
        (6, again),
        (7, answering("deny")),
        (7, vetoed("c")),
    ]);
    assert_eq!(book.browser().rows[2].cells[2].text, "You said no");
    says(
        &book.read(2, Sheet::Details),
        &[
            "# Flagged by the reviewer",
            "# You were asked, and said no",
            "Servo asked because the reviewer flagged this, and 2 commands since your last \
             message.",
        ],
    );
}

/// A command nobody was asked about says why it ran, and one that was reviewed says that.
#[test]
fn a_command_that_ran_says_what_let_it() {
    let ran = |allowed: Option<Value>| {
        let mut begun = started("c", "git push -f");
        if let Some(allowed) = allowed {
            begun["allowed"] = allowed;
        }
        alone(vec![(5, begun), (6, finished("c", 0, 5, "ok"))]).read(2, Sheet::Details)
    };
    for (allowed, says_why) in [
        (
            json!({"by": "mode", "mode": "all"}),
            "without a question, because the permission mode is all.",
        ),
        (
            json!({"by": "read_only", "mode": "auto"}),
            "without a review, because it only reads",
        ),
        (
            json!({"by": "entry", "mode": "manual", "entry": "git *", "source": "/c.json"}),
            "because the entry \"git *\" in /c.json allows it.",
        ),
        (
            json!({"by": "session", "entry": "git"}),
            "because you allowed \"git\" for this session.",
        ),
        (
            json!({"by": "project_edit", "mode": "auto"}),
            "the edit can be undone.",
        ),
    ] {
        says(&ran(Some(allowed)), &["# Permission", says_why]);
    }
    says(&ran(None), &["The log does not say why it ran"]);

    let answers = json!([{"id": "harm.publishes", "yes": false, "probability": 0.1},
        {"id": "asked_for", "yes": true, "probability": 0.9}]);
    let mut begun = started("c", "git push -f");
    begun["allowed"] = json!({"by": "reviewer", "mode": "auto"});
    let book = alone(vec![
        (4, reviewer_asked()),
        (4, review("allow", answers)),
        (5, begun),
        (6, finished("c", 0, 5, "ok")),
    ]);
    let details = book.read(2, Sheet::Details);
    says(
        &details,
        &["# Reviewed, and allowed", "No, up to 10% = The one concern"],
    );
    let headings = details
        .iter()
        .filter(|part| matches!(part, PagePart::Heading { text, .. } if text == "Permission"));
    assert_eq!(headings.count(), 0, "the review says it");
}

/// The first row after the ones every session has.
const OWN: usize = 3;

/// A session of `steps`, the first of which is at [`OWN`].
fn having(steps: Vec<InspectedStep>) -> Book {
    let mut all = vec![created(), prompt(), tools()];
    all.extend(steps);
    let mut inspection = inspection();
    inspection.steps = all;
    Book::new(inspection, &prices(), None)
}

fn sent_as(typed: &str, content: Value) -> InspectedStep {
    let said = json!({"type": "user.message", "msg_id": "m", "typed": typed, "content": content});
    let whole = content.as_array().and_then(|parts| parts.last());
    let whole = whole.and_then(|part| part["text"].as_str()).expect("text");
    step(StepKind::Message, whole, vec![(2, said)])
}

/// A message shows what the person typed, and what Servo sent with it below that.
#[test]
fn a_message_shows_what_servo_added_apart() {
    let file = "<file path=\"a.py\">\none\ntwo\n</file>";
    let skill = "<skill name=\"notes\">\nWrite notes.\n</skill>";
    let cases = [
        (
            "/notes 0.14 now",
            format!("{skill}\n\nARGUMENTS: 0.14 now"),
            "+ skill",
            "Skill = notes, ~3 tokens\nWrite notes.\n",
        ),
        (
            "/notes",
            skill.to_owned(),
            "+ skill",
            "Skill = notes, ~3 tokens\nWrite notes.\n",
        ),
        (
            "read @a.py",
            format!("read @a.py\n\n{file}\n\n{file}"),
            "+ 2 files",
            "File = a.py, 2 lines, ~1 tokens\none\ntwo\n",
        ),
        (
            "hello",
            "hello\n\nIt is noon.".to_owned(),
            "+ text",
            "Text = ~2 tokens\nIt is noon.\n",
        ),
        // A hook put its own words in place of the person's.
        ("hello", "goodbye".to_owned(), "+ text", "goodbye"),
    ];
    for (typed, whole, plus, says_added) in cases {
        let image = json!({"type": "image", "media_type": "image/png", "blob": "sha256:aa",
            "name": "shot.png"});
        let book = having(vec![sent_as(
            typed,
            json!([image, {"type": "text", "text": whole}]),
        )]);
        let row = &book.browser().rows[OWN];
        assert_eq!(row.text, typed);
        assert_eq!(row.cells[0].text, plus, "{typed}");
        let read = book.read(OWN, Sheet::Details);
        let begins = format!("{typed}\n[shot.png]\n# Added by Servo: ");
        assert!(words(&read).starts_with(&begins), "{}", words(&read));
        says(&read, &[says_added]);
        assert_eq!(book.find("shot"), [OWN]);
    }
}

fn ending(at: u64, reason: &str, by: Value) -> (u64, Value) {
    let mut event = json!({"type": "turn.finished", "turn_id": "t", "reason": reason});
    if !by.is_null() {
        event["stopped_by"] = by;
    }
    (at, event)
}

fn interrupted(mut finished: Value) -> Value {
    finished["interrupted"] = json!(true);
    finished["exit_code"] = Value::Null;
    finished
}

/// A turn that ended early says who or what ended it, what was cut off, and how to go on.
#[test]
fn a_turn_that_ended_early_says_why() {
    let limit = json!({"plugin": "budgeting", "reason": "budget reached: 2 of 2 requests",
        "kind": "limit", "hint": "raise the limit"});
    let hook = json!({"plugin": "command#1", "reason": "enough"});
    let plugin = json!({"plugin": "acme", "reason": "enough"});
    let cases: [(&str, Value, &str, &str); 5] = [
        (
            "interrupted",
            Value::Null,
            "You stopped it here",
            "You interrupted it after 8.0s.\n# What was cut off\n■ Build it\n",
        ),
        (
            "stopped",
            limit,
            "A limit stopped it here",
            "Budget reached: 2 of 2 requests\n# How to go on\nRaise the limit\n\
             # What stopped it\nPlugin = budgeting\n",
        ),
        (
            "stopped",
            hook,
            "A hook stopped it here",
            "Hook = command#1",
        ),
        ("stopped", plugin, "Plugin acme stopped it here", "Enough"),
        (
            "error",
            Value::Null,
            "An error ended it here",
            "does not say",
        ),
    ];
    for (reason, by, said, details) in cases {
        let ran = interrupted(finished("c", 0, 4_000, ""));
        let book = having(vec![
            message("Go", 2, 10),
            under(
                command(
                    3,
                    "Build it",
                    "make",
                    vec![(5, started("c", "make")), (6, ran)],
                ),
                OWN,
            ),
            under(step(StepKind::End, "", vec![ending(10, reason, by)]), OWN),
        ]);
        let browser = book.browser();
        assert_eq!(texts(&browser, "Problems"), ["Build it", said]);
        let facts = &browser.rows[0].facts;
        assert_eq!(facts.last().expect("a fact").text, "1 ended early");
        says(&book.read(OWN + 2, Sheet::Details), &[details]);
        says(
            &book.read(OWN, Sheet::Details),
            &["# Ended early\n", &format!(" {said}\n")],
        );
    }
}

/// The end of a turn that was only written down when the session was opened again is not
/// something the person did, and neither is that of an agent's.
#[test]
fn a_turn_that_the_person_did_not_stop_does_not_say_they_did() {
    let end = || {
        step(
            StepKind::End,
            "",
            vec![ending(10, "interrupted", Value::Null)],
        )
    };
    let resumed = |at: u64| {
        let event = json!({"type": "session.resumed", "recovered_events": 9,
            "dropped_bytes": 0, "servo_version": "1.2.3", "system_prompt_sha256": "aa",
            "system_prompt_blob": "sha256:aa"});
        step(StepKind::Event, "", vec![(at, event)])
    };
    let said = |after| {
        let steps = vec![message("Go", 2, 10), under(end(), OWN), resumed(after)];
        having(steps).browser().rows[OWN + 1].text.clone()
    };
    assert_eq!(said(10), "Servo was closed here");
    assert_eq!(said(60), "You stopped it here");
    let mut inspection = agents();
    inspection.agents[0].steps.push(end());
    let book = Book::new(inspection, &prices(), None);
    row_of(&book.browser(), "It was stopped here");
}

/// A request that failed for good says what the provider said, and each try.
#[test]
fn a_turn_that_a_request_failed_for_lists_the_tries() {
    let warned = || {
        json!({"type": "session.warning", "code": "turn.failed", "message": "the turn broke",
            "hint": "try later"})
    };
    let retry = json!({"type": "model.retry", "req_id": "r", "attempt": 1,
        "error_kind": "overloaded", "status": 529, "retry_in_ms": 1_500});
    let error = json!({"type": "model.error", "req_id": "r", "error_kind": "overloaded",
        "status": 529, "message": "the provider is busy"});
    let end = step(
        StepKind::End,
        "",
        vec![
            (3, retry),
            (5, error),
            ending(6, "error", Value::Null),
            (7, warned()),
        ],
    );
    let book = having(vec![message("Go", 2, 6), under(end, OWN)]);
    assert_eq!(
        book.browser().rows[OWN + 1].text,
        "A failed request ended it here"
    );
    says(
        &book.read(OWN + 1, Sheet::Details),
        &[
            "The provider is busy\n# How to go on\nTry later\n# Tries\n",
            "Try 1 = overloaded (529), tried again after 1.5s\n",
            "Try 2 = overloaded (529), and gave up\n",
        ],
    );
    let other = step(
        StepKind::End,
        "",
        vec![ending(6, "error", Value::Null), (7, warned())],
    );
    let book = having(vec![message("Go", 2, 6), under(other, OWN)]);
    says(
        &book.read(OWN + 1, Sheet::Details),
        &["The turn broke\n# How to go on\nTry later\n"],
    );
}

fn hooked(point: &str, name: &str, outcome: &str, reason: Option<&str>) -> Value {
    let mut event = json!({"type": "hook.completed", "event": point, "handler": name,
        "outcome": outcome, "duration_ms": 12});
    if let Some(reason) = reason {
        event["reason"] = json!(reason);
    }
    event
}

/// A command that a hook refused says so, apart from one that a plugin blocked, and each hook
/// that ran is on the command.
#[test]
fn a_command_says_what_the_hooks_did() {
    let vetoed = json!({"type": "tool.vetoed", "call_id": "c", "plugin": "command#0",
        "reason": "it is generated"});
    let refused = command(
        3,
        "Write it",
        "sed",
        vec![
            (
                5,
                hooked(
                    "tool_before",
                    "command#0",
                    "denied",
                    Some("it is generated"),
                ),
            ),
            (6, vetoed),
        ],
    );
    let ran = command(
        7,
        "Read it",
        "cat a",
        vec![
            (9, hooked("tool_before", "command#0", "continued", None)),
            (10, started("c", "cat a")),
            (
                11,
                hooked("tool_after", "http#1", "error", Some("no answer")),
            ),
            (12, finished("c", 0, 5, "a")),
        ],
    );
    let book = having(vec![
        message("Go", 2, 12),
        under(refused, OWN),
        under(ran, OWN),
    ]);
    let browser = book.browser();
    let rows = listed(&browser, "Everything");
    assert_eq!(rows[OWN + 1].1, ["Hook said no"]);
    assert!(
        browser.rows[0]
            .facts
            .iter()
            .any(|fact| fact.text == "1 refused")
    );
    let read = book.read(OWN + 1, Sheet::Details);
    says(
        &read,
        &[
            "# A hook said no\nHook = command#0, before the command, 12ms\n\
           # What the agent was told\nit is generated\n",
        ],
    );
    assert!(!words(&read).contains("# Hooks"));
    says(
        &book.read(OWN + 2, Sheet::Details),
        &["# Hooks: 2 ran\nBefore = command#0, 12ms\nAfter = http#1, 12ms, error: no answer\n"],
    );
}

/// A host that the sandbox blocked is on the command that asked for it, once for each host,
/// and a problem even when the command went on.
#[test]
fn a_command_says_which_hosts_were_blocked() {
    let denied = |host: &str| {
        json!({"type": "plugin.event", "plugin": "sandbox", "kind": "network.denied",
            "data": {"command_id": "c", "host": host, "port": 443,
                "reason": "not on allowlist"}})
    };
    let fetch = command(
        3,
        "Fetch it",
        "curl a.test || true",
        vec![
            (5, started("c", "curl a.test || true")),
            (6, denied("a.test")),
            (7, denied("a.test")),
            (8, denied("b.test")),
            (9, finished("c", 0, 5, "")),
        ],
    );
    let book = having(vec![message("Go", 2, 12), under(fetch, OWN)]);
    let bad = listed(&book.browser(), "Problems");
    assert_eq!(bad[0].1, ["2 hosts blocked", "5ms", "✓"]);
    says(
        &book.read(OWN + 1, Sheet::Details),
        &["# Blocked by the sandbox\nHost = a.test, port 443\n\
           Why = It is not on the allowlist\nHost = b.test, port 443\n\
           Why = It is not on the allowlist\nTo let commands reach a host,"],
    );
}

/// A script lists the Servo commands it called and how each ended. A command that is one
/// itself does not list itself.
#[test]
fn a_script_says_what_it_called() {
    let called = |id: &str, words: &[&str]| {
        json!({"type": "command.invoked", "call_id": "c", "invocation_id": id,
            "name": words[0], "argv": words[1..]})
    };
    let ended = |id: &str, code: i32| {
        json!({"type": "command.finished", "invocation_id": id, "exit_code": code,
            "duration_ms": 40})
    };
    let line = "linear get A; linear get B\nagent start \"look around\"";
    let script = command(
        3,
        "Ask around",
        line,
        vec![
            (5, started("c", line)),
            (6, called("i1", &["linear", "get", "A"])),
            (7, ended("i1", 0)),
            (8, called("i2", &["linear", "get", "B"])),
            (9, ended("i2", 1)),
            (10, called("i3", &["agent", "start", "look around"])),
            (11, finished("c", 0, 5, "")),
        ],
    );
    let alone = command(
        12,
        "Ask once",
        "linear get A",
        vec![
            (14, started("c", "linear get A")),
            (15, called("i4", &["linear", "get", "A"])),
            (16, ended("i4", 0)),
            (17, finished("c", 0, 5, "")),
        ],
    );
    let book = having(vec![
        message("Go", 2, 20),
        under(script, OWN),
        under(alone, OWN),
    ]);
    let rows = listed(&book.browser(), "Everything");
    assert_eq!(rows[OWN + 1].1, ["3 calls", "5ms", "✓"]);
    assert_eq!(rows[OWN + 2].1, ["5ms", "✓"]);
    says(
        &book.read(OWN + 1, Sheet::Details),
        &[
            "# What it called: 3 Servo commands, 1 failed\n✓ linear get A  40ms\n\
           ✗ linear get B  exit 1, 40ms\n$ agent start 'look around'  no result\n",
        ],
    );
    assert!(!words(&book.read(OWN + 2, Sheet::Details)).contains("called"));
}

/// What the tries that were cut off used is in the figures of what came of them, and is
/// said to be an estimate.
#[test]
fn a_reply_after_a_try_that_was_cut_off_has_the_cost_of_both() {
    let cut = |req_id: &str, purpose: Option<&str>| {
        let mut cut = json!({"type": "model.unfinished", "req_id": req_id, "provider": "acme",
            "model": "large", "usage": {"input_tokens": 1_000, "output_tokens": 0}});
        if let Some(purpose) = purpose {
            cut["purpose"] = json!(purpose);
        }
        cut
    };
    let interrupted = {
        let mut blocks = response(json!([{"type": "text", "text": "ha"}]), 100);
        blocks["usage"] = json!({"input_tokens": 0, "output_tokens": 0});
        blocks
    };
    let half = step(
        StepKind::Reply,
        "ha",
        vec![(3, request("large")), (4, cut("r", None)), (5, interrupted)],
    );
    let title = step(StepKind::Event, "", vec![(6, cut("side_1", Some("title")))]);
    let steps = [message("Go", 2, 20), under(half, OWN), under(title, OWN)];
    let book = having(steps.into());
    says(
        &book.read(OWN + 1, Sheet::Details),
        &[
            "$0.0020",
            "1 request was cut off, and its part of these figures is an estimate",
        ],
    );
    let rows = listed(&book.browser(), "Everything");
    assert_eq!(rows[OWN + 2].0, "Named the session, cut off");
    says(&book.read(OWN + 2, Sheet::Details), &["$0.0020"]);
}

/// Messages that were dropped, and thinking that the provider refused, are said in one step
/// that leads to what is not sent any more, and back.
#[test]
fn what_was_dropped_says_so() {
    let asked = json!({"type": "command.invoked", "call_id": "c", "invocation_id": "i",
        "name": "context", "argv": ["drop", "m"]});
    let edit = json!({"type": "context.edit", "op": "drop", "msg_ids": ["m"]});
    let retry = json!({"type": "model.retry", "req_id": "r", "attempt": 1,
        "error_kind": "http_status", "status": 400, "retry_in_ms": 0, "message": "bad signature"});
    let refused = json!({"type": "thinking.dropped", "req_id": "r", "through": "m"});
    let mut thought = step(StepKind::Thinking, "Hm", vec![]);
    let mut ran = command(
        3,
        "Look",
        "ls",
        vec![(5, started("c", "ls")), (6, finished("c", 0, 5, ""))],
    );
    thought.replaced_by = Some(OWN + 5);
    ran.replaced_by = Some(OWN + 4);
    let drop = command(
        7,
        "Drop it",
        "context drop m",
        vec![
            (9, started("c", "context drop m")),
            (10, asked),
            (12, finished("c", 0, 5, "")),
        ],
    );
    let mut dropped = step(StepKind::Event, "", vec![(11, edit)]);
    dropped.replaced_bytes = 400;
    let refusal = step(StepKind::Event, "", vec![(13, retry), (14, refused)]);
    let mut steps = vec![message("Go", 2, 20)];
    steps.extend([thought, ran, drop, dropped, refusal].map(|step| under(step, OWN)));
    let book = having(steps);
    let browser = book.browser();
    let rows = listed(&browser, "Everything");
    assert_eq!(rows[OWN + 4].0, "Dropped 1 step");
    assert_eq!(rows[OWN + 4].1, ["~100 fewer tokens"]);
    assert_eq!(rows[OWN + 5].0, "Thinking before this is no longer sent");
    assert_eq!(rows[OWN + 5].1, ["1 step"]);
    assert_eq!(texts(&browser, "Problems"), Vec::<String>::new());
    says(
        &book.read(OWN + 4, Sheet::Details),
        &["still here\n$ Look\n# Asked for by\n$ Drop it\n"],
    );
    says(
        &book.read(OWN + 5, Sheet::Details),
        &["still here\n◌ Hm\n# What the provider said\nError = http status (400)\nbad signature"],
    );
    says(
        &book.read(OWN + 2, Sheet::Details),
        &["No longer sent to the model.\nIt was dropped at 10:00:11 ›\nls"],
    );
    says(
        &book.read(OWN + 1, Sheet::Details),
        &["The provider refused it at 10:00:13 ›\nHm"],
    );
}

/// What a hook had the model read is titled by the hook, and shows only its words.
#[test]
fn a_hooks_text_names_the_hook() {
    let mut inspection = inspection();
    for (at, event, words) in [
        (41, "user_message", "Use staging"),
        (42, "pre_turn_end", "Run the tests"),
    ] {
        let told = json!({"type": "hook.context", "msg_id": "m", "event": event,
            "handler": "command#0", "name": "h.sh", "content": words});
        let step = step(StepKind::Message, words, vec![(at, told)]);
        inspection.steps.push(step);
    }
    let book = Book::new(inspection, &prices(), None);
    let browser = book.browser();
    for (words, title) in [
        ("Use staging", "Hook h.sh told the agent"),
        ("Run the tests", "Hook h.sh kept the turn going"),
    ] {
        let row = &browser.rows[row_of(&browser, words)];
        assert_eq!(row.title.as_deref(), Some(title));
    }
}

#[test]
fn a_change_of_folder_names_the_new_one_and_calls_nothing_removed() {
    use servo_agent_plugin_sdk::protocol::PromptPart;
    let part = |kind: &str, name: &str, hash: Option<&str>| {
        PromptPart::new("b", Some(kind.to_owned()), name, hash.map(str::to_owned))
    };
    let parts = [
        part(PromptPart::FOLDER, "/trees/otter", Some("1")),
        part("skill", "deploy", None),
        part(PromptPart::FOLDER, "/repo", None),
    ];
    assert_eq!(
        super::words::changed(&parts),
        "now works in /trees/otter, deploy (removed)"
    );
}

/// A handoff is named at both of its ends, by what the other session is called.
#[test]
fn the_whole_session_names_the_other_end_of_a_handoff() {
    let meta = |id: &str, title: Option<&str>, at: &str, from: Option<&str>| {
        SessionMeta::new(
            SessionId::new(id),
            "/work".to_owned(),
            title.map(str::to_owned),
            at.to_owned(),
            at.to_owned(),
            "m".to_owned(),
            "p".to_owned(),
            "a".to_owned(),
            None,
            0,
            None,
            SessionStatus::Idle,
            "1".to_owned(),
        )
        .with_handed_off_from(from.map(SessionId::new))
    };
    let all = [
        meta("fourth", None, "4", Some("second")),
        meta("third", Some("The refund page"), "3", Some("second")),
        meta("second", Some("Refunds"), "2", Some("first")),
        meta("first", Some("The shop"), "1", None),
    ];
    let of = |id: &str| Handoffs::of(&SessionId::new(id), &all);
    assert_eq!(of("second").from.as_deref(), Some("The shop"));
    assert_eq!(of("second").to, ["The refund page", "fourth"]);
    assert_eq!(of("gone"), Handoffs::default());

    let mut inspection = inspection();
    let created = inspection
        .steps
        .iter_mut()
        .flat_map(|step| &mut step.events);
    for event in created {
        if let EventPayload::SessionCreated {
            handed_off_from, ..
        } = &mut Arc::make_mut(event).payload
        {
            *handed_off_from = Some(SessionId::new("first"));
        }
    }
    let book = Book::new(inspection.clone(), &prices(), None).with_handoffs(of("second"));
    says(
        &book.read(0, Sheet::Details),
        &[
            "Handed off from = The shop",
            "Handed off to = The refund page",
            "Handed off to = fourth",
        ],
    );
    let deleted = Book::new(inspection, &prices(), None);
    says(
        &deleted.read(0, Sheet::Details),
        &["Handed off from = first"],
    );
}

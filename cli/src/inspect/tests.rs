use super::*;
use servo_agent_core::{PluginSet, PluginSettings, render};
use servo_agent_plugin_sdk::{
    AssistantBlock, BlobRef, CallId, DefaultTimeout, FinishReason, MsgId, PromptEnv, ReqId,
    SessionId, Sha256Hex, ToolCall, TurnId, Usage, bash_tool_schema,
};

use crate::plugins;

/// What a pipe gets: no colour.
fn plain() -> Ink {
    Ink::new(&servo_agent_plugin_sdk::palette::Theme::dark(), false)
}

/// The plugins a build with no optional ones has, which is what `inspect` runs.
fn plugins() -> PluginSet {
    crate::blocking::block_on(PluginSet::load(
        &plugins::builtins(),
        &PluginSettings::default(),
        plugins::REQUIRED,
        "servo",
    ))
    .expect("the built-in plugins load with no settings")
}

fn sample() -> (Prompt, Vec<ToolDefinition>, Vec<IndexEntry>) {
    let plugins = plugins();
    let env = PromptEnv::new("macos", "aarch64", "/repo");
    let commands = plugins.index();
    let prompt = crate::blocking::block_on(render(&env, plugins.contributions(), &commands, 2000));
    (
        prompt,
        vec![bash_tool_schema(DefaultTimeout::default())],
        commands,
    )
}

#[test]
fn the_json_report_carries_the_budget_numbers_the_check_reads() {
    let (prompt, tools, commands) = sample();
    let report = report(&prompt, &tools, &commands);
    assert_eq!(report["schema_version"], 1);
    assert_eq!(
        report["system_prompt_warn_limit"],
        prompt.system_prompt_warn_limit()
    );
    assert_eq!(report["base_budget_tokens"], BASE_PROMPT_MAX_TOKENS);
    assert_eq!(report["base_tokens"], prompt.base_tokens());
    assert_eq!(report["total_tokens"], prompt.total_tokens());
    assert_eq!(report["over_system_prompt_warn_limit"], false);
    assert_eq!(report["contributions"][0]["id"], "core.base");
    assert_eq!(report["tools"][0]["name"], "bash");
    assert_eq!(report["prompt"], prompt.text());
    assert_eq!(report["tool_schema"][0]["function"]["name"], "bash");
}

#[test]
fn the_human_report_prints_the_prompt_then_its_sizes() {
    let (prompt, tools, _) = sample();
    let text = human(&prompt, &tools, 80, &plain());
    assert!(text.contains("You are servo"), "{text}");
    assert!(text.contains("tools:"));
    assert!(text.contains("bash"));
    assert!(text.contains("contributions:"));
    assert!(text.contains("prompt total:"));
}

/// The prompt holds text from files and the environment, which is not to
/// reorder the terminal it is read on.
#[test]
fn the_human_report_spells_bidi_controls_in_the_prompt() {
    let plugins = plugins();
    let env = PromptEnv::new("macos", "aarch64", "/re\u{202e}po");
    let commands = plugins.index();
    let prompt = crate::blocking::block_on(render(&env, plugins.contributions(), &commands, 2000));

    let text = human(
        &prompt,
        &[bash_tool_schema(DefaultTimeout::default())],
        80,
        &plain(),
    );

    assert!(!text.contains('\u{202e}'), "{text}");
    assert!(text.contains(r"/re\u{202e}po"), "{text}");
}

/// A replay the way the core hands one back: the recorded fingerprint and the
/// recomputed one agree, which is the only shape a body reaches stdout in.
fn replayed(body: &str, recorded: &str) -> Replay {
    let hash = Sha256Hex::new("a".repeat(64));
    Replay {
        seq: 4,
        turn_id: TurnId::from("turn_1"),
        req_id: ReqId::from("req_3"),
        attempt: 1,
        provider: "mock".to_owned(),
        api: "chat_completions".to_owned(),
        encoder_version: 3,
        model: "scenario".to_owned(),
        messages: 2,
        system_prompt_sha256: Sha256Hex::new("b".repeat(64)),
        recorded_sha256: Sha256Hex::new(recorded.to_owned()),
        recorded_len: body.len() as u64,
        recomputed_sha256: hash.clone(),
        recomputed_len: body.len() as u64,
        body: body.as_bytes().to_vec(),
    }
}

#[test]
fn the_request_report_prints_the_body_then_the_hashes_it_verified() {
    let body = r#"{"model":"scenario","stream":true}"#;
    let hash = "a".repeat(64);
    let report = human_request(&replayed(body, &hash));
    let (printed, accounting) = report
        .split_once("\n\nrequest:")
        .expect("the body is followed by its accounting");
    // The bytes come out verbatim: nothing reformats what was hashed.
    assert_eq!(printed, body);
    assert!(accounting.contains("seq 4"), "{accounting}");
    assert!(accounting.contains("turn_1"), "{accounting}");
    assert!(accounting.contains("req_3"), "{accounting}");
    assert!(accounting.contains("provider mock"), "{accounting}");
    assert!(
        accounting.contains("api chat_completions v3"),
        "{accounting}"
    );
    assert!(accounting.contains("messages:  2"), "{accounting}");
    assert!(
        accounting.contains(&format!("sha256:{hash}")),
        "{accounting}"
    );
    assert!(
        accounting.contains(&format!("{} B", body.len())),
        "{accounting}"
    );
    assert!(
        accounting.contains("the replayed bytes match the record"),
        "{accounting}"
    );
    assert!(
        !accounting.contains("do NOT match"),
        "a verified replay does not hedge: {accounting}"
    );
}

/// A replay whose fingerprints disagree is never what the command prints, but
/// the report says which one it is rather than leaving the reader to compare
/// two sixty-four character strings.
#[test]
fn a_report_whose_hashes_disagree_says_it_did_not_verify() {
    let body = r#"{"model":"scenario"}"#;
    let report = human_request(&replayed(body, &"c".repeat(64)));
    assert!(report.contains(&format!("recorded:  sha256:{}", "c".repeat(64))));
    assert!(report.contains(&format!("replayed:  sha256:{}", "a".repeat(64))));
    assert!(report.contains("do NOT match"), "{report}");
}

/// The body is printed exactly as it was encoded, with a newline only when it
/// would otherwise run into the accounting below it.
#[test]
fn the_body_is_printed_verbatim_even_when_it_ends_in_a_newline() {
    let hash = "a".repeat(64);
    let bare = human_request(&replayed(r#"{"a":1}"#, &hash));
    assert!(bare.starts_with("{\"a\":1}\n\nrequest:"));
    let ended = human_request(&replayed("{\"a\":1}\n", &hash));
    assert!(ended.starts_with("{\"a\":1}\n\nrequest:"), "{ended}");
    assert!(!ended.starts_with("{\"a\":1}\n\n\nrequest:"), "{ended}");
}

/// Everything after the body is a value the record holds, and a record is a
/// file a person or an endpoint can put anything in: a model id with a newline
/// would forge a report line and an ESC would be the terminal's to obey. The
/// body, being the verified bytes, is the one thing left verbatim.
#[test]
fn metadata_out_of_the_record_is_escaped_and_the_body_is_not() {
    let body = r#"{"model":"scenario","stream":true}"#;
    let hash = "a".repeat(64);
    let mut replay = replayed(body, &hash);
    replay.provider = "mock\nverified:  forged".to_owned();
    replay.model = "scenario\u{1b}[2J".to_owned();
    replay.api = "chat_completions\u{7f}".to_owned();
    replay.turn_id = TurnId::from("turn_1\r");
    replay.req_id = ReqId::from("req_3\u{9b}");

    let report = human_request(&replay);
    let (printed, accounting) = report
        .split_once("\n\nrequest:")
        .expect("the body is followed by its accounting");
    assert_eq!(printed, body, "the verified body stays verbatim");
    // The report's own line breaks are the only control characters left: a
    // value out of the record cannot add one or act on the terminal.
    for line in accounting.lines() {
        assert!(
            !line.chars().any(char::is_control),
            "no control character reaches the terminal: {line:?}"
        );
    }
    assert!(
        accounting.contains(r"mock\u{a}verified:  forged"),
        "a newline in a provider is spelled, not obeyed: {accounting}"
    );
    assert!(
        accounting.contains(r"scenario\u{1b}[2J"),
        "an escape in a model id is spelled: {accounting}"
    );
    assert!(
        accounting.contains(r"chat_completions\u{7f}"),
        "{accounting}"
    );
    assert!(accounting.contains(r"turn_1\u{d}"), "{accounting}");
    assert!(accounting.contains(r"req_3\u{9b}"), "{accounting}");
    // The report's own lines are the only lines: a forged one cannot be built.
    let lines: Vec<&str> = accounting.trim_start_matches('\n').lines().collect();
    assert_eq!(lines.len(), 6, "{lines:?}");
}

/// A refusal names values out of the record too, so its two lines are escaped
/// the same way rather than printing a blob reference or an `api` raw.
#[test]
fn a_refusal_names_the_record_inside_escaped_lines() {
    let store = SessionStore::at(std::env::temp_dir().join("servo-inspect-test-store"));
    // A session id carrying an escape and a newline: the refusal quotes it
    // back, so the quote has to be spelled rather than obeyed.
    let id = SessionId::from("sess\u{1b}[31m\nforged");
    let refused = replay_of(&store, &id, 1).expect_err("there is no event 1 to replay");
    let message = refused.message();
    assert!(
        !message.chars().any(char::is_control),
        "the refusal does not carry a control character: {message:?}"
    );
    assert!(message.contains(r"\u{1b}"), "{message}");
    assert!(message.contains(r"\u{a}"), "{message}");
    assert!(
        message.ends_with("(servo session ls --json and the session's log name its events)"),
        "{message}"
    );
}

/// A refused replay is a usage error with the two-line shape: what failed, and
/// what to do about it — the store's own fix when the store was the refusal.
#[test]
fn a_refused_replay_becomes_a_two_line_failure() {
    let store = SessionStore::at(std::env::temp_dir().join("servo-inspect-test-store"));
    let invalid = replay_of(&store, &SessionId::from("../elsewhere"), 1)
        .expect_err("an id that is not a name is refused");
    assert!(
        invalid
            .message()
            .ends_with("is not a session id (session ids come from servo session ls)"),
        "{}",
        invalid.message()
    );

    let missing =
        replay_of(&store, &SessionId::from("01ABC"), 7).expect_err("no log holds an event 7");
    assert!(
        missing.message().contains("has no event 7"),
        "{}",
        missing.message()
    );
    assert!(
        missing
            .message()
            .ends_with("(servo session ls --json and the session's log name its events)"),
        "{}",
        missing.message()
    );
}

#[test]
fn a_command_index_shows_up_as_its_own_contribution() {
    let plugins = plugins();
    let env = PromptEnv::new("linux", "x86_64", "/repo");
    let entries = [IndexEntry::new("job", "Background jobs")];
    let prompt = crate::blocking::block_on(render(&env, plugins.contributions(), &entries, 2000));
    let text = human(&prompt, &[], 80, &plain());
    assert!(text.contains("job"), "{text}");
    let report = report(&prompt, &[], &entries);
    let ids: Vec<&str> = report["contributions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|size| size["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids.first(), Some(&"core.base"), "{ids:?}");
    assert_eq!(ids[1..], ["core.index", "core.environment"], "{ids:?}");
    assert_eq!(report["commands"][0]["name"], "job");
    assert_eq!(report["commands"][0]["summary"], "Background jobs");
}

fn stored_reply() -> StoredReply {
    let call = ToolCall::new(
        CallId::from("call_1"),
        "bash".to_owned(),
        "{\"command\":\"ls\"}".to_owned(),
    );
    StoredReply {
        seq: 12,
        req_id: ReqId::from("req_1"),
        msg_id: MsgId::from("msg_1"),
        blocks: vec![
            AssistantBlock::reasoning("check first", None),
            AssistantBlock::text("all done"),
            AssistantBlock::tool_call(call.clone()),
        ],
        text: "all done".to_owned(),
        reasoning: Some("check first".to_owned()),
        thought_ms: Some(40),
        tool_calls: vec![call],
        finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
        usage: Usage::new(20, 5, Some(4), Some(6)).with_reasoning_tokens(Some(3)),
        latency_ms: 90,
        interrupted: false,
        blob: BlobRef::new("sha256:abc"),
        blob_len: 123,
    }
}

#[test]
fn the_response_json_report_states_fidelity_and_verified_blob() {
    let report = response_report("01ABC", &stored_reply());
    assert_eq!(report["session"], "01ABC");
    assert_eq!(report["seq"], 12);
    assert_eq!(report["req_id"], "req_1");
    assert_eq!(report["msg_id"], "msg_1");
    assert_eq!(report["fidelity"], "parsed_reply");
    assert_eq!(report["raw_wire_bytes"], false);
    assert_eq!(report["blob"]["ref"], "sha256:abc");
    assert_eq!(report["blob"]["bytes"], 123);
    assert_eq!(report["blob"]["verified"], true);
    assert_eq!(report["response"]["blocks"][0]["type"], "reasoning");
    assert_eq!(report["response"]["blocks"][0]["text"], "check first");
    assert_eq!(report["response"]["blocks"][1]["type"], "text");
    assert_eq!(report["response"]["blocks"][1]["text"], "all done");
    assert_eq!(report["response"]["blocks"][2]["type"], "tool_call");
    assert_eq!(report["response"]["blocks"][2]["call_id"], "call_1");
    assert_eq!(report["response"]["text"], "all done");
    assert_eq!(report["response"]["reasoning"], "check first");
    assert_eq!(report["response"]["thought_ms"], 40);
    assert_eq!(report["response"]["tool_calls"][0]["call_id"], "call_1");
    assert_eq!(report["response"]["tool_calls"][0]["name"], "bash");
    assert_eq!(
        report["response"]["tool_calls"][0]["arguments_raw"],
        "{\"command\":\"ls\"}"
    );
    assert_eq!(report["response"]["finish_reason"], "tool_calls");
    assert_eq!(report["response"]["usage"]["input_tokens"], 20);
    assert_eq!(report["response"]["usage"]["output_tokens"], 5);
    assert_eq!(report["response"]["usage"]["cached_tokens"], 4);
    assert_eq!(report["response"]["usage"]["cache_write_tokens"], 6);
    assert_eq!(report["response"]["usage"]["reasoning_tokens"], 3);
    assert_eq!(report["response"]["latency_ms"], 90);
    assert_eq!(report["response"]["interrupted"], false);
}

#[test]
fn the_human_response_prints_content_then_accounting() {
    let text = human_response(&stored_reply());
    assert!(text.starts_with("all done\n"), "{text}");
    assert!(text.contains("reasoning:\ncheck first\n"), "{text}");
    assert!(
        text.contains("call_1  bash  {\"command\":\"ls\"}"),
        "{text}"
    );
    assert!(
        text.contains("fidelity:  parsed reply (provider wire bytes are not stored)"),
        "{text}"
    );
    assert!(text.contains("sha256:abc  123 B  verified"), "{text}");
    assert!(
        text.contains("finish:    tool_calls (not interrupted)"),
        "{text}"
    );
    assert!(text.contains("latency 90 ms  thought 40 ms"), "{text}");
    assert!(
        text.contains("input 20  output 5  reasoning 3  cached 4  cache written 6"),
        "{text}"
    );
}

#[test]
fn the_human_response_marks_absent_optional_fields() {
    let mut reply = stored_reply();
    reply.reasoning = None;
    reply.thought_ms = None;
    reply.tool_calls.clear();
    reply.usage.cached_tokens = None;
    reply.usage.cache_write_tokens = None;
    reply.usage.reasoning_tokens = None;
    reply.interrupted = true;
    let text = human_response(&reply);
    assert!(!text.contains("reasoning:"), "{text}");
    assert!(!text.contains("tool calls:"), "{text}");
    assert!(
        text.contains("finish:    tool_calls (interrupted)"),
        "{text}"
    );
    assert!(text.contains("thought -"), "{text}");
    assert!(
        text.contains("output 5  reasoning -  cached -  cache written -"),
        "{text}"
    );
}

/// A provider that reports no cache or reasoning counts leaves the JSON field
/// null rather than zero: a missing report and a miss are different things to
/// a reader.
#[test]
fn an_unreported_count_is_null_in_the_json_report_and_zero_stays_zero() {
    let mut reply = stored_reply();
    reply.usage.cached_tokens = None;
    reply.usage.cache_write_tokens = Some(0);
    reply.usage.reasoning_tokens = None;
    let report = response_report("01ABC", &reply);
    assert_eq!(
        report["response"]["usage"]["reasoning_tokens"],
        serde_json::Value::Null
    );
    assert_eq!(
        report["response"]["usage"]["cached_tokens"],
        serde_json::Value::Null
    );
    assert_eq!(report["response"]["usage"]["cache_write_tokens"], 0);
    assert_eq!(
        report["response"]["usage"]["reasoning_tokens"],
        serde_json::Value::Null
    );
    reply.usage.reasoning_tokens = Some(0);
    let report = response_report("01ABC", &reply);
    assert_eq!(report["response"]["usage"]["reasoning_tokens"], 0);
}

/// A stored reply is data a provider wrote, so its lines are escaped: text
/// and reasoning keep their line breaks but nothing else acts on the
/// terminal, and no record field can forge an accounting line.
#[test]
fn the_human_response_escapes_controls_and_keeps_line_breaks() {
    let mut reply = stored_reply();
    reply.text = "first\nsecond\u{1b}[2J\rspoof".to_owned();
    reply.reasoning = Some("think\n\u{9b}31m".to_owned());
    reply.req_id = ReqId::from("req_1\nforged:  yes");
    reply.msg_id = MsgId::from("msg_1\t");
    reply.blob = BlobRef::new("sha256:abc\nforged");
    reply.finish_reason = FinishReason::new("tool_calls\u{7f}");
    reply.tool_calls = vec![ToolCall::new(
        CallId::from("call_1\nforged"),
        "bash\u{1b}".to_owned(),
        "{\"command\":\"ls\"}\nforged".to_owned(),
    )];

    let text = human_response(&reply);
    assert!(text.starts_with("first\nsecond\\u{1b}[2J\\u{d}spoof\n"));
    assert!(text.contains("\nreasoning:\nthink\n\\u{9b}31m\n"), "{text}");
    assert!(
        text.contains("  call_1\\u{a}forged  bash\\u{1b}  {\"command\":\"ls\"}\\u{a}forged\n"),
        "{text}"
    );
    assert!(
        text.contains("response:  seq 12 (req req_1\\u{a}forged:  yes, msg msg_1\\u{9})"),
        "{text}"
    );
    assert!(
        text.contains("blob:      sha256:abc\\u{a}forged  123 B  verified"),
        "{text}"
    );
    assert!(
        text.contains("finish:    tool_calls\\u{7f} (not interrupted)"),
        "{text}"
    );
    // The report's own line breaks are the only ones; content kept its own.
    let forged_lines: Vec<&str> = text
        .lines()
        .filter(|line| line.starts_with("forged"))
        .collect();
    assert!(forged_lines.is_empty(), "{forged_lines:?}");

    // The same reply through `--json` stays lossless.
    let report = response_report("01ABC", &reply);
    assert_eq!(report["response"]["text"], "first\nsecond\u{1b}[2J\rspoof");
    assert_eq!(report["response"]["reasoning"], "think\n\u{9b}31m");
    assert_eq!(report["response"]["tool_calls"][0]["name"], "bash\u{1b}");
    assert_eq!(report["blob"]["ref"], "sha256:abc\nforged");
}

/// A refusal quotes values out of the record, so both its lines are escaped
/// just like a refused replay's.
#[test]
fn a_response_refusal_escapes_the_record_value_it_quotes() {
    let refused = response_fail(ResponseError::InvalidBlobRef {
        seq: 3,
        blob: BlobRef::new("sha256:bad\u{1b}[2J\nforged"),
    });
    let message = refused.message();
    assert!(
        !message.chars().any(char::is_control),
        "the refusal does not carry a control character: {message:?}"
    );
    assert!(
        message.contains(r"sha256:bad\u{1b}[2J\u{a}forged"),
        "{message}"
    );
    assert!(
        message.ends_with(
            "(the record cites a malformed blob reference, so its reply cannot be verified)"
        ),
        "{message}"
    );
}

#[test]
fn the_human_report_names_each_block_between_two_lines() {
    let (prompt, tools, _) = sample();
    let text = human(&prompt, &tools, 80, &plain());
    let lines: Vec<&str> = text.lines().collect();
    let rule = "─".repeat(80);

    assert_eq!(lines[0], rule);
    let first = "You are servo, a helpful coding agent.";
    assert_eq!(
        lines[1],
        format!("{first}{}[core.base]", " ".repeat(80 - first.len() - 11))
    );
    assert_eq!(text.matches(&rule).count(), 2, "{text}");
    assert_eq!(text.matches("[core.base]").count(), 2, "{text}");
    assert_eq!(text.matches("[core.index]").count(), 1, "{text}");
    let close = lines
        .iter()
        .rposition(|line| *line == rule)
        .expect("a rule");
    assert!(lines[close - 1].starts_with("Prefer plain language"));
}

/// A first line with no room for the name is left as it is, and the name takes
/// the line above it.
#[test]
fn a_first_line_with_no_room_gets_its_name_on_a_line_above() {
    let (prompt, tools, _) = sample();
    let text = human(&prompt, &tools, 40, &plain());
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[1], format!("{}[core.base]", " ".repeat(29)));
    assert_eq!(lines[2], "You are servo, a helpful coding agent.");
}

#[test]
fn sections_that_do_not_begin_a_line_name_nothing() {
    let text = "one\n\ntwo";
    let at = |start| PromptSection::new("core.base", start, text.len());
    assert_eq!(
        PromptSection::pieces(text, &[at(0), at(5)]),
        [(Some("core.base"), "one\n"), (Some("core.base"), "two")]
    );
    for bad in [vec![at(2)], vec![at(5), at(0)], vec![at(99)]] {
        assert_eq!(PromptSection::pieces(text, &bad), [(None, text)], "{bad:?}");
    }
    assert_eq!(PromptSection::pieces(text, &[]), [(None, text)]);
}

#[test]
fn the_json_report_says_where_each_block_stands() {
    let (prompt, tools, commands) = sample();
    let report = report(&prompt, &tools, &commands);
    let sections = report["sections"].as_array().expect("sections");
    assert_eq!(sections.len(), prompt.sections().len());
    assert_eq!(sections[0]["id"], "core.base");
    assert_eq!(sections[0]["start"], 0);
    assert_eq!(
        sections.last().expect("the closing line")["end"],
        prompt.text().len()
    );
}

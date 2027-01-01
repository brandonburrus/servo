use servo_agent_plugin_sdk::{AgentProgram, AgentState, ProgramInfo, ProgramVersion, SpendLimits};

use super::*;

fn same(text: &str) -> String {
    text.to_owned()
}

fn running() -> AgentInfo {
    AgentInfo::new("3", "parser", "Fix the parser", AgentState::Running)
        .with_requests(12)
        .with_tokens(3_400)
        .with_cost_micros(Some(41_200))
        .with_started_at_ms(1_000)
        .with_activity(Some("running cargo test".to_owned()))
}

#[test]
fn a_running_agent_is_one_line_with_what_it_does_now() {
    assert_eq!(
        line(&running(), 181_000, &same),
        "3\tparser\trunning\t12 requests\t$0.0412\t3m\trunning cargo test"
    );
}

#[test]
fn an_ended_agent_says_why_and_how_long_it_took() {
    let ended = AgentInfo::new("1", "a", "t", AgentState::Failed)
        .with_requests(1)
        .with_started_at_ms(1_000)
        .with_ended_at_ms(Some(13_000))
        .with_activity(Some("stale".to_owned()))
        .with_reason(Some("the provider\nfailed".to_owned()));
    assert_eq!(
        line(&ended, 999_999_999, &same),
        "1\ta\tfailed\t1 request\t-\t12s\tthe provider failed"
    );
}

/// The mark is what tells the owner that nothing holds the agent to it.
#[test]
fn read_only_is_marked_and_so_is_one_that_nothing_enforces() {
    let held = running().with_read_only(true);
    assert!(line(&held, 2_000, &same).contains("\tread-only\t"));
    let told = held.with_enforced(false);
    assert!(line(&told, 2_000, &same).contains("\tread-only (not enforced)\t"));
    assert!(table_row(&told, 2_000, &same).contains("| read-only (not enforced); "));
}

#[test]
fn a_table_row_keeps_its_columns_whatever_the_text_holds() {
    let odd = AgentInfo::new("2.1", "a|b\n\u{1b}[31mred", "t", AgentState::Queued)
        .with_branch(Some("agents/a".to_owned()));
    assert_eq!(
        table_row(&odd, 0, &same),
        "| 2.1 | a\\|b red | queued | 0 | - | 0s | agents/a |"
    );
    let columns = TABLE_HEADER.lines().next().unwrap().matches('|').count();
    assert_eq!(columns, 8);
}

#[test]
fn an_object_has_every_fact_and_null_for_one_that_is_not_known() {
    let limits = SpendLimits::default()
        .with_requests(Some(40))
        .with_cost_micros(Some(1_500_000));
    let shown = object(&running().with_limits(limits), &same);
    assert_eq!(shown["id"], "3");
    assert_eq!(shown["state"], "running");
    assert_eq!(shown["task"], "Fix the parser");
    assert_eq!(shown["requests"], 12);
    assert_eq!(shown["tokens"], 3_400);
    assert_eq!(shown["cost_usd"], 0.0412);
    assert_eq!(shown["limits"]["requests"], 40);
    assert_eq!(shown["limits"]["cost_usd"], 1.5);
    assert_eq!(shown["limits"]["tokens"], Value::Null);
    assert_eq!(shown["read_only"], false);
    assert_eq!(shown["enforced"], true);
    for unknown in [
        "reason",
        "session_id",
        "model",
        "effort",
        "ended_at_ms",
        "branch",
    ] {
        assert_eq!(shown[unknown], Value::Null, "{unknown}");
        assert!(shown.as_object().unwrap().contains_key(unknown));
    }
}

#[test]
fn free_text_is_scrubbed_wherever_it_is_shown() {
    let redact = |text: &str| text.replace("hunter2", "[redacted]");
    let secret = AgentInfo::new("1", "hunter2", "use hunter2", AgentState::Failed)
        .with_reason(Some("bad key hunter2".to_owned()));
    for shown in [
        line(&secret, 0, &redact),
        table_row(&secret, 0, &redact),
        object(&secret, &redact).to_string(),
    ] {
        assert!(!shown.contains("hunter2"), "{shown}");
        assert!(shown.contains("[redacted]"), "{shown}");
    }
}

#[test]
fn a_length_of_time_keeps_only_what_is_worth_reading() {
    assert_eq!(
        [59, 60, 3_599, 3_600, 86_399, 86_400].map(elapsed),
        ["59s", "1m", "59m", "1h", "23h", "1d"]
    );
}

#[test]
fn a_program_shows_its_plan_and_tokens_and_how_to_open_it() {
    let version = ProgramVersion::new(AgentProgram::Codex, "0.180.0").with_on_plan(true);
    let known = ProgramInfo::new(version, Some("abc".to_owned())).with_tokens(1_000, 50);
    let codex = AgentInfo::new("2", "codex", "Look", AgentState::Finished)
        .with_started_at_ms(1_000)
        .with_ended_at_ms(Some(13_000))
        .with_program(Some(known));
    assert_eq!(
        line(&codex, 99_000, &same),
        "2\tcodex\tfinished\t-\tChatGPT plan\t12s\tCodex 0.180.0\t\
         1000 tokens in, 50 out\topen it with codex resume abc"
    );
    assert_eq!(object(&codex, &same)["program"]["session_id"], "abc");
}

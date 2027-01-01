use servo_agent_plugin_sdk::{CommittedPayload, FinishReason, MsgId, ReqId, Usage};

use super::super::fake::{agent, event};
use super::*;

const NOW: u64 = 100_000_000;

fn agents() -> Vec<AgentInfo> {
    vec![
        agent("1", "tester", AgentState::Finished),
        agent("2", "reviewer", AgentState::Running),
        agent("2.1", "searcher", AgentState::Running),
        agent("2.2", "reader", AgentState::Finished),
        agent("2.10", "writer", AgentState::Queued),
        agent("10", "docs", AgentState::Running),
    ]
}

/// The fields of `parts`, one to a line.
fn fields(parts: &[PagePart]) -> Vec<String> {
    let fields = parts.iter().filter_map(|part| match part {
        PagePart::Field { name, value, .. } => Some(format!("{name}: {value}")),
        _ => None,
    });
    fields.collect()
}

#[test]
fn the_ones_at_work_come_first_with_what_each_started_under_it() {
    let agents = agents();
    let rows: Vec<String> = in_order(&agents)
        .into_iter()
        .map(|agent| row(agent, &agents, NOW).text)
        .collect();
    // The reader has ended and the agent that started it has not, so it stands by itself.
    assert_eq!(
        rows,
        [
            "docs",
            "reviewer",
            "  writer",
            "  searcher",
            "reader",
            "tester"
        ]
    );
}

#[test]
fn a_running_agent_has_a_filled_diamond_of_its_own_tone() {
    let agents = agents();
    let mark = row(&agents[1], &agents, NOW).mark;
    assert_eq!((mark.text.as_str(), mark.tone), ("◆", Role::Agent));
    let mark = row(&agents[4], &agents, NOW).mark;
    assert_eq!((mark.text.as_str(), mark.tone), ("◇", Role::Agent));
}

#[test]
fn a_running_agent_says_what_it_does_and_who_started_it() {
    let mut agents = agents();
    agents[2] = agents[2]
        .clone()
        .with_activity(Some("Searching".to_owned()))
        .with_started_at_ms(NOW - 40_000)
        .with_model(Some("a/model".to_owned()))
        .with_requests(3)
        .with_cost_micros(Some(12_000))
        .with_read_only(true)
        .with_enforced(true);
    // An answer from before it was put back to work is not its answer now.
    let parts = details(&agents[2], &agents, Some("Old words"), NOW);
    assert_eq!(
        fields(&parts),
        [
            "Now: Searching",
            "State: Running",
            "Started: 40s ago, by reviewer",
            "Model: a/model",
            "Cost: $0.01, 3 requests",
            "Can: read only, it changes no files",
            "Number: 2.1",
        ]
    );
    assert!(!parts.contains(&PagePart::text("Old words")));
}

#[test]
fn an_agent_that_ended_says_why_and_what_it_answered() {
    let ended = agent("1", "tester", AgentState::Failed)
        .with_activity(Some("Searching".to_owned()))
        .with_reason(Some("the provider refused the request".to_owned()))
        .with_started_at_ms(NOW - 7_200_000)
        .with_ended_at_ms(Some(NOW - 120_000))
        .with_requests(1)
        .with_branch(Some("agents/tests".to_owned()))
        .with_read_only(true)
        .with_enforced(false);
    let parts = details(&ended, std::slice::from_ref(&ended), Some("Done.\n"), NOW);
    assert_eq!(
        fields(&parts),
        [
            "State: Failed",
            "Why: the provider refused the request",
            "Started: 2h ago",
            "Ended: 2m ago",
            "Cost: 1 request",
            "Branch: agents/tests",
            "Can: read only, but nothing here enforces that",
            "Number: 1",
        ]
    );
    assert_eq!(parts.last(), Some(&PagePart::text("Done.")));
}

fn replied(seq: u64, blocks: Vec<AssistantBlock>) -> Event {
    event(
        seq,
        CommittedPayload::ModelResponse {
            req_id: ReqId::from(format!("r{seq}")),
            msg_id: MsgId::from(format!("a{seq}")),
            blocks,
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::new(1, 1, None, None),
            latency_ms: 1,
            thought_ms: None,
            reply_blob: None,
            reply_sha256: None,
            interrupted: false,
            served: None,
            reasoning_field: None,
            reasoning_details: None,
        },
    )
}

#[test]
fn the_answer_is_the_last_reply_with_words_in_it() {
    let events = [
        replied(1, vec![AssistantBlock::text("First".to_owned())]),
        replied(
            2,
            vec![
                AssistantBlock::reasoning("Hm".to_owned(), None),
                AssistantBlock::text("Second".to_owned()),
            ],
        ),
        replied(3, Vec::new()),
    ];
    assert_eq!(answer(&events).as_deref(), Some("Second"));
    assert_eq!(answer(&events[2..]), None);
}

#[test]
fn the_question_before_a_stop_counts_the_agents_that_stop_too() {
    assert!(stopping(0).starts_with("What it has done"));
    assert!(stopping(1).starts_with("The agent it started"));
    assert!(stopping(3).starts_with("The 3 agents below it"));
}

#[test]
fn the_other_programs_stand_last_in_their_own_colors() {
    let entry = |name: &str, group: &str| HelpEntry::new(name, "Works").with_group(group);
    let starts = [
        entry("claude-code", "External Agents"),
        entry("codex", "External Agents"),
        entry("reviewer", ""),
    ];
    let listed = Listed::of(Some(&agents()), None, &starts, &HashMap::new(), NOW, None);
    let rows = listed.rows.iter().map(|row| (row.text.as_str(), row.tone));
    let last: Vec<_> = rows.skip(listed.rows.len() - 5).collect();
    let expected = [
        ("You can start", None),
        ("reviewer", None),
        ("External Agents", None),
        ("claude-code", Some(Role::ClaudeCode)),
        ("codex", Some(Role::Codex)),
    ];
    assert_eq!(last, expected);
}

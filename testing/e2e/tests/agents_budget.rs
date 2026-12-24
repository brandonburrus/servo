//! What limits do to agents through the real binary: one over a whole tree, one of an
//! agent's own, and what a new process still counts. Without agents,
//! `scenarios/budget-tree.yaml` covers the same tree.

#![cfg(unix)]

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{Workspace, after, listed, runs, says, to, tool_result};
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::Reply;

/// Why the last turn in `log` was stopped.
fn stopped_by(log: &[Value]) -> &str {
    log.iter()
        .rev()
        .find(|record| record["type"] == "turn.finished")
        .and_then(|record| record["stopped_by"]["reason"].as_str())
        .expect("a turn that was stopped")
}

#[test]
fn a_shared_limit_stops_the_whole_tree_and_says_whose_it_is() {
    // Two levels of agents and their parent have sent one request each when the three
    // are used up, so the next one of all of them is the one that is refused.
    let mock = Mock::start(vec![
        to("lead the work", runs("agent run 'dig here'")),
        to("dig here", runs("agent run 'dig below'")),
        to("dig below", runs("true")),
        says("never asked"),
    ]);
    let workspace = Workspace::new();
    let args = ["-c", "budgeting.limits.requests=3", "run", "lead the work"];
    let output = workspace.servo(&mock, &args);
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    assert_eq!(mock.received(), 3);

    let own = "budget reached: 3 of 3 requests";
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(&format!("{own}\n")), "{stderr}");
    assert_eq!(stopped_by(&workspace.log_of("lead the work")), own);
    let shared = format!(
        "{own}, the limit on session {} above",
        workspace.session_of("lead the work")
    );
    for below in ["dig here", "dig below"] {
        assert_eq!(stopped_by(&workspace.log_of(below)), shared, "{below}");
    }
}

#[test]
fn eight_agents_that_ask_at_once_send_exactly_the_requests_a_limit_allows() {
    let holes: Vec<String> = (1..=8).map(|hole| format!("dig hole {hole}")).collect();
    let starts: String = holes
        .iter()
        .map(|hole| format!("agent start '{hole}'\n"))
        .collect();
    // The parent waits inside the call, so nothing but the agents asks for what is left.
    let command = format!(
        "{starts}while agent list | grep -Eq 'queued|running'; do sleep 0.05; done\n\
         agent list | grep -c limited > limited"
    );
    let mut replies = vec![to("lead the work", runs(&command))];
    for hole in &holes {
        // Answered once all of them have asked, so they ask again together.
        replies.push(to(hole, after(9, runs("true"))));
        // More than the limit leaves, for one that gets past it.
        replies.extend((0..8).map(|_| to(hole, runs("true"))));
    }
    let mock = Mock::start(replies);
    let workspace = Workspace::new();
    let args = ["-c", "budgeting.limits.requests=13", "run", "lead the work"];
    let output = workspace.servo(&mock, &args);

    assert_eq!(output.status.code(), Some(4), "{output:?}");
    assert_eq!(mock.received(), 13);
    let limited = std::fs::read_to_string(workspace.project.join("limited")).expect("a count");
    assert_eq!(limited.trim(), "8");
}

#[test]
fn an_agents_own_limit_comes_from_the_option_then_the_definition_then_the_config() {
    for (config, definition, option, allowed) in [
        (None, None, Some(1), 1),
        (None, Some(1), None, 1),
        (Some(1), None, None, 1),
        (Some(3), Some(1), None, 1),
        (Some(3), Some(2), Some(1), 1),
        (Some(1), Some(1), Some(3), 3),
    ] {
        let case = format!("config {config:?}, definition {definition:?}, option {option:?}");
        let workspace = Workspace::new();
        workspace.configure(&json!({"agents": {"limits": {"requests": config}}}));
        let limits = definition.map_or_else(String::new, |limit| {
            format!("limits: {{ requests: {limit} }}\n")
        });
        workspace.define("digger", &limits, "Dig.");
        let option = option.map_or_else(String::new, |limit| format!("--max-requests {limit} "));
        let mut replies = vec![
            to(
                "lead the work",
                runs(&format!(
                    "agent run --agent digger {option}'dig here'; echo code $?; agent list --json"
                )),
            ),
            to("lead the work", says("done")),
        ];
        replies.extend((0..5).map(|_| to("dig here", runs("true"))));
        let mock = Mock::start(replies);
        // The limit is the agent's, so the session above it goes on.
        workspace.succeeds(&mock, &["run", "lead the work"]);

        assert_eq!(mock.requests_to("dig here").len(), allowed, "{case}");
        let result = tool_result(&mock.requests_to("lead the work")[1]);
        assert!(
            result.contains(&format!(
                "agent 1 was stopped by a limit: budget reached: {allowed} of {allowed} requests\n\
                 code 4\n"
            )),
            "{case}: {result}"
        );
        let listed = listed(&result);
        assert_eq!(listed[0]["state"], "limited", "{case}: {result}");
        assert_eq!(listed[0]["requests"], allowed, "{case}: {result}");
        assert_eq!(listed[0]["limits"]["requests"], allowed, "{case}: {result}");
    }
}

#[test]
fn tokens_and_cost_limit_an_agent_as_requests_do() {
    for (option, said) in [
        ("--max-tokens 100000", "100,000 of 100,000 tokens"),
        ("--max-cost 1", "$1.00 of $1.00"),
    ] {
        let mock = Mock::start(vec![
            to(
                "lead the work",
                runs(&format!("agent run {option} 'dig here'; echo code $?")),
            ),
            to(
                "dig here",
                Reply {
                    usage: Some(json!({"prompt_tokens": 100_000, "completion_tokens": 0})),
                    ..runs("true")
                },
            ),
            to("dig here", says("never asked")),
            to("lead the work", says("done")),
        ]);
        let args = [
            "-c",
            "providers.mock.models.scenario.pricing.input_per_mtok=10",
            "-c",
            "providers.mock.models.scenario.pricing.output_per_mtok=10",
            "run",
            "lead the work",
        ];
        Workspace::new().succeeds(&mock, &args);
        assert_eq!(mock.requests_to("dig here").len(), 1, "{option}");
        let result = tool_result(&mock.requests_to("lead the work")[1]);
        assert!(
            result.contains(&format!("budget reached: {said}\ncode 4\n")),
            "{option}: {result}"
        );
    }
}

#[test]
fn a_larger_limit_of_its_own_gets_no_agent_past_the_one_above() {
    let mock = Mock::start(vec![
        to(
            "lead the work",
            runs("agent run --max-requests 4 'dig here'"),
        ),
        to("dig here", runs("true")),
        to("dig here", runs("true")),
        says("never asked"),
    ]);
    let workspace = Workspace::new();
    let args = ["-c", "budgeting.limits.requests=3", "run", "lead the work"];
    let output = workspace.servo(&mock, &args);
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    assert_eq!(mock.received(), 3);
}

#[test]
fn an_agents_own_limit_covers_the_agents_it_starts() {
    let mock = Mock::start(vec![
        to(
            "lead the work",
            runs("agent run --max-requests 2 'dig here'; echo code $?"),
        ),
        to("dig here", runs("agent run 'dig below'")),
        to("dig below", runs("true")),
        to("lead the work", says("done")),
        says("never asked"),
    ]);
    let workspace = Workspace::new();
    workspace.succeeds(&mock, &["run", "lead the work"]);
    assert_eq!(mock.received(), 4);
    let result = tool_result(&mock.requests_to("lead the work")[1]);
    assert!(
        result.contains("budget reached: 2 of 2 requests\ncode 4\n"),
        "{result}"
    );
    assert_eq!(
        stopped_by(&workspace.log_of("dig below")),
        format!(
            "budget reached: 2 of 2 requests, the limit on session {} above",
            workspace.session_of("dig here")
        )
    );
}

#[test]
fn a_message_to_a_limited_agent_is_refused_while_the_limit_holds() {
    let command = "agent run --max-requests 1 'dig here'\n\
                   agent send 1 'dig more'; echo code $?\n\
                   agent list --json";
    let mock = Mock::start(vec![
        to("lead the work", runs(command)),
        to("dig here", runs("true")),
        to("lead the work", says("done")),
    ]);
    Workspace::new().succeeds(&mock, &["run", "lead the work"]);
    let result = tool_result(&mock.requests_to("lead the work")[1]);
    assert!(
        result.contains(
            "agent: agent 1 is stopped by a limit that still holds: 1 of 1 requests\ncode 2\n"
        ),
        "{result}"
    );
    assert_eq!(listed(&result)[0]["state"], "limited", "{result}");
    assert_eq!(mock.requests_to("dig here").len(), 1);
}

#[test]
fn a_limited_agent_goes_on_once_the_limit_that_stopped_it_was_raised() {
    let workspace = Workspace::new();
    let mock = Mock::start(vec![
        to("lead the work", runs("agent run 'dig here'")),
        to("dig here", runs("true")),
    ]);
    let args = ["-c", "budgeting.limits.requests=2", "run", "lead the work"];
    let output = workspace.servo(&mock, &args);
    assert_eq!(output.status.code(), Some(4), "{output:?}");

    let command = "agent send 1 'dig more'\n\
                   while agent list | grep -Eq 'queued|running'; do sleep 0.05; done\n\
                   agent list --json";
    let mock = Mock::start(vec![
        to("dig here", says("dug")),
        to("lead the work", runs(command)),
        to("lead the work", says("done")),
    ]);
    let resume = format!("-r={}", workspace.session_of("lead the work"));
    let args = [
        "-c",
        "budgeting.limits.requests=9",
        "run",
        &resume,
        "carry on",
    ];
    workspace.succeeds(&mock, &args);
    assert_eq!(mock.requests_to("dig more").len(), 1);
    let result = tool_result(&mock.requests_to("lead the work")[1]);
    assert_eq!(listed(&result)[0]["state"], "finished", "{result}");
}

#[test]
fn a_new_process_still_counts_what_every_agent_of_the_tree_used() {
    let workspace = Workspace::new();
    let mock = Mock::start(vec![
        to("lead the work", runs("agent run 'dig here'")),
        to("dig here", says("dug")),
        to("lead the work", says("done")),
    ]);
    workspace.succeeds(&mock, &["run", "lead the work"]);
    assert_eq!(mock.received(), 3);
    let resume = format!("-r={}", workspace.session_of("lead the work"));

    // Three are used, two of them by the parent: on its own log alone it had one left.
    for (limit, sent) in [(3, 0), (4, 1)] {
        let mock = Mock::start(vec![runs("true"), says("never asked")]);
        let config = format!("budgeting.limits.requests={limit}");
        let output = workspace.servo(&mock, &["-c", &config, "run", &resume, "carry on"]);
        assert_eq!(output.status.code(), Some(4), "{output:?}");
        assert_eq!(mock.received(), sent, "with a limit of {limit}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        let said = format!("budget reached: {limit} of {limit} requests\n");
        assert!(stderr.contains(&said), "{stderr}");
    }
}

#[test]
fn an_agent_continued_by_a_new_process_has_what_is_left_of_its_own_limit() {
    let workspace = Workspace::new();
    let mock = Mock::start(vec![
        to(
            "lead the work",
            runs("agent run --max-requests 2 'dig here'"),
        ),
        to("dig here", says("dug")),
        to("lead the work", says("done")),
    ]);
    workspace.succeeds(&mock, &["run", "lead the work"]);

    let command = "agent send 1 'dig more'\n\
                   while agent list | grep -Eq 'queued|running'; do sleep 0.05; done\n\
                   agent list --json";
    let mock = Mock::start(vec![
        to("dig here", runs("true")),
        to("dig here", says("never asked")),
        to("lead the work", runs(command)),
        to("lead the work", says("done")),
    ]);
    let resume = format!("-r={}", workspace.session_of("lead the work"));
    workspace.succeeds(&mock, &["run", &resume, "carry on"]);
    assert_eq!(mock.requests_to("dig here").len(), 1);
    let result = tool_result(&mock.requests_to("lead the work")[1]);
    let listed = listed(&result);
    assert_eq!(listed[0]["state"], "limited", "{result}");
    assert_eq!(listed[0]["requests"], 2, "{result}");
}

#[test]
fn with_budgeting_off_no_agent_starts_with_a_limit_nothing_would_keep() {
    let refused = "a spend limit applies to this session, and no enabled plugin would keep it";
    for (config, fields, options, code) in [
        (json!({}), "", "--max-requests 1", 2),
        (json!({}), "", "--max-tokens 1000", 2),
        (json!({}), "", "--max-cost 1", 2),
        (json!({}), "limits: { requests: 1 }\n", "--agent digger", 2),
        (json!({"requests": 1}), "", "", 2),
        // Without a limit there is nothing to refuse.
        (json!({}), "", "--agent digger", 0),
    ] {
        let case = format!("config {config}, definition {fields:?}, options {options:?}");
        let workspace = Workspace::new();
        workspace.configure(&json!({
            "budgeting": {"disabled": true},
            "agents": {"limits": config},
        }));
        workspace.define("digger", fields, "Dig.");
        let command = format!("agent run {options} 'dig here'; echo code $?; agent list");
        let mock = Mock::start(vec![
            to("lead the work", runs(&command)),
            to("dig here", says("dug")),
            to("lead the work", says("done")),
        ]);
        workspace.succeeds(&mock, &["run", "lead the work"]);
        let result = tool_result(&mock.requests_to("lead the work")[1]);
        assert!(
            result.contains(&format!("code {code}\n")),
            "{case}: {result}"
        );
        assert_eq!(result.contains(refused), code == 2, "{case}: {result}");
        assert_eq!(
            result.ends_with("no agents\n"),
            code == 2,
            "{case}: {result}"
        );
        assert_eq!(
            mock.requests_to("dig here").len(),
            usize::from(code == 0),
            "{case}"
        );
    }
}

#[test]
fn with_budgeting_off_a_run_refuses_a_definition_that_sets_a_limit() {
    let workspace = Workspace::new();
    workspace.configure(&json!({"budgeting": {"disabled": true}}));
    workspace.define("digger", "limits: { requests: 1 }\n", "Dig.");
    let mock = Mock::start(vec![says("never asked")]);
    let output = workspace.servo(&mock, &["run", "--agent", "digger", "dig here"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no enabled plugin would keep it"),
        "{stderr}"
    );
    assert_eq!(mock.received(), 0);
}

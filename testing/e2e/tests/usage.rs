//! `servo usage` across real processes: two sessions run against the mock model,
//! then the report asked for in each of its forms.
//!
//! The report reads stored logs and contacts no provider, so the mock is only
//! there to make the sessions; the figures are what it reports for each reply (one
//! token in, one out).

#![cfg(unix)]

use std::path::PathBuf;
use std::process::{Output, Stdio};

use serde_json::Value;
use servo_agent_e2e::common::agents::{Workspace, says};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::{Assert, Reply};

fn reply(text: &str) -> Reply {
    Reply {
        assert: Assert::default(),
        text: Some(text.to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        usage: None,
        ..Reply::default()
    }
}

/// A scratch home holding two finished sessions, each one request long.
struct World {
    scratch: tempfile::TempDir,
    mock: Mock,
}

fn world() -> World {
    world_with(vec![reply("first answer"), reply("second answer")])
}

/// `world`, with the mock saying `replies` instead: one session for each.
fn world_with(replies: Vec<Reply>) -> World {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let tasks = ["first task", "second task"];
    assert_eq!(replies.len(), tasks.len(), "one reply for each session");
    let mock = Mock::start(replies);
    let world = World { scratch, mock };
    for task in tasks {
        let out = world.servo(&[], &["run", task], &[]);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
    }
    world
}

impl World {
    /// `servo <overrides> <args>`, with `env` added to the harness's. A title would add
    /// its own tokens to the figures, so sessions here have none.
    fn servo(&self, overrides: &[&str], args: &[&str], env: &[(&str, &str)]) -> Output {
        let mut command = harness::command(self.scratch.path(), &self.mock.base_url());
        for (key, value) in env {
            command.env(key, value);
        }
        command.args(["-c", "session.auto_title=false"]);
        for pair in overrides {
            command.arg("-c").arg(pair);
        }
        command
            .args(args)
            .stdin(Stdio::null())
            .output()
            .expect("servo runs")
    }

    fn usage(&self, args: &[&str]) -> Output {
        let mut argv = vec!["usage"];
        argv.extend_from_slice(args);
        self.servo(&[], &argv, &[])
    }

    fn json(&self, args: &[&str]) -> Value {
        let mut argv = vec!["--json"];
        argv.extend_from_slice(args);
        let out = self.usage(&argv);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        serde_json::from_slice(&out.stdout).expect("one JSON object")
    }

    /// The stored session ids, in directory order.
    fn session_ids(&self) -> Vec<String> {
        let sessions: PathBuf = self.scratch.path().join(".servo/sessions");
        let mut ids: Vec<String> = std::fs::read_dir(sessions)
            .expect("the store")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        ids.sort();
        ids
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn the_report_names_its_scope_then_a_row_for_the_day_and_model_and_a_total() {
    let world = world();

    let out = world.usage(&[]);

    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let shown = text(&out.stdout);
    let lines: Vec<&str> = shown.lines().collect();
    assert_eq!(lines[0], "Usage across all 2 sessions", "{shown}");
    assert_eq!(
        lines[1].split_whitespace().collect::<Vec<_>>(),
        [
            "DAY", "(UTC)", "MODEL", "TURNS", "REQUESTS", "INPUT", "OUTPUT", "CACHE", "READ",
            "CACHE", "WRITE", "HIT", "RATE", "COST"
        ],
        "{shown}"
    );
    // Two sessions of one turn and one request each, a token in and a token out.
    let row: Vec<&str> = lines[2].split_whitespace().collect();
    assert_eq!(&row[1..6], ["mock/scenario", "2", "2", "2", "2"], "{shown}");
    assert_eq!(
        &row[6..9],
        ["-", "-", "-"],
        "the mock provider reports no cache tokens: {shown}"
    );
    assert_eq!(row[9], "-", "no price is known: {shown}");
    let total: Vec<&str> = lines[3].split_whitespace().collect();
    assert_eq!(&total[..5], ["TOTAL", "2", "2", "2", "2"], "{shown}");
    assert_eq!(
        lines[5], "2 requests used models with no known price; their cost is not counted",
        "{shown}"
    );
    assert!(out.stderr.is_empty(), "{}", text(&out.stderr));
}

#[test]
fn the_configured_prices_turn_the_tokens_into_a_cost() {
    let world = world();
    // One token in at $100,000 and one out at $200,000 per million is $0.30.
    let out = world.servo(
        &[
            "providers.mock.models.scenario.pricing.input_per_mtok=100000",
            "providers.mock.models.scenario.pricing.output_per_mtok=200000",
        ],
        &["usage"],
        &[],
    );

    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let shown = text(&out.stdout);
    let total = shown
        .lines()
        .find(|line| line.starts_with("TOTAL"))
        .expect("a total row");
    assert!(total.ends_with("$0.6000"), "two requests at $0.30: {shown}");
    assert!(!shown.contains("no known price"), "{shown}");
}

#[test]
fn json_is_one_object_with_the_rows_the_total_and_the_scope() {
    let world = world();

    let json = world.json(&[]);

    assert_eq!(json["schema_version"], 1);
    assert_eq!(json["scope"]["kind"], "all");
    assert_eq!(json["scope"]["sessions"], 2);
    assert_eq!(json["scope"]["session"], Value::Null);
    assert_eq!(json["scope"]["since"], Value::Null);
    let row = &json["rows"][0];
    assert_eq!(row["model"], "mock/scenario");
    assert_eq!(row["requests"], 2);
    assert_eq!(row["turns"], 2);
    assert_eq!(row["input_tokens"], 2);
    assert_eq!(row["output_tokens"], 2);
    assert_eq!(row["cost_usd"], Value::Null, "unpriced");
    assert_eq!(json["total"]["requests"], 2);
    assert_eq!(json["unpriced_requests"], 2);
}

#[test]
fn since_counts_its_own_day_and_nothing_before_it() {
    let world = world();
    let today = world.json(&[])["rows"][0]["day"]
        .as_str()
        .expect("a day")
        .to_owned();

    let from_today = text(&world.usage(&["--since", &today]).stdout);
    let after_today = text(&world.usage(&["--since", "9999-12-31"]).stdout);

    assert!(
        from_today.starts_with(&format!("Usage across all 2 sessions since {today}\n")),
        "{from_today}"
    );
    assert!(from_today.contains("mock/scenario"), "{from_today}");
    assert_eq!(
        after_today,
        "Usage across all 2 sessions since 9999-12-31\nNo usage recorded.\n"
    );
}

#[test]
fn one_session_is_named_by_a_prefix_and_an_ambiguous_prefix_is_refused() {
    let world = world();
    let ids = world.session_ids();
    assert_eq!(ids.len(), 2);

    let json = world.json(&["--session", &ids[0]]);
    assert_eq!(json["scope"]["kind"], "session");
    assert_eq!(json["scope"]["session"]["id"], ids[0].as_str());
    assert_eq!(json["total"]["requests"], 1, "only that session's request");

    let shown = text(&world.usage(&["--session", &ids[1]]).stdout);
    assert!(
        shown.starts_with(&format!("Usage for session {}", ids[1])),
        "{shown}"
    );

    // The ids are made close together, so they share a long prefix.
    let shared: String = ids[0]
        .chars()
        .zip(ids[1].chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a)
        .collect();
    assert!(!shared.is_empty(), "{ids:?}");
    let ambiguous = world.usage(&["--session", &shared]);
    assert_eq!(ambiguous.status.code(), Some(2), "{ambiguous:?}");
    let said = text(&ambiguous.stderr);
    assert!(
        said.contains("Hint: type more of the id to name one session"),
        "{said}"
    );

    let unknown = world.usage(&["--session", "ZZZZZZ"]);
    assert_eq!(unknown.status.code(), Some(2), "{unknown:?}");
    assert!(
        text(&unknown.stderr).contains("servo session ls shows what is stored"),
        "{}",
        text(&unknown.stderr)
    );
}

#[test]
fn inside_a_session_the_default_is_that_session_and_a_flag_still_wins() {
    let world = world();
    let ids = world.session_ids();

    let inside = world.servo(&[], &["usage", "--json"], &[("SERVO_SESSION_ID", &ids[0])]);
    assert_eq!(inside.status.code(), Some(0), "{inside:?}");
    let json: Value = serde_json::from_slice(&inside.stdout).expect("one object");
    assert_eq!(json["scope"]["session"]["id"], ids[0].as_str());

    let flagged = world.servo(
        &[],
        &["usage", "--json", "--session", &ids[1]],
        &[("SERVO_SESSION_ID", &ids[0])],
    );
    let json: Value = serde_json::from_slice(&flagged.stdout).expect("one object");
    assert_eq!(
        json["scope"]["session"]["id"],
        ids[1].as_str(),
        "the flag wins"
    );
}

/// A command in a session inherits `SERVO_HOME` as the person wrote it, and a
/// relative one means another directory once the command has done a `cd`. The
/// session's own directory is exported as an absolute `$SESSION`, which is what
/// still names the store.
#[test]
fn inside_a_session_a_relative_servo_home_is_found_from_another_directory() {
    let world = world();
    let ids = world.session_ids();
    let elsewhere = world.scratch.path().join("sub/dir");
    std::fs::create_dir_all(&elsewhere).expect("a subdirectory");
    let session_dir = world.scratch.path().join(".servo/sessions").join(&ids[0]);

    let mut command = harness::command(world.scratch.path(), &world.mock.base_url());
    let out = command
        .current_dir(&elsewhere)
        .env("SERVO_HOME", ".servo")
        .env("SERVO_SESSION_ID", &ids[0])
        .env("SESSION", &session_dir)
        .args(["usage", "--json"])
        .stdin(Stdio::null())
        .output()
        .expect("servo runs");

    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let json: Value = serde_json::from_slice(&out.stdout).expect("one object");
    assert_eq!(json["scope"]["session"]["id"], ids[0].as_str());
    assert_eq!(json["total"]["requests"], 1);
}

/// The store will not follow a link for a log, so the report does not either: the
/// link would otherwise make one session count as two.
#[test]
fn a_session_whose_log_is_a_link_is_left_out_and_named_not_counted_twice() {
    let world = world();
    let ids = world.session_ids();
    let sessions = world.scratch.path().join(".servo/sessions");
    let linked = sessions.join(&ids[1]).join("events.jsonl");
    std::fs::remove_file(&linked).expect("the log");
    std::os::unix::fs::symlink(sessions.join(&ids[0]).join("events.jsonl"), &linked)
        .expect("a link in the log's place");

    let out = world.usage(&["--json"]);

    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let json: Value = serde_json::from_slice(&out.stdout).expect("one object");
    assert_eq!(json["total"]["requests"], 1, "once, not twice: {json}");
    assert_eq!(json["scope"]["sessions"], 1);
    assert_eq!(json["skipped_sessions"][0]["id"], ids[1].as_str());
    assert!(
        text(&out.stderr).starts_with(&format!("warning: skipped {}: ", ids[1])),
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn a_bash_tool_call_may_read_the_report() {
    let world = world();

    let out = world.servo(&[], &["usage", "--json"], &[("SERVO_BASH", "1")]);

    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let json: Value = serde_json::from_slice(&out.stdout).expect("one object");
    assert_eq!(json["total"]["requests"], 2);
}

#[test]
fn a_since_that_is_not_a_date_exits_two_with_the_form_to_write() {
    let world = world();

    let out = world.usage(&["--since", "2026-02-30"]);

    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let said = text(&out.stderr);
    assert!(said.contains("--since 2026-02-30 is not a date"), "{said}");
    assert!(said.contains("YYYY-MM-DD"), "{said}");
}

#[test]
fn with_no_sessions_there_is_no_usage_and_the_exit_is_still_zero() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(Vec::new());

    let out = harness::command(scratch.path(), &mock.base_url())
        .arg("usage")
        .stdin(Stdio::null())
        .output()
        .expect("servo runs");

    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        text(&out.stdout),
        "Usage across all 0 sessions\nNo usage recorded.\n"
    );
}

#[test]
fn a_disabled_budgeting_plugin_refuses_the_report_and_says_how_to_turn_it_on() {
    let world = world();
    let off = world.servo(&[], &["plugin", "disable", "budgeting"], &[]);
    assert_eq!(off.status.code(), Some(0), "{off:?}");

    let out = world.usage(&[]);

    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let said = text(&out.stderr);
    assert!(
        said.contains("the budgeting plugin is off, so there is no usage report"),
        "{said}"
    );
    assert!(said.contains("servo plugin enable budgeting"), "{said}");

    let on = world.servo(&[], &["plugin", "enable", "budgeting"], &[]);
    assert_eq!(on.status.code(), Some(0), "{on:?}");
    assert_eq!(world.usage(&[]).status.code(), Some(0));
}

#[test]
fn a_store_directory_with_no_readable_log_is_a_warning_and_the_report_still_runs() {
    let world = world();
    let bad = world
        .scratch
        .path()
        .join(".servo/sessions/01BADBADBADBADBADBADBADBAD");
    std::fs::create_dir_all(&bad).expect("a directory");
    std::fs::write(bad.join("events.jsonl"), "{nope}\nnope\n").expect("a bad log");

    let out = world.usage(&[]);

    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(
        text(&out.stdout).starts_with("Usage across all 2 sessions\n"),
        "{}",
        text(&out.stdout)
    );
    let said = text(&out.stderr);
    assert!(
        said.starts_with("warning: skipped 01BADBADBADBADBADBADBADBAD: "),
        "{said}"
    );
    // A script reading stdout alone must not take the figures for the whole store.
    assert!(
        text(&out.stdout).ends_with(
            "\n1 session could not be read and is not counted: 01BADBADBADBADBADBADBADBAD\n"
        ),
        "{}",
        text(&out.stdout)
    );

    let json = world.usage(&["--json"]);
    assert_eq!(json.status.code(), Some(0), "{json:?}");
    let parsed: serde_json::Value = serde_json::from_slice(&json.stdout).expect("one JSON object");
    assert_eq!(
        parsed["skipped_sessions"][0]["id"],
        "01BADBADBADBADBADBADBADBAD"
    );
    assert_eq!(parsed["scope"]["sessions"], 2);
}

/// Two sessions whose replies report cache tokens, under a catalog that prices the
/// model at $10 per million tokens in, $40 out, $1 for a cache read, and $12.5 for
/// a cache write.
fn world_with_cached_replies() -> World {
    let said = |usage: Value| Reply {
        usage: Some(usage),
        ..reply("answer")
    };
    let world = world_with(vec![
        said(serde_json::json!({
            "prompt_tokens": 1000, "completion_tokens": 100,
            "prompt_tokens_details": {"cached_tokens": 600, "cache_write_tokens": 100}
        })),
        said(serde_json::json!({
            "prompt_tokens": 2000, "completion_tokens": 200,
            "prompt_tokens_details": {"cached_tokens": 1000}
        })),
    ]);
    let cache = world.scratch.path().join(".servo/cache");
    std::fs::create_dir_all(&cache).expect("a cache directory");
    std::fs::write(
        cache.join("models-dev.json"),
        r#"{"fetched_at":1,"attempted_at":1,"windows":{},"prices":{"mock":{"scenario":
        {"input":10,"output":40,"cache_read":1,"cache_write":12.5}}}}"#,
    )
    .expect("a cached catalog");
    world
}

/// A model nothing in the config prices is priced by the cached catalog, cache
/// reads and writes at their own rates, and a price the config states replaces the
/// catalog's: the report and the budget read one table.
#[test]
fn the_catalogs_price_costs_the_cache_and_a_stated_price_replaces_it() {
    let world = world_with_cached_replies();

    let json = world.json(&[]);

    // First request: 300 fresh in at $10, 600 read at $1, 100 written at $12.5, and
    // 100 out at $40 per million. Second: 1,000 fresh, 1,000 read, 200 out.
    let total = &json["total"];
    let cost = total["cost_usd"].as_f64().expect("a priced total");
    assert!((cost - 0.02785).abs() < 1e-12, "{json}");
    assert_eq!(json["unpriced_requests"], 0, "the catalog priced both");
    assert_eq!(total["input_tokens"], 3000);
    assert_eq!(total["cached_tokens"], 1600);
    assert_eq!(
        total["cache_write_tokens"], 100,
        "only the request that reported writes is counted"
    );
    let rate = total["cache_hit_rate"].as_f64().expect("a hit rate");
    assert!((rate - 1600.0 / 3000.0).abs() < 1e-12, "{json}");

    let shown = text(&world.usage(&[]).stdout);
    let total_row = shown
        .lines()
        .find(|line| line.starts_with("TOTAL"))
        .expect("a total row");
    assert!(total_row.contains("53.3%"), "{shown}");

    let stated = world.servo(
        &[
            "providers.mock.models.scenario.pricing.input_per_mtok=0",
            "providers.mock.models.scenario.pricing.output_per_mtok=0",
        ],
        &["usage", "--json"],
        &[],
    );
    let json: Value = serde_json::from_slice(&stated.stdout).expect("one object");
    assert_eq!(json["total"]["cost_usd"], 0.0, "zero replaces the catalog");
}

/// What a bash tool call prints, the model reads, and what the model reads must not
/// depend on whether a request hit the cache. The same stored sessions, asked for
/// with `SERVO_BASH` set, show no cache figures and cost every input token at the
/// input rate, as if the providers had reported no cache tokens.
#[test]
fn a_bash_tool_call_gets_no_cache_figures_and_a_cost_that_does_not_move_with_hits() {
    let world = world_with_cached_replies();
    let agent = [("SERVO_BASH", "1")];

    // Without the marker the report shows what the replies said.
    let person = world.json(&[]);
    assert_eq!(person["total"]["cached_tokens"], 1600);
    assert_eq!(person["total"]["cache_write_tokens"], 100);
    let seen = person["total"]["cost_usd"].as_f64().expect("a cost");
    assert!((seen - 0.02785).abs() < 1e-12, "{person}");

    let out = world.servo(&[], &["usage", "--json"], &agent);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let json: Value = serde_json::from_slice(&out.stdout).expect("one object");

    // All 3,000 input tokens at $10 and the 300 output at $40 per million.
    let withheld = json["total"]["cost_usd"].as_f64().expect("a priced total");
    assert!((withheld - 0.042).abs() < 1e-12, "{json}");
    for figures in [&json["rows"][0], &json["total"]] {
        for key in ["cached_tokens", "cache_write_tokens", "cache_hit_rate"] {
            assert_eq!(
                figures.get(key),
                Some(&Value::Null),
                "{key} stays in the object, as null: {json}"
            );
        }
        assert_eq!(figures["input_tokens"], 3000, "what was sent still counts");
    }
    assert_eq!(json["schema_version"], 1);

    let out = world.servo(&[], &["usage"], &agent);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let shown = text(&out.stdout);
    let total: Vec<&str> = shown
        .lines()
        .find(|line| line.starts_with("TOTAL"))
        .expect("a total row")
        .split_whitespace()
        .collect();
    assert_eq!(
        total[total.len() - 6..],
        ["3,000", "300", "-", "-", "-", "$0.0420"],
        "{shown}"
    );
    assert!(!shown.contains('%'), "no hit rate anywhere: {shown}");
}

/// `--here` counts one repository with its worktrees, whatever session asks.
#[test]
fn usage_here_counts_this_repository_with_its_worktrees_and_nothing_else() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![says("one"), says("two"), says("three")]);
    work.succeeds(&mock, &["trust", "grant"]);
    work.succeeds(&mock, &["run", "repair the parser"]);
    work.succeeds(&mock, &["run", "--worktree=side", "tidy the docs"]);
    let elsewhere = work.project.with_file_name("elsewhere");
    std::fs::create_dir(&elsewhere).expect("a folder");
    let mut command = work.command(&mock);
    command.current_dir(&elsewhere).args(["run", "other work"]);
    assert!(command.output().expect("servo runs").status.success());

    let text = work.succeeds(&mock, &["usage", "--here"]);
    let first = format!("Usage across 2 sessions in {}\n", work.project.display());
    let said = String::from_utf8_lossy(&text.stdout).into_owned();
    assert!(said.starts_with(&first), "{said}");

    let mut command = work.command(&mock);
    command
        .env("SERVO_BASH", "1")
        .env("SERVO_SESSION_ID", work.session_of("repair the parser"))
        .args(["usage", "--here", "--json"]);
    let output = command.output().expect("servo runs");
    let report: Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(report["scope"]["kind"], "here");
    assert_eq!(report["scope"]["sessions"], 2);
    assert_eq!(
        report["scope"]["root"],
        work.project.to_str().expect("utf8")
    );
    assert_eq!(report["total"]["cached_tokens"], Value::Null);

    std::fs::remove_dir_all(&elsewhere).expect("removed");
    let after = work.succeeds(&mock, &["usage", "--here"]);
    let said = String::from_utf8_lossy(&after.stderr).into_owned();
    assert!(said.contains("1 session whose folder is gone"), "{said}");

    let both = work.servo(&mock, &["usage", "--here", "--session", "01"]);
    assert_eq!(both.status.code(), Some(2), "{both:?}");
}

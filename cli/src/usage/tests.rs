use std::path::{Path, PathBuf};

use serde_json::json;
use servo_agent_core::{PluginSet, PluginSettings};
use std::collections::BTreeMap;

use servo_agent_plugin_sdk::{PriceCatalog, Pricing, Rates};

use super::*;
use crate::plugins;

/// One stored session: a directory under `root` holding its log, with the
/// `seq` and `ts` a store writes on every record.
fn store_session(root: &Path, id: &str, parent: Option<&str>, first_message: &str) {
    store_session_in(root, id, parent, first_message, "/work");
}

fn store_session_in(root: &Path, id: &str, parent: Option<&str>, first_message: &str, cwd: &str) {
    let mut created = json!({"type": "session.created", "schema_version": 1,
            "session_id": id, "depth": u8::from(parent.is_some()), "cwd": cwd,
            "model": "scenario", "provider": "mock", "api": "chat_completions",
            "executor": "none", "servo_version": "0.0.0", "plugins": [],
            "system_prompt_sha256": "abc", "system_prompt_blob": "sha256:abc"});
    if let Some(parent) = parent {
        created["parent_id"] = json!(parent);
    }
    let records = [
        created,
        json!({"type": "user.message", "msg_id": "msg_1",
                "content": [{"type": "text", "text": first_message}]}),
        json!({"type": "turn.started", "turn_id": "turn_1"}),
        json!({"type": "model.request", "turn_id": "turn_1", "req_id": "req_1",
                "attempt": 1, "provider": "mock", "api": "chat_completions",
                "encoder_version": 1, "model": "scenario", "message_ids": [],
                "params": {}, "system_prompt_sha256": "abc", "body_sha256": "def",
                "body_len": 10}),
        json!({"type": "model.response", "req_id": "req_1", "msg_id": "msg_2",
                "text": "ok", "tool_calls": [], "finish_reason": "stop",
                "usage": {"input_tokens": 10, "output_tokens": 2}, "latency_ms": 1,
                "reply_blob": "sha256:abc", "interrupted": false}),
        json!({"type": "turn.finished", "turn_id": "turn_1", "reason": "completed"}),
    ];
    let mut text = String::new();
    for (index, mut record) in records.into_iter().enumerate() {
        record["seq"] = json!(index + 1);
        record["ts"] = json!("2026-12-18T10:00:00.000Z");
        text.push_str(&format!("{record}\n"));
    }
    let dir = root.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(servo_agent_core::EVENTS_FILE), text).unwrap();
}

fn store_with(ids: &[(&str, Option<&str>)]) -> (tempfile::TempDir, SessionStore) {
    let home = tempfile::tempdir().unwrap();
    let store = SessionStore::new(home.path());
    for (id, parent) in ids {
        store_session(store.root(), id, *parent, &format!("task for {id}"));
    }
    (home, store)
}

fn sources(gathered: &Gathered) -> Vec<(&str, Option<&str>)> {
    let list = match &gathered.scope {
        Scope::All(sources) => sources.iter().collect::<Vec<_>>(),
        Scope::Session(source) => vec![source],
        Scope::Here { sessions, .. } => sessions.iter().collect(),
    };
    let mut seen: Vec<_> = list
        .into_iter()
        .map(|source| (source.id.as_str(), source.title.as_deref()))
        .collect();
    seen.sort_unstable();
    seen
}

/// The refusal `servo usage` gives over a build configured by `settings`.
fn require_enabled(set: &PluginSet) -> Result<(), Fail> {
    let usage = crate::verbs::resolve(crate::args::HelpTopic::Root, "usage").expect("a verb");
    crate::app::require_plugin(set, usage.plugin)
}

fn set_with(settings: &PluginSettings) -> PluginSet {
    crate::blocking::block_on(PluginSet::load(
        &plugins::builtins(),
        settings,
        plugins::REQUIRED,
        "servo",
    ))
    .expect("the build loads")
}

#[test]
fn the_flag_names_the_session_and_outranks_the_one_this_command_runs_inside() {
    assert_eq!(requested(Some("01ABC"), Some("01XYZ")), Some("01ABC"));
    assert_eq!(requested(Some("01ABC"), None), Some("01ABC"));
}

#[test]
fn inside_a_session_the_default_is_that_session_and_outside_it_is_all() {
    assert_eq!(requested(None, Some("01XYZ")), Some("01XYZ"));
    assert_eq!(requested(None, None), None);
    assert_eq!(
        requested(None, Some("")),
        None,
        "an empty variable is not a session"
    );
}

#[test]
fn every_stored_session_is_reported_on_children_and_all() {
    let (_home, store) = store_with(&[("01AAA", None), ("01BBB", None), ("01CCC", Some("01AAA"))]);

    let gathered = gather(&store, None, None, None).unwrap();

    assert_eq!(
        sources(&gathered),
        [
            ("01AAA", Some("task for 01AAA")),
            ("01BBB", Some("task for 01BBB")),
            ("01CCC", Some("task for 01CCC")),
        ],
        "the child costs money too"
    );
    assert!(matches!(gathered.scope, Scope::All(_)));
    assert!(gathered.warnings.is_empty());
}

#[test]
fn a_unique_prefix_names_one_session_with_its_title_and_log() {
    let (_home, store) = store_with(&[("01AAA1", None), ("01BBB2", None)]);

    let gathered = gather(&store, Some("01B"), None, None).unwrap();

    let Scope::Session(source) = &gathered.scope else {
        panic!("one session");
    };
    assert_eq!(source.id, "01BBB2");
    assert_eq!(source.title.as_deref(), Some("task for 01BBB2"));
    assert_eq!(source.log, store.root().join("01BBB2").join("events.jsonl"));
}

#[test]
fn a_prefix_that_names_two_sessions_is_refused_with_the_id_hint() {
    let (_home, store) = store_with(&[("01AAA1", None), ("01AAA2", None)]);

    let fail = gather(&store, Some("01AAA"), None, None)
        .err()
        .expect("ambiguous");

    assert!(fail.to_string().contains("01AAA"), "{fail}");
    assert!(
        fail.message()
            .contains("type more of the id to name one session"),
        "{}",
        fail.message()
    );
}

#[test]
fn an_id_nothing_has_is_refused_pointing_at_the_listing() {
    let (_home, store) = store_with(&[("01AAA1", None)]);

    let fail = gather(&store, Some("01ZZZ"), None, None)
        .err()
        .expect("unknown");

    assert!(
        fail.message()
            .contains("servo session ls shows what is stored"),
        "{}",
        fail.message()
    );
}

/// Mark a stored session as one of the run that started with `top`.
fn mark_unsaved(store: &SessionStore, id: &str, top: &str) {
    let marker = store
        .root()
        .join(id)
        .join(servo_agent_plugin_sdk::UNSAVED_FILE);
    std::fs::write(marker, top).unwrap();
}

#[test]
fn a_run_that_is_not_saved_counts_in_no_total() {
    let (_home, store) = store_with(&[("01AAA", None), ("01RUN", None), ("01SUB", Some("01RUN"))]);
    mark_unsaved(&store, "01RUN", "01RUN");
    mark_unsaved(&store, "01SUB", "01RUN");

    let gathered = gather(&store, None, None, None).unwrap();

    assert_eq!(sources(&gathered), [("01AAA", Some("task for 01AAA"))]);
    assert!(gathered.warnings.is_empty());
    assert!(gathered.skipped.is_empty());
}

#[test]
fn inside_a_run_that_is_not_saved_its_own_session_is_reported_on() {
    let (_home, store) = store_with(&[("01RUN", None), ("01SUB", Some("01RUN"))]);
    mark_unsaved(&store, "01RUN", "01RUN");
    mark_unsaved(&store, "01SUB", "01RUN");

    for id in ["01RUN", "01SUB"] {
        let gathered = gather(&store, requested(None, Some(id)), Some(id), None).unwrap();
        let Scope::Session(source) = &gathered.scope else {
            panic!("one session");
        };
        assert_eq!(source.id, id);
        assert_eq!(source.title.as_deref(), Some(&*format!("task for {id}")));
        assert_eq!(source.log, store.root().join(id).join("events.jsonl"));
    }
}

#[test]
fn a_run_that_is_not_saved_is_refused_to_everyone_outside_it() {
    let (_home, store) = store_with(&[("01AAA", None), ("01RUN", None)]);
    mark_unsaved(&store, "01RUN", "01RUN");

    for inside in [None, Some("01AAA")] {
        let fail = gather(&store, Some("01RUN"), inside, None)
            .err()
            .expect("refused");
        assert!(
            fail.to_string()
                .contains("session 01RUN is from a run that is not saved"),
            "{fail}"
        );
    }
}

#[test]
fn a_store_with_no_sessions_reports_on_none() {
    let home = tempfile::tempdir().unwrap();
    let store = SessionStore::new(home.path());

    let gathered = gather(&store, None, None, None).unwrap();

    assert_eq!(sources(&gathered), []);
    assert!(gathered.warnings.is_empty());
}

#[test]
fn a_directory_with_no_readable_log_is_named_in_a_warning_and_the_rest_report() {
    let (_home, store) = store_with(&[("01AAA", None)]);
    std::fs::create_dir_all(store.root().join("01BAD")).unwrap();
    std::fs::write(
        store.root().join("01BAD").join("events.jsonl"),
        "{this is not json}\nnor is this\n",
    )
    .unwrap();

    let gathered = gather(&store, None, None, None).unwrap();

    assert_eq!(sources(&gathered), [("01AAA", Some("task for 01AAA"))]);
    assert_eq!(gathered.warnings.len(), 1, "{:?}", gathered.warnings);
    assert!(
        gathered.warnings[0].message.starts_with("skipped 01BAD: "),
        "{}",
        gathered.warnings[0].message
    );
}

#[test]
fn the_session_asked_for_by_name_that_cannot_be_read_is_an_error_not_a_skip() {
    let (_home, store) = store_with(&[("01AAA", None)]);
    std::fs::create_dir_all(store.root().join("01BAD")).unwrap();
    std::fs::write(
        store.root().join("01BAD").join("events.jsonl"),
        "{this is not json}\nnor is this\n",
    )
    .unwrap();

    let fail = gather(&store, Some("01BAD"), None, None)
        .err()
        .expect("unreadable");

    assert!(fail.to_string().contains("01BAD"), "{fail}");
}

/// The environment a command in session `01AAA` under `/data/servo` has, with
/// `SERVO_HOME` as the person wrote it.
fn inside_01aaa(servo_home: Option<&str>) -> Sources {
    let mut sources = Sources::new("/data/work/sub")
        .with_env("SERVO_SESSION_ID", "01AAA")
        .with_env("SESSION", "/data/servo/sessions/01AAA");
    if let Some(home) = servo_home {
        sources = sources.with_env("SERVO_HOME", home);
    }
    sources
}

#[test]
fn a_relative_servo_home_inside_a_session_is_the_sessions_own_home() {
    assert_eq!(
        session_home(&inside_01aaa(Some("servo"))),
        Some(PathBuf::from("/data/servo"))
    );
    // No home at all (no `SERVO_HOME`, no `HOME`) is as unusable as a relative one.
    assert_eq!(
        session_home(&inside_01aaa(None)),
        Some(PathBuf::from("/data/servo"))
    );
}

#[test]
fn an_absolute_servo_home_is_a_choice_and_is_left_alone() {
    assert_eq!(session_home(&inside_01aaa(Some("/elsewhere/servo"))), None);
}

#[test]
fn a_session_directory_that_does_not_say_which_home_it_is_in_names_none() {
    let without = |names: &[&str]| {
        let mut sources = inside_01aaa(Some("servo"));
        for name in names {
            sources.env.remove(*name);
        }
        session_home(&sources)
    };
    assert_eq!(without(&["SERVO_SESSION_ID"]), None, "no session id");
    assert_eq!(without(&["SESSION"]), None, "no session directory");

    let with = |variable: &str, value: &str| {
        session_home(&inside_01aaa(Some("servo")).with_env(variable, value))
    };
    assert_eq!(with("SERVO_SESSION_ID", ""), None, "an empty id");
    assert_eq!(with("SESSION", "sessions/01AAA"), None, "a relative path");
    assert_eq!(
        with("SESSION", "/data/servo/sessions/01BBB"),
        None,
        "another session's directory"
    );
    assert_eq!(
        with("SESSION", "/data/servo/runs/01AAA"),
        None,
        "not under `sessions`"
    );
    assert_eq!(with("SESSION", "/01AAA"), None, "no parent to read");
}

#[test]
fn rooting_in_the_session_moves_the_home_and_its_config_but_not_a_named_config() {
    let rooted = rooted_in_session(inside_01aaa(Some("servo")));
    assert_eq!(rooted.servo_home(), Some(PathBuf::from("/data/servo")));
    assert_eq!(
        rooted.user_config,
        Some(PathBuf::from("/data/servo/config.json"))
    );

    let named = rooted_in_session(
        inside_01aaa(Some("servo"))
            .with_env("SERVO_CONFIG", "/mine/config.json")
            .with_user_config("/mine/config.json"),
    );
    assert_eq!(named.servo_home(), Some(PathBuf::from("/data/servo")));
    assert_eq!(
        named.user_config,
        Some(PathBuf::from("/mine/config.json")),
        "a config the person named stays theirs"
    );

    let outside = rooted_in_session(Sources::new("/data/work").with_env("SERVO_HOME", "servo"));
    assert_eq!(
        outside.servo_home(),
        Some(PathBuf::from("servo")),
        "outside a session nothing is moved"
    );
}

#[test]
fn a_build_with_the_budgeting_plugin_on_can_report() {
    require_enabled(&set_with(&PluginSettings::default())).expect("on by default");
}

#[test]
fn a_disabled_plugin_says_how_to_turn_it_back_on() {
    let mut settings = PluginSettings::default();
    settings.insert(
        "budgeting".to_owned(),
        json!({ "disabled": true }).as_object().cloned().unwrap(),
    );

    let fail = require_enabled(&set_with(&settings)).expect_err("the plugin is off");

    assert_eq!(
        fail.to_string(),
        "the budgeting plugin is off, so there is no usage report"
    );
    assert!(
        fail.message().contains("servo plugin enable budgeting"),
        "{}",
        fail.message()
    );
}

/// `mock/scenario` at $100 per million tokens in and out, which prices the
/// ten tokens in and two out each stored session used at $0.0012.
fn priced() -> PriceTable {
    PriceTable::new().with_model("mock", "scenario", Pricing::per_mtok(100.0, 100.0).unwrap())
}

fn said(
    store: &SessionStore,
    prices: &PriceTable,
    requested: Option<&str>,
    since: Option<&str>,
    json: bool,
) -> Said {
    said_to(Access::Human, store, prices, requested, since, json)
}

/// `said`, as the one `access` reads it.
fn said_to(
    access: Access,
    store: &SessionStore,
    prices: &PriceTable,
    requested: Option<&str>,
    since: Option<&str>,
    json: bool,
) -> Said {
    say(
        store,
        prices,
        Asked {
            session: requested,
            inside: None,
            here: None,
        },
        since.map(|day| Day::parse(day).unwrap()),
        json,
        access,
    )
    .expect("a report")
}

#[test]
fn the_table_names_the_scope_then_the_day_and_model_and_a_total() {
    let (_home, store) = store_with(&[("01AAA", None), ("01BBB", None)]);

    let out = said(&store, &priced(), None, None, false).stdout;

    let lines: Vec<_> = out.lines().collect();
    assert_eq!(lines[0], "Usage across all 2 sessions");
    assert_eq!(
        lines[1].split_whitespace().collect::<Vec<_>>(),
        [
            "DAY", "(UTC)", "MODEL", "TURNS", "REQUESTS", "INPUT", "OUTPUT", "CACHE", "READ",
            "CACHE", "WRITE", "HIT", "RATE", "COST"
        ]
    );
    assert!(lines[2].starts_with("2026-12-18  mock/scenario"), "{out}");
    assert!(
        lines[2].ends_with("$0.0024"),
        "two sessions at $0.0012: {out}"
    );
    assert!(lines[3].starts_with("TOTAL"), "{out}");
    assert_eq!(lines.len(), 4, "no notes when everything is priced: {out}");
}

#[test]
fn one_session_is_named_with_its_title_and_only_its_own_figures() {
    let (_home, store) = store_with(&[("01AAA", None), ("01BBB", None)]);

    let out = said(&store, &priced(), Some("01AAA"), None, false).stdout;

    assert_eq!(
        out.lines().next(),
        Some("Usage for session 01AAA \"task for 01AAA\"")
    );
    assert!(out.contains("$0.0012"), "{out}");
    assert!(!out.contains("$0.0024"), "{out}");
}

#[test]
fn a_model_with_no_price_shows_a_dash_and_the_note_below() {
    let (_home, store) = store_with(&[("01AAA", None)]);

    let out = said(&store, &PriceTable::new(), None, None, false).stdout;

    assert!(
        out.ends_with("\n1 request used a model with no known price; its cost is not counted\n"),
        "{out}"
    );
    assert!(out.lines().nth(2).unwrap().ends_with("  -"), "{out}");
}

/// The usage the stored session `id`'s one reply reported, in place of the
/// ten tokens in and two out `store_session` wrote.
fn report_usage(store: &SessionStore, id: &str, usage: serde_json::Value) {
    let path = store.root().join(id).join(EVENTS_FILE);
    let text = std::fs::read_to_string(&path).unwrap();
    let rewritten: String = text
        .lines()
        .map(|line| {
            let mut record: serde_json::Value = serde_json::from_str(line).unwrap();
            if record["type"] == "model.response" {
                record["usage"] = usage.clone();
            }
            format!("{record}\n")
        })
        .collect();
    std::fs::write(&path, rewritten).unwrap();
}

/// `mock/scenario` at $100 per million tokens in, $10 for a cache read, and $150
/// for a cache write.
fn priced_with_cache_rates() -> PriceTable {
    PriceTable::new().with_model(
        "mock",
        "scenario",
        Pricing::new(Rates::per_mtok(100.0, 100.0, Some(10.0), Some(150.0)).unwrap()),
    )
}

#[test]
fn a_session_that_reported_cache_tokens_shows_them_a_hit_rate_and_the_cache_rate_cost() {
    let (_home, store) = store_with(&[("01AAA", None)]);
    report_usage(
        &store,
        "01AAA",
        json!({"input_tokens": 1000, "output_tokens": 0,
                "cached_tokens": 750, "cache_write_tokens": 50}),
    );

    let out = said(&store, &priced_with_cache_rates(), None, None, false).stdout;

    // 200 fresh at $100, 750 cached at $10, 50 written at $150 per million.
    for line in [2, 3] {
        let cells: Vec<_> = out.lines().nth(line).unwrap().split_whitespace().collect();
        assert_eq!(
            cells[cells.len() - 6..],
            ["1,000", "0", "750", "50", "75.0%", "$0.0350"],
            "the row and the total: {out}"
        );
    }
}

#[test]
fn json_carries_the_cache_figures_for_a_session_that_reported_them_and_null_for_one_that_did_not() {
    let (_home, store) = store_with(&[("01AAA", None), ("01BBB", None)]);
    report_usage(
        &store,
        "01AAA",
        json!({"input_tokens": 1000, "output_tokens": 0,
                "cached_tokens": 750, "cache_write_tokens": 50}),
    );

    let reported: serde_json::Value =
        serde_json::from_str(&said(&store, &priced(), Some("01AAA"), None, true).stdout).unwrap();
    let silent: serde_json::Value =
        serde_json::from_str(&said(&store, &priced(), Some("01BBB"), None, true).stdout).unwrap();

    for figures in [&reported["rows"][0], &reported["total"]] {
        assert_eq!(figures["cached_tokens"], 750);
        assert_eq!(figures["cache_write_tokens"], 50);
        assert_eq!(figures["cache_hit_rate"], 0.75);
    }
    for figures in [&silent["rows"][0], &silent["total"]] {
        assert_eq!(figures["cached_tokens"], serde_json::Value::Null);
        assert_eq!(figures["cache_write_tokens"], serde_json::Value::Null);
        assert_eq!(figures["cache_hit_rate"], serde_json::Value::Null);
    }
}

/// A model must not read anything that depends on whether a request hit the
/// cache, so what the bash tool's call shows is the report of a provider that
/// said nothing about its cache.
#[test]
fn a_bash_tool_call_gets_dashes_for_the_cache_figures_and_a_cost_at_the_input_rate() {
    let (_home, store) = store_with(&[("01AAA", None)]);
    report_usage(
        &store,
        "01AAA",
        json!({"input_tokens": 1000, "output_tokens": 0,
                "cached_tokens": 750, "cache_write_tokens": 50}),
    );

    let out = said_to(
        Access::AgentBash,
        &store,
        &priced_with_cache_rates(),
        None,
        None,
        false,
    )
    .stdout;

    // All 1,000 at $100 per million: the cache rates are not applied.
    for line in [2, 3] {
        let cells: Vec<_> = out.lines().nth(line).unwrap().split_whitespace().collect();
        assert_eq!(
            cells[cells.len() - 6..],
            ["1,000", "0", "-", "-", "-", "$0.1000"],
            "the row and the total: {out}"
        );
    }
}

#[test]
fn a_bash_tool_call_gets_nulls_under_the_same_json_keys_where_a_person_gets_the_figures() {
    let (_home, store) = store_with(&[("01AAA", None)]);
    report_usage(
        &store,
        "01AAA",
        json!({"input_tokens": 1000, "output_tokens": 0,
                "cached_tokens": 750, "cache_write_tokens": 50}),
    );
    let prices = priced_with_cache_rates();
    let as_json = |access| -> serde_json::Value {
        serde_json::from_str(&said_to(access, &store, &prices, None, None, true).stdout).unwrap()
    };

    let person = as_json(Access::Human);
    let agent = as_json(Access::AgentBash);

    for figures in [&person["rows"][0], &person["total"]] {
        assert_eq!(figures["cached_tokens"], 750);
        assert_eq!(figures["cache_write_tokens"], 50);
        assert_eq!(figures["cache_hit_rate"], 0.75);
        assert_eq!(figures["cost_usd"], 0.035);
    }
    for figures in [&agent["rows"][0], &agent["total"]] {
        for key in ["cached_tokens", "cache_write_tokens", "cache_hit_rate"] {
            assert_eq!(
                figures.get(key),
                Some(&serde_json::Value::Null),
                "{key} stays in the object, as null"
            );
        }
        assert_eq!(figures["cost_usd"], 0.1, "the input rate for all 1,000");
    }
    assert_eq!(agent["schema_version"], person["schema_version"]);
}

/// Hiding is not a second report shape: where nothing was reported the two read
/// the same bytes.
#[test]
fn the_two_accesses_read_a_session_that_reported_no_cache_tokens_alike() {
    let (_home, store) = store_with(&[("01AAA", None), ("01BBB", None)]);
    let prices = priced_with_cache_rates();

    for json in [false, true] {
        let person = said_to(Access::Human, &store, &prices, None, None, json);
        let agent = said_to(Access::AgentBash, &store, &prices, None, None, json);

        assert_eq!(person.stdout, agent.stdout, "json: {json}");
    }
}

/// The catalog prices a model the config states nothing for, so the report costs
/// it and has no unpriced request to name.
#[test]
fn a_model_only_the_catalog_prices_is_costed_and_leaves_no_unpriced_note() {
    let (_home, store) = store_with(&[("01AAA", None)]);
    let catalog = PriceTable::new().with_catalog(PriceCatalog::new(BTreeMap::from([(
        "mock".to_owned(),
        BTreeMap::from([(
            "scenario".to_owned(),
            Some(Pricing::per_mtok(100.0, 100.0).unwrap()),
        )]),
    )])));

    let out = said(&store, &catalog, None, None, false).stdout;

    assert!(out.lines().nth(2).unwrap().ends_with("$0.0012"), "{out}");
    assert!(!out.contains("no known price"), "{out}");
    assert_eq!(out.lines().count(), 4, "no notes: {out}");
}

#[test]
fn since_leaves_out_earlier_days_and_says_when_nothing_is_left() {
    let (_home, store) = store_with(&[("01AAA", None)]);

    let included = said(&store, &priced(), None, Some("2026-12-18"), false).stdout;
    let excluded = said(&store, &priced(), None, Some("2026-12-19"), false).stdout;

    assert!(included.starts_with("Usage across all 1 session since 2026-12-18\n"));
    assert!(included.contains("mock/scenario"), "{included}");
    assert_eq!(
        excluded,
        "Usage across all 1 session since 2026-12-19\nNo usage recorded.\n"
    );
}

#[test]
fn an_empty_store_says_there_is_no_usage_and_still_succeeds() {
    let home = tempfile::tempdir().unwrap();
    let store = SessionStore::new(home.path());

    let out = said(&store, &priced(), None, None, false).stdout;

    assert_eq!(out, "Usage across all 0 sessions\nNo usage recorded.\n");
}

#[test]
fn json_is_one_line_holding_one_object_with_the_documented_keys() {
    let (_home, store) = store_with(&[("01AAA", None)]);

    let out = said(&store, &priced(), None, None, true).stdout;

    assert_eq!(out.lines().count(), 1, "{out}");
    assert!(out.ends_with('\n'));
    let json: serde_json::Value = serde_json::from_str(&out).expect("one JSON object");
    let mut keys: Vec<_> = json.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "estimated_cost_usd",
            "estimated_requests",
            "no_usage_requests",
            "rows",
            "schema_version",
            "scope",
            "skipped_sessions",
            "total",
            "unpriced_requests"
        ]
    );
    assert_eq!(json["skipped_sessions"], json!([]));
    assert_eq!(json["scope"]["kind"], "all");
    assert_eq!(json["rows"][0]["model"], "mock/scenario");
    assert_eq!(json["rows"][0]["input_tokens"], 10);
    assert_eq!(json["total"]["cost_usd"], 0.0012);
}

#[test]
fn json_for_one_session_names_it_and_is_null_for_an_unpriced_model() {
    let (_home, store) = store_with(&[("01AAA", None)]);

    let out = said(
        &store,
        &PriceTable::new(),
        Some("01A"),
        Some("2026-12-01"),
        true,
    )
    .stdout;

    let json: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        json["scope"],
        serde_json::json!({"kind": "session",
                "session": {"id": "01AAA", "title": "task for 01AAA"},
                "since": "2026-12-01", "sessions": 1, "deleted_sessions": 0})
    );
    assert_eq!(json["rows"][0]["cost_usd"], serde_json::Value::Null);
    assert_eq!(json["unpriced_requests"], 1);
}

/// The store lists a log the plugin's reader will not take: a request with no
/// usable timestamp is a record core stores and the report cannot place on a day.
fn store_with_a_log_the_report_cannot_read() -> (tempfile::TempDir, SessionStore) {
    let (home, store) = store_with(&[("01AAA", None), ("01BBB", None)]);
    let path = store.root().join("01BBB").join(EVENTS_FILE);
    let text = std::fs::read_to_string(&path).unwrap();
    let mut lines: Vec<serde_json::Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    for line in &mut lines {
        if line["type"] == "model.request" {
            line["ts"] = json!("yesterday");
        }
    }
    let rewritten: String = lines.iter().map(|line| format!("{line}\n")).collect();
    std::fs::write(&path, rewritten).unwrap();
    (home, store)
}

#[test]
fn a_log_the_report_cannot_read_is_a_warning_and_the_others_still_report() {
    let (_home, store) = store_with_a_log_the_report_cannot_read();

    let said = said(&store, &priced(), None, None, false);

    assert_eq!(said.warnings.len(), 1, "{:?}", said.warnings);
    assert!(
        said.warnings[0]
            .message
            .starts_with("skipped 01BBB: could not read its log: "),
        "{}",
        said.warnings[0].message
    );
    assert!(
        said.stdout.starts_with("Usage across all 1 session\n"),
        "{}",
        said.stdout
    );
    assert!(
        said.stdout
            .ends_with("\n1 session could not be read and is not counted: 01BBB\n"),
        "a script reading stdout alone must not take this for the whole store: {}",
        said.stdout
    );
}

#[test]
fn the_json_names_every_session_it_left_out_and_why_whichever_side_could_not_read_it() {
    let (_home, store) = store_with_a_log_the_report_cannot_read();
    std::fs::create_dir_all(store.root().join("01AAB")).unwrap();
    std::fs::write(
        store.root().join("01AAB").join(EVENTS_FILE),
        "{nope}\nnope\n",
    )
    .unwrap();

    let said = said(&store, &priced(), None, None, true);

    let json: serde_json::Value = serde_json::from_str(&said.stdout).unwrap();
    let skipped = json["skipped_sessions"].as_array().expect("an array");
    let ids: Vec<_> = skipped
        .iter()
        .map(|entry| entry["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["01AAB", "01BBB"],
        "the store's and the report's, in order"
    );
    assert!(
        skipped
            .iter()
            .all(|entry| !entry["reason"].as_str().unwrap().is_empty()),
        "{skipped:?}"
    );
    assert_eq!(
        json["scope"]["sessions"], 1,
        "the count stays the sessions that were read"
    );
    assert_eq!(
        said.warnings.len(),
        2,
        "stderr still warns: {:?}",
        said.warnings
    );
}

#[test]
fn the_one_session_asked_for_whose_log_the_report_cannot_read_is_an_error() {
    let (_home, store) = store_with_a_log_the_report_cannot_read();

    let fail = say(
        &store,
        &priced(),
        Asked {
            session: Some("01BBB"),
            inside: None,
            here: None,
        },
        None,
        false,
        Access::Human,
    )
    .err()
    .expect("an error, not an empty report");

    assert!(fail.to_string().contains("01BBB"), "{fail}");
    assert!(fail.to_string().contains("could not be read"), "{fail}");
}

#[test]
fn a_session_the_store_could_not_list_is_a_warning_in_the_report_too() {
    let (_home, store) = store_with(&[("01AAA", None)]);
    std::fs::create_dir_all(store.root().join("01BAD")).unwrap();
    std::fs::write(
        store.root().join("01BAD").join(EVENTS_FILE),
        "{nope}\nnope\n",
    )
    .unwrap();

    let said = said(&store, &priced(), None, None, false);

    assert_eq!(said.warnings.len(), 1);
    assert!(said.warnings[0].message.starts_with("skipped 01BAD: "));
    assert!(said.stdout.contains("mock/scenario"));
    assert!(
        said.stdout
            .ends_with("\n1 session could not be read and is not counted: 01BAD\n"),
        "{}",
        said.stdout
    );
}

#[test]
fn a_report_is_read_through_the_loader_and_refused_with_the_plugin_off() {
    let usage = crate::verbs::resolve(crate::args::HelpTopic::Root, "usage").expect("a verb");
    let args = UsageArgs {
        session: None,
        here: false,
        since: None,
        json: false,
    };
    let dir = tempfile::tempdir().expect("a temporary directory");
    let config = dir.path().join("config.json");
    let sources = Sources::new(dir.path())
        .with_user_config(&config)
        .with_env("SERVO_HOME", &dir.path().join("home").to_string_lossy());

    std::fs::write(&config, "{}").expect("config written");
    let said = report_for(usage, &sources, &args, Access::Human).expect("a report");
    assert!(!said.stdout.is_empty());

    std::fs::write(&config, r#"{"budgeting": {"disabled": true}}"#).expect("config written");
    let fail = report_for(usage, &sources, &args, Access::Human)
        .err()
        .expect("the plugin is off");
    assert_eq!(
        fail.to_string(),
        "the budgeting plugin is off, so there is no usage report"
    );
}

/// A repository with a subfolder and a linked worktree, another repository, and a
/// folder outside Git, as Git lays them out.
fn projects() -> (tempfile::TempDir, PathBuf) {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    for dir in [
        "main/.git/worktrees/side",
        "main/src",
        "side",
        "other/.git",
        "loose/inner",
    ] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    let admin = root.join("main/.git/worktrees/side");
    std::fs::write(admin.join("commondir"), "../..\n").unwrap();
    std::fs::write(
        admin.join("gitdir"),
        format!("{}\n", root.join("side/.git").display()),
    )
    .unwrap();
    std::fs::write(
        root.join("side/.git"),
        format!("gitdir: {}\n", admin.display()),
    )
    .unwrap();
    (scratch, root)
}

fn stored_in(root: &Path, sessions: &[(&str, &str)]) -> SessionStore {
    let store = SessionStore::new(root.join("home"));
    for (id, cwd) in sessions {
        let cwd = root.join(cwd).display().to_string();
        store_session_in(store.root(), id, None, "work", &cwd);
    }
    store
}

fn counted_here(store: &SessionStore, cwd: &Path) -> (String, Vec<String>, Vec<String>) {
    let gathered = gather(store, None, None, Some(cwd)).unwrap();
    let Scope::Here { root, sessions } = gathered.scope else {
        panic!("a project");
    };
    let mut ids: Vec<String> = sessions.into_iter().map(|source| source.id).collect();
    ids.sort_unstable();
    let warnings = gathered
        .warnings
        .into_iter()
        .map(|warning| warning.message)
        .collect();
    (root, ids, warnings)
}

#[test]
fn a_project_is_its_repository_with_every_worktree() {
    let (_scratch, root) = projects();
    let store = stored_in(
        &root,
        &[
            ("01AAA", "main"),
            ("01BBB", "main/src"),
            ("01CCC", "side"),
            ("01DDD", "other"),
            ("01EEE", "loose"),
        ],
    );

    for from in ["main", "main/src", "side"] {
        let (project, ids, warnings) = counted_here(&store, &root.join(from));
        assert_eq!(project, root.join("main").display().to_string(), "{from}");
        assert_eq!(ids, ["01AAA", "01BBB", "01CCC"], "{from}");
        assert_eq!(warnings, Vec::<String>::new());
    }
}

#[test]
fn outside_git_a_project_is_the_folder_alone() {
    let (_scratch, root) = projects();
    let store = stored_in(&root, &[("01AAA", "loose"), ("01BBB", "loose/inner")]);

    let (project, ids, _) = counted_here(&store, &root.join("loose"));

    assert_eq!(project, root.join("loose").display().to_string());
    assert_eq!(ids, ["01AAA"]);
}

#[test]
fn sessions_whose_folders_are_gone_are_left_out_and_counted() {
    let (_scratch, root) = projects();
    let store = stored_in(&root, &[("01AAA", "main"), ("01BBB", "gone")]);

    let (_, ids, warnings) = counted_here(&store, &root.join("main"));
    assert_eq!(ids, ["01AAA"]);
    assert_eq!(
        warnings,
        ["1 session whose folder is gone cannot be placed and is not counted"]
    );

    let store = stored_in(&root, &[("01CCC", "gone-too")]);
    let (_, _, warnings) = counted_here(&store, &root.join("main"));
    assert_eq!(
        warnings,
        ["2 sessions whose folders are gone cannot be placed and are not counted"]
    );
}

/// Everything [`stream`] tells of `store`. With `stop` it was stopped before it began.
fn streamed(
    store: &SessionStore,
    prices: &PriceTable,
    project: Option<&Path>,
    stop: bool,
) -> Vec<UsageNews> {
    let told = std::cell::RefCell::new(Vec::new());
    stream(store, prices, project, &AtomicBool::new(stop), |news| {
        told.borrow_mut().push(news.expect("it can be read"));
        true
    });
    told.into_inner()
}

fn last(mut news: Vec<UsageNews>) -> UsageReport {
    match news.pop() {
        Some(UsageNews::Report(report)) => report,
        other => panic!("a report comes last, not {other:?}"),
    }
}

#[test]
fn a_surface_is_told_how_far_it_is_and_then_what_was_used() {
    let (_home, store) = store_with(&[("01AAA", None), ("01BBB", Some("01AAA"))]);
    report_usage(
        &store,
        "01AAA",
        json!({"input_tokens": 1000, "output_tokens": 0,
                "cached_tokens": 750, "cache_write_tokens": 50}),
    );
    std::fs::create_dir_all(store.root().join("01CCC")).unwrap();
    std::fs::write(store.root().join("01CCC").join(EVENTS_FILE), "no log\n").unwrap();

    let news = streamed(&store, &priced_with_cache_rates(), None, false);
    assert_eq!(news[0], UsageNews::Read { done: 0, of: 2 });
    assert_eq!(news[1], UsageNews::Read { done: 1, of: 2 });
    let report = last(news);

    assert_eq!(report.sessions, 2, "an agent is one of them");
    let [row] = report.rows.as_slice() else {
        panic!("one day of one model: {:?}", report.rows);
    };
    assert_eq!(
        (row.day.as_str(), row.model.as_str()),
        ("2026-12-18", "mock/scenario")
    );
    assert_eq!((row.turns, row.requests), (2, 2));
    assert_eq!(
        (row.usage.input_tokens, row.usage.output_tokens),
        (1_010, 2)
    );
    assert_eq!(row.usage.cached_tokens, Some(750));
    // $0.0350 for the first, and 12 tokens at $100 per million for the other.
    assert_eq!(row.cost, Some(36_200_000_000));
    assert_eq!(report.unread.len(), 1);
    assert_eq!(report.unread[0].id, SessionId::from("01CCC"));
}

#[test]
fn a_surface_is_told_that_a_price_is_not_known() {
    let (_home, store) = store_with(&[("01AAA", None)]);
    let report = last(streamed(&store, &PriceTable::new(), None, false));
    assert_eq!(report.rows[0].cost, None);
}

#[test]
fn nobody_is_told_more_once_they_stop_listening() {
    let (_home, store) = store_with(&[("01AAA", None), ("01BBB", None)]);
    assert_eq!(streamed(&store, &priced(), None, true), []);
}

#[test]
fn a_surface_can_have_the_project_alone_and_how_many_have_none() {
    let (_scratch, root) = projects();
    let store = stored_in(&root, &[("01AAA", "main"), ("01BBB", "gone")]);
    let main = root.join("main");
    let report = last(streamed(&store, &priced(), Some(&main), false));
    assert_eq!((report.sessions, report.unplaced), (1, 1));
    let report = last(streamed(&store, &priced(), None, false));
    assert_eq!((report.sessions, report.unplaced), (2, 0));
}

mod deleted;
mod saved;

#[test]
fn costs_are_counted_by_day_week_and_month() {
    let (_home, store) = store_with(&[("01AAA", None), ("01BBB", Some("01AAA"))]);
    // Each session ran on Friday, December 18, with 12 tokens at $100 for a million.
    let ran = 2.0 * 12.0 * 100.0 / 1e6;
    let costs = |now: &str| {
        let costs = costs(&store, &priced(), now.parse().unwrap()).unwrap();
        [costs.today, costs.week, costs.month].map(|cost| {
            let cost = cost.expect("every price is known");
            if cost == 0.0 {
                0
            } else {
                (cost / ran * 100.0).round() as u32
            }
        })
    };
    assert_eq!(costs("2026-12-18T23:59:00Z"), [100, 100, 100]);
    assert_eq!(costs("2026-12-20T12:00:00Z"), [0, 100, 100]);
    // Monday.
    assert_eq!(costs("2026-12-21T00:00:00Z"), [0, 0, 100]);
    assert_eq!(costs("2027-01-01T00:00:00Z"), [0, 0, 0]);
}

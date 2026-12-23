use std::path::Path;

use servo_agent_sdk::SessionView;
use servo_agent_sdk::host::SessionState;
use servo_agent_sdk::protocol::{FinishReason, ModelReply, ModelRequest, SessionId, TurnId, Usage};
use servo_agent_sdk::{
    Contributions, HookPoint, HostContext, ModelRef, ModelRequestAnswer, ModelRequestHook,
    ModelRequestInput, ModelResponseHook, ModelResponseInput, PriceTable, Pricing, SessionCtx,
    StopKind, TurnStartAnswer, TurnStartHook, TurnStartInput,
};

use super::*;
use crate::ledger::fixtures::Log;

const RAISE: &str = "raise or remove the limit under budgeting.limits in your config, then \
                     resume the session with servo run -r";

/// The stop a limit that was reached answers with.
fn reached_turn(reason: &str) -> TurnStartAnswer {
    TurnStartAnswer::stop_for(StopKind::new(StopKind::LIMIT), reason, RAISE)
}

fn reached_request(reason: &str) -> ModelRequestAnswer {
    ModelRequestAnswer::stop_for(StopKind::new(StopKind::LIMIT), reason, RAISE)
}

fn registered_in(settings: serde_json::Value, host: HostContext) -> Result<Contributions> {
    let serde_json::Value::Object(map) = settings else {
        panic!("settings are an object");
    };
    let mut registry = Registry::new(PLUGIN_ID);
    futures::FutureExt::now_or_never(
        plugin().register(&mut registry, &PluginConfig::new(map).with_host(host)),
    )
    .expect("registration waits on nothing")?;
    Ok(registry.into_contributions())
}

fn registered(settings: serde_json::Value) -> Result<Contributions> {
    registered_in(settings, HostContext::new())
}

#[test]
fn the_manifest_names_the_plugin_and_leaves_the_hook_timeout_to_the_host() {
    let manifest = plugin().manifest();
    assert_eq!(manifest.id, "budgeting");
    assert_eq!(manifest.id, PLUGIN_ID);
    // The seed read is synchronous, so no timeout, long or short, can interrupt
    // it; a longer one would only look like it covered the read.
    assert_eq!(manifest.hook_timeout_s, None, "the host default applies");
    assert!(Manifest::is_valid_id(&manifest.id));
    assert!(
        manifest.description.split_whitespace().count() < 60,
        "a summary is an index line"
    );
}

#[test]
fn with_no_limit_configured_it_registers_only_the_reply_recorder() {
    for settings in [
        serde_json::json!({}),
        serde_json::json!({"limits": {}}),
        serde_json::json!({"predictive_stopping": false}),
        serde_json::json!({"limits": {"turns": null}}),
    ] {
        let contributions = registered(settings.clone()).expect("registers");
        let hooks: Vec<(HookPoint, servo_agent_sdk::HookPhase)> = contributions
            .hooks()
            .iter()
            .map(|registered| (registered.point(), registered.phase()))
            .collect();
        assert_eq!(
            hooks,
            [(HookPoint::ModelResponse, servo_agent_sdk::HookPhase::Normal)],
            "{settings}"
        );
    }
}

#[test]
fn any_limits_add_exactly_the_turn_request_and_reply_hooks_with_the_request_gate_late() {
    for settings in [
        serde_json::json!({"limits": {"requests": 5}}),
        serde_json::json!({
            "limits": {"turns": 10, "requests": 200, "tokens": 2_000_000, "cost": 5.0},
            "predictive_stopping": false,
        }),
    ] {
        let contributions = registered(settings.clone()).expect("registers");

        let hooks: Vec<(HookPoint, servo_agent_sdk::HookPhase)> = contributions
            .hooks()
            .iter()
            .map(|registered| (registered.point(), registered.phase()))
            .collect();
        assert_eq!(
            hooks,
            [
                (HookPoint::TurnStart, servo_agent_sdk::HookPhase::Normal),
                (HookPoint::ModelRequest, servo_agent_sdk::HookPhase::Late),
                (HookPoint::ModelResponse, servo_agent_sdk::HookPhase::Normal),
            ],
            "{settings}"
        );
        assert!(
            contributions
                .hooks()
                .iter()
                .all(|hook| hook.plugin() == "budgeting"),
            "{settings}"
        );
        assert!(contributions.warnings().is_empty(), "{settings}");
    }
}

#[test]
fn a_reminder_stops_the_plugin_registering_as_an_unknown_setting() {
    for settings in [
        serde_json::json!({"limits": {"requests": 40}, "reminder": {"every": 5}}),
        serde_json::json!({"limits": {"requests": 40}, "reminder": {}}),
        serde_json::json!({"reminder": {}}),
    ] {
        let error = registered(settings.clone()).unwrap_err();
        assert!(
            error.to_string().contains("unknown field `reminder`"),
            "{settings}: {error}"
        );
    }
}

/// What core lets a trusted project write over a user's `true` has to register.
#[test]
fn a_null_predictive_stopping_registers_like_the_default() {
    let contributions =
        registered(serde_json::json!({"limits": {"requests": 5}, "predictive_stopping": null}))
            .expect("registers");
    assert_eq!(contributions.hooks().len(), 3);
}

#[test]
fn a_bad_setting_stops_the_plugin_registering() {
    for bad in [
        serde_json::json!({"limits": {"turns": 0}}),
        serde_json::json!({"limits": {"requests": -1}}),
        serde_json::json!({"limits": {"tokens": 1.5}}),
        serde_json::json!({"limits": {"cost": 0}}),
        serde_json::json!({"limits": {"cost": "5"}}),
        serde_json::json!({"predictive_stopping": "yes"}),
        serde_json::json!({"typo": true}),
    ] {
        assert!(registered(bad.clone()).is_err(), "{bad}");
    }
}

fn turn_start_hook(contributions: &Contributions) -> Arc<dyn TurnStartHook> {
    contributions
        .hooks()
        .iter()
        .find_map(servo_agent_sdk::RegisteredHook::turn_start_hook)
        .expect("the turn start hook is registered")
}

fn model_request_hook(contributions: &Contributions) -> Arc<dyn ModelRequestHook> {
    contributions
        .hooks()
        .iter()
        .find_map(servo_agent_sdk::RegisteredHook::model_request_hook)
        .expect("the model request hook is registered")
}

fn model_response_hook(contributions: &Contributions) -> Arc<dyn ModelResponseHook> {
    contributions
        .hooks()
        .iter()
        .find_map(servo_agent_sdk::RegisteredHook::model_response_hook)
        .expect("the model response hook is registered")
}

fn ctx(model: Option<(&str, &str)>) -> SessionCtx {
    let state = SessionState::new();
    state.set_view(SessionView::default().with_model(
        model.map(|(provider, model)| ModelRef::new(provider.to_owned(), model.to_owned())),
    ));
    state.ctx(&SessionId::from("sess_1"), Path::new("/work"), PLUGIN_ID)
}

async fn run_turn_start(contributions: &Contributions, ctx: &SessionCtx) -> TurnStartAnswer {
    let turn = TurnId::from("turn_9");
    let hook = turn_start_hook(contributions);
    TurnStartHook::call(hook.as_ref(), TurnStartInput::new(turn, Vec::new()), ctx)
        .await
        .expect("the hook answers")
}

/// The whole path a resumed session takes: the host's servo home and the log in
/// it reach the plugin through registration, and the cap holds at the first turn.
#[tokio::test]
async fn a_session_whose_log_already_holds_the_cap_stops_at_its_first_turn() {
    let home = tempfile::tempdir().unwrap();
    let log = ledger::log_path(home.path(), "sess_1");
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    let log_text = Log::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .reply("req_1", 10, 1)
        .request("turn_1", "req_2", 1)
        .reply("req_2", 10, 1)
        .text();
    std::fs::write(&log, log_text).unwrap();
    let contributions = registered_in(
        serde_json::json!({"limits": {"requests": 2}}),
        HostContext::new().with_servo_home(home.path()),
    )
    .expect("registers");

    let outcome = run_turn_start(&contributions, &ctx(None)).await;

    assert_eq!(outcome, reached_turn("budget reached: 2 of 2 requests"));
}

/// The host's price table reaches the cost totals through registration.
#[tokio::test]
async fn the_hosts_prices_cost_a_reply_so_a_cost_limit_can_stop_the_next_request() {
    let prices =
        PriceTable::new().with_model("openai", "gpt-5", Pricing::per_mtok(10.0, 30.0).unwrap());
    let contributions = registered_in(
        serde_json::json!({"limits": {"cost": 1.0}, "predictive_stopping": false}),
        HostContext::new().with_extension(prices),
    )
    .expect("registers");
    let ctx = ctx(Some(("openai", "gpt-5")));
    // A turn starts before anything is asked of the model, which is what reads
    // the log, so the reply is added to what the session already had.
    run_turn_start(&contributions, &ctx).await;
    let reply = ModelReply::new(
        "ok".to_owned(),
        Vec::new(),
        FinishReason::new(FinishReason::STOP),
        Usage::new(100_000, 0, None, None),
    );
    let respond = model_response_hook(&contributions);
    ModelResponseHook::call(respond.as_ref(), ModelResponseInput::new(reply), &ctx)
        .await
        .expect("the hook answers");
    let request = ModelRequest::new(
        String::new(),
        Vec::new(),
        Vec::new(),
        serde_json::Map::new(),
        None,
        false,
        servo_agent_sdk::Media::default(),
    );

    let gate = model_request_hook(&contributions);
    let outcome = ModelRequestHook::call(gate.as_ref(), ModelRequestInput::new(request), &ctx)
        .await
        .expect("the hook answers");

    assert_eq!(outcome, reached_request("budget reached: $1.00 of $1.00"));
}

/// The log a session has so far, `rounds` finished requests of `input` tokens
/// each, written where the plugin reads it.
fn write_log(home: &Path, rounds: usize, input: u64) {
    let path = ledger::log_path(home, "sess_1");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut log = Log::default().created().turn("turn_1");
    for round in 0..rounds {
        let req = format!("req_{round}");
        log = log.request("turn_1", &req, 1).reply(&req, input, 0);
    }
    std::fs::write(path, log.text()).unwrap();
}

async fn run_model_request(contributions: &Contributions, ctx: &SessionCtx) -> ModelRequestAnswer {
    let request = ModelRequest::new(
        String::new(),
        Vec::new(),
        Vec::new(),
        serde_json::Map::new(),
        None,
        false,
        servo_agent_sdk::Media::default(),
    );
    let hook = model_request_hook(contributions);
    ModelRequestHook::call(hook.as_ref(), ModelRequestInput::new(request), ctx)
        .await
        .expect("the hook answers")
}

/// `/reload` swaps the hooks and keeps the session's plugin state. Limits that
/// come back after a reload that had none must be judged from the log, not from
/// totals that stopped at the first reload.
#[tokio::test]
async fn limits_that_come_back_after_a_reload_without_them_are_judged_from_the_log() {
    let home = tempfile::tempdir().unwrap();
    let host = || HostContext::new().with_servo_home(home.path());
    let limited = serde_json::json!({"limits": {"requests": 2}});
    let ctx = ctx(None);

    let before = registered_in(limited.clone(), host()).expect("registers");
    assert_eq!(
        run_turn_start(&before, &ctx).await,
        TurnStartAnswer::Continue
    );

    let without = registered_in(serde_json::json!({}), host()).expect("registers");
    assert_eq!(
        without.hooks().len(),
        1,
        "no limit still records replies, without the gates"
    );
    write_log(home.path(), 2, 10);

    let after = registered_in(limited, host()).expect("registers");
    assert_eq!(
        run_turn_start(&after, &ctx).await,
        reached_turn("budget reached: 2 of 2 requests"),
        "the two requests sent while the plugin had no hooks count"
    );
}

/// Prices are taken when the plugin registers, so a reload with other prices
/// has to price what the session already spent at them, as a resume does.
#[tokio::test]
async fn a_reload_with_other_prices_reprices_what_was_already_spent() {
    let home = tempfile::tempdir().unwrap();
    write_log(home.path(), 1, 100_000);
    let at = |input_per_mtok: f64| {
        registered_in(
            serde_json::json!({"limits": {"cost": 1.0}, "predictive_stopping": false}),
            HostContext::new()
                .with_servo_home(home.path())
                .with_extension(PriceTable::new().with_model(
                    "openai",
                    "gpt-5",
                    Pricing::per_mtok(input_per_mtok, 0.0).unwrap(),
                )),
        )
        .expect("registers")
    };
    let ctx = ctx(Some(("openai", "gpt-5")));

    // 100,000 input tokens at $1 per million is $0.10 of a $1.00 cap.
    assert_eq!(
        run_turn_start(&at(1.0), &ctx).await,
        TurnStartAnswer::Continue
    );
    // At $10 per million the same request cost $1.00.
    assert_eq!(
        run_turn_start(&at(10.0), &ctx).await,
        reached_turn("budget reached: $1.00 of $1.00")
    );
}

/// A request counted live that the loop then refused (a reasoning effort the
/// model does not take) is in no log, so it is an overcount until the totals
/// are rebuilt from the log; a reload rebuilds them.
#[tokio::test]
async fn a_reload_rebuilds_the_totals_so_a_request_that_was_refused_after_the_hook_is_forgotten() {
    let home = tempfile::tempdir().unwrap();
    let host = || HostContext::new().with_servo_home(home.path());
    let limited = serde_json::json!({"limits": {"requests": 1}});
    let ctx = ctx(None);
    let first = registered_in(limited.clone(), host()).expect("registers");
    run_turn_start(&first, &ctx).await;
    assert_eq!(
        run_model_request(&first, &ctx).await,
        ModelRequestAnswer::unchanged()
    );
    assert!(
        matches!(
            run_model_request(&first, &ctx).await,
            ModelRequestAnswer::Stop { .. }
        ),
        "the live count says the one request is used"
    );

    let second = registered_in(limited, host()).expect("registers");

    assert_eq!(
        run_model_request(&second, &ctx).await,
        ModelRequestAnswer::unchanged(),
        "the log holds no request, so none is used"
    );
}

/// A limit above a session can come with a reload while it runs, so every session
/// below another has the gates, and has them once.
#[test]
fn a_session_below_another_has_the_gates_whatever_its_config_sets() {
    let points = |hooks: &[servo_agent_sdk::RegisteredHook]| -> Vec<HookPoint> {
        hooks.iter().map(|hook| hook.point()).collect()
    };
    let gates = [HookPoint::TurnStart, HookPoint::ModelRequest];
    for settings in [
        serde_json::json!({}),
        serde_json::json!({"predictive_stopping": false}),
    ] {
        let contributions = registered(settings).expect("registers");
        assert_eq!(points(contributions.child_hooks()), gates);
    }
    let limited = registered(serde_json::json!({"limits": {"turns": 5}})).expect("registers");
    assert!(limited.child_hooks().is_empty(), "it runs them already");
}

#[test]
fn the_host_is_told_what_the_config_limits_a_session_to() {
    let cap = |settings| {
        registered(settings)
            .expect("registers")
            .spend_cap()
            .expect("the plugin keeps limits")
    };
    assert!(cap(serde_json::json!({})).is_empty());
    assert!(
        cap(serde_json::json!({"limits": {"turns": 3}})).is_empty(),
        "turns are not shared"
    );
    let all = cap(serde_json::json!({"limits": {"requests": 5, "tokens": 9, "cost": 0.1}}));
    assert_eq!((all.requests, all.tokens), (Some(5), Some(9)));
    assert_eq!(all.cost, Some(100_000_000_000), "exactly a dime");
}

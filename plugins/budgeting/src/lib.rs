//! Session budgets: stop further turns and model requests once a limit the owner
//! configured is reached.
//!
//! The limits count the whole session (turns, requests, tokens, and cost), and a
//! resumed session carries what it had used, because the totals are rebuilt from the
//! session's own event log. With no limit configured the plugin registers nothing,
//! so an install that never asked for a cap is unbounded, as it always was.
//!
//! The model is never told its budget: budgets are the owner's concern, and a stop
//! ends the turn without adding anything to the conversation.

mod cost;
mod hooks;
mod ledger;
mod settings;
mod totals;
pub mod usage;

use std::sync::Arc;

use servo_agent_sdk::{Manifest, NarrowRule, Plugin, PluginConfig, Registry, Result};

use hooks::{CheckTurn, Config, GateRequest, RecordReply};
use settings::Settings;

/// The manifest id, which is also the top-level config key.
pub const PLUGIN_ID: &str = "budgeting";

/// How a stop reason opens when the budget could not be checked, as opposed to
/// being reached: the log could not be read, or a cost cap has no known price to
/// enforce. A surface words its advice by it, since raising a limit does not help.
pub const UNCHECKABLE_PREFIX: &str = "budget cannot be checked:";

/// How a stop reason opens specifically when a cost cap needs a price the
/// session's model does not have. A surface distinguishes it from the other
/// uncheckable budgets by its suffix so the advice can say how to price the model.
pub const UNPRICED_COST_PREFIX: &str = "budget cannot be checked: ";

/// How a stop reason ends when a cost cap cannot be priced.
pub const UNPRICED_COST_SUFFIX: &str = "for budgeting.limits.cost";

/// Settings a project layer may only keep or tighten.
const NARROW_RULES: &[NarrowRule] = &[
    NarrowRule::limit("limits.turns"),
    NarrowRule::limit("limits.requests"),
    NarrowRule::limit("limits.tokens"),
    NarrowRule::limit("limits.cost"),
    NarrowRule::default_on("predictive_stopping"),
];

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Budgeting)
}

#[derive(Clone, Copy, Debug, Default)]
struct Budgeting;

impl Plugin for Budgeting {
    fn manifest(&self) -> Manifest {
        // No `hook_timeout_s`: the first hook of a session reads its event log, but
        // that read is synchronous and never yields, so no timeout could interrupt it
        // (see `hooks::seed`), and a long one would only look like it covered the read.
        Manifest::new(
            PLUGIN_ID,
            env!("CARGO_PKG_VERSION"),
            "Session budgets: stops further turns and model requests at the turns, requests, \
             tokens, or cost limits the owner sets",
        )
        .with_narrow(NARROW_RULES)
    }

    fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let settings = Settings::read(config)?;
        // With nothing capped there is nothing to watch: no hook runs on any turn.
        if !settings.limits.any() {
            return Ok(());
        }
        let host = config.host();
        let shared = Arc::new(Config {
            generation: hooks::next_generation(),
            limits: settings.limits,
            predictive_stopping: settings.predictive_stopping,
            // Taken now: a price change reaches a session with a reload, like every
            // other setting.
            prices: host.pricing().clone(),
            servo_home: host.servo_home().map(ToOwned::to_owned),
        });
        registry.hook(Arc::new(CheckTurn(Arc::clone(&shared))));
        registry.hook(Arc::new(GateRequest(Arc::clone(&shared))));
        registry.hook(Arc::new(RecordReply(shared)));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use servo_agent_sdk::protocol::{
        FinishReason, ModelReply, ModelRequest, SessionId, TurnId, Usage,
    };
    use servo_agent_sdk::{
        Contributions, HookEvent, HookOutcome, HookPoint, HostContext, ModelRef, PriceTable,
        Pricing, SessionCtx, SessionState,
    };

    use super::*;
    use crate::ledger::fixtures::Log;

    fn registered_in(settings: serde_json::Value, host: HostContext) -> Result<Contributions> {
        let serde_json::Value::Object(map) = settings else {
            panic!("settings are an object");
        };
        let mut registry = Registry::new(PLUGIN_ID);
        plugin().register(&mut registry, &PluginConfig::new(map).with_host(host))?;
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
        assert!(Manifest::is_valid_id(manifest.id));
        assert!(
            manifest.description.split_whitespace().count() < 60,
            "a summary is an index line"
        );
    }

    #[test]
    fn with_no_limit_configured_it_registers_no_hook_at_all() {
        for settings in [
            serde_json::json!({}),
            serde_json::json!({"limits": {}}),
            serde_json::json!({"predictive_stopping": false}),
            serde_json::json!({"limits": {"turns": null}}),
        ] {
            let contributions = registered(settings.clone()).expect("registers");
            assert!(contributions.hooks().is_empty(), "{settings}");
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

            let hooks: Vec<(HookPoint, i32)> = contributions
                .hooks()
                .iter()
                .map(|registered| (registered.hook().point(), registered.hook().priority()))
                .collect();
            assert_eq!(
                hooks,
                [
                    (HookPoint::TurnStart, 0),
                    (HookPoint::ModelRequest, 900),
                    (HookPoint::ModelResponse, 0),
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

    fn hook_at(contributions: &Contributions, point: HookPoint) -> Arc<dyn servo_agent_sdk::Hook> {
        contributions
            .hooks()
            .iter()
            .map(|registered| registered.hook())
            .find(|hook| hook.point() == point)
            .expect("the hook is registered")
    }

    fn ctx(model: Option<(&str, &str)>) -> SessionCtx {
        let state = SessionState::new();
        state.set_model(model.map(|(provider, model)| ModelRef {
            provider: provider.to_owned(),
            model: model.to_owned(),
        }));
        state.ctx(&SessionId::from("sess_1"), Path::new("/work"), PLUGIN_ID)
    }

    async fn run_turn_start(contributions: &Contributions, ctx: &SessionCtx) -> HookOutcome {
        let turn = TurnId::from("turn_9");
        hook_at(contributions, HookPoint::TurnStart)
            .call(
                &mut HookEvent::TurnStart {
                    turn: &turn,
                    messages: &[],
                },
                ctx,
            )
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

        assert_eq!(
            outcome,
            HookOutcome::Stop {
                reason: "budget reached: 2 of 2 requests".to_owned()
            }
        );
    }

    /// The host's price table reaches the cost totals through registration.
    #[tokio::test]
    async fn the_hosts_prices_cost_a_reply_so_a_cost_limit_can_stop_the_next_request() {
        let prices =
            PriceTable::new().with_model("openai", "gpt-5", Pricing::per_mtok(10.0, 30.0).unwrap());
        let contributions = registered_in(
            serde_json::json!({"limits": {"cost": 1.0}, "predictive_stopping": false}),
            HostContext::new().with_pricing(prices),
        )
        .expect("registers");
        let ctx = ctx(Some(("openai", "gpt-5")));
        // A turn starts before anything is asked of the model, which is what reads
        // the log, so the reply is added to what the session already had.
        run_turn_start(&contributions, &ctx).await;
        let reply = ModelReply {
            text: "ok".to_owned(),
            tool_calls: Vec::new(),
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage {
                input_tokens: 100_000,
                output_tokens: 0,
                cached_tokens: None,
                cache_write_tokens: None,
            },
        };
        hook_at(&contributions, HookPoint::ModelResponse)
            .call(&mut HookEvent::ModelResponse { reply: &reply }, &ctx)
            .await
            .expect("the hook answers");
        let mut request = ModelRequest {
            system_prompt: String::new(),
            messages: Vec::new(),
            tools: Vec::new(),
            params: serde_json::Map::new(),
            reasoning_effort: None,
            cache_markers: false,
            media: servo_agent_sdk::Media::default(),
        };

        let outcome = hook_at(&contributions, HookPoint::ModelRequest)
            .call(
                &mut HookEvent::ModelRequest {
                    request: &mut request,
                },
                &ctx,
            )
            .await
            .expect("the hook answers");

        assert_eq!(
            outcome,
            HookOutcome::Stop {
                reason: "budget reached: $1.00 of $1.00".to_owned()
            }
        );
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

    async fn run_model_request(contributions: &Contributions, ctx: &SessionCtx) -> HookOutcome {
        let mut request = ModelRequest {
            system_prompt: String::new(),
            messages: Vec::new(),
            tools: Vec::new(),
            params: serde_json::Map::new(),
            reasoning_effort: None,
            cache_markers: false,
            media: servo_agent_sdk::Media::default(),
        };
        hook_at(contributions, HookPoint::ModelRequest)
            .call(
                &mut HookEvent::ModelRequest {
                    request: &mut request,
                },
                ctx,
            )
            .await
            .expect("the hook answers")
    }

    /// `/reload` swaps the hooks and keeps the session's plugin state. A plugin
    /// whose limits were taken out registers no hook, so what the session sent
    /// meanwhile is in the log and nowhere in that state: limits that come back have
    /// to be judged from the log, not from totals that stopped at the first reload.
    #[tokio::test]
    async fn limits_that_come_back_after_a_reload_without_them_are_judged_from_the_log() {
        let home = tempfile::tempdir().unwrap();
        let host = || HostContext::new().with_servo_home(home.path());
        let limited = serde_json::json!({"limits": {"requests": 2}});
        let ctx = ctx(None);

        let before = registered_in(limited.clone(), host()).expect("registers");
        assert_eq!(run_turn_start(&before, &ctx).await, HookOutcome::Continue);

        let without = registered_in(serde_json::json!({}), host()).expect("registers");
        assert!(without.hooks().is_empty(), "no limit, no hook");
        write_log(home.path(), 2, 10);

        let after = registered_in(limited, host()).expect("registers");
        assert_eq!(
            run_turn_start(&after, &ctx).await,
            HookOutcome::Stop {
                reason: "budget reached: 2 of 2 requests".to_owned()
            },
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
                    .with_pricing(PriceTable::new().with_model(
                        "openai",
                        "gpt-5",
                        Pricing::per_mtok(input_per_mtok, 0.0).unwrap(),
                    )),
            )
            .expect("registers")
        };
        let ctx = ctx(Some(("openai", "gpt-5")));

        // 100,000 input tokens at $1 per million is $0.10 of a $1.00 cap.
        assert_eq!(run_turn_start(&at(1.0), &ctx).await, HookOutcome::Continue);
        // At $10 per million the same request cost $1.00.
        assert_eq!(
            run_turn_start(&at(10.0), &ctx).await,
            HookOutcome::Stop {
                reason: "budget reached: $1.00 of $1.00".to_owned()
            }
        );
    }

    /// A request counted live that the loop then refused (a reasoning effort the
    /// model does not take) is in no log, so it is an overcount until the totals
    /// are rebuilt from the log; a reload rebuilds them.
    #[tokio::test]
    async fn a_reload_rebuilds_the_totals_so_a_request_that_was_refused_after_the_hook_is_forgotten()
     {
        let home = tempfile::tempdir().unwrap();
        let host = || HostContext::new().with_servo_home(home.path());
        let limited = serde_json::json!({"limits": {"requests": 1}});
        let ctx = ctx(None);
        let first = registered_in(limited.clone(), host()).expect("registers");
        run_turn_start(&first, &ctx).await;
        assert_eq!(run_model_request(&first, &ctx).await, HookOutcome::Continue);
        assert!(
            matches!(
                run_model_request(&first, &ctx).await,
                HookOutcome::Stop { .. }
            ),
            "the live count says the one request is used"
        );

        let second = registered_in(limited, host()).expect("registers");

        assert_eq!(
            run_model_request(&second, &ctx).await,
            HookOutcome::Continue,
            "the log holds no request, so none is used"
        );
    }
}

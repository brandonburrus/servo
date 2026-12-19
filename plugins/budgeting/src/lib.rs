//! Session budgets: stop further turns and model requests once a limit the owner
//! configured is reached.
//!
//! The limits count the whole session (turns, requests, tokens, and cost), and a
//! resumed session carries what it had used, because the totals are rebuilt from the
//! session's own event log. With no limit configured the plugin registers nothing,
//! so an install that never asked for a cap is unbounded, as it always was.
//!
//! With `reminder` set, the model is also told what is left, as a line on the end of
//! a tool result: a model that knows its limit can wrap up instead of being cut off.

mod cost;
mod hooks;
mod ledger;
mod settings;
mod totals;
pub mod usage;

use std::sync::Arc;

use servo_agent_sdk::{Manifest, Plugin, PluginConfig, Registry, Result};

use hooks::{CheckTurn, Config, GateRequest, RecordReply, RemindBudget};
use settings::Settings;

/// The manifest id, which is also the top-level config key.
pub const PLUGIN_ID: &str = "budgeting";

/// How a stop reason opens when the budget could not be read at all, as opposed to
/// being reached. A surface words its advice by it: raising a limit does nothing for
/// a log that cannot be read.
pub const UNCHECKABLE_PREFIX: &str = "budget cannot be checked:";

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
    }

    fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let settings = Settings::read(config)?;
        // With nothing capped there is nothing to watch: no hook runs on any turn.
        if !settings.limits.any() {
            if settings.reminder.is_some() {
                registry.warning(
                    "budgeting.reminder is set but budgeting.limits is empty, so there is \
                     nothing to remind the model of",
                );
            }
            return Ok(());
        }
        let host = config.host();
        let shared = Arc::new(Config {
            limits: settings.limits,
            predictive_stopping: settings.predictive_stopping,
            // Taken now: a price change reaches a session with a reload, like every
            // other setting.
            prices: host.pricing().clone(),
            servo_home: host.servo_home().map(ToOwned::to_owned),
        });
        registry.hook(Arc::new(CheckTurn(Arc::clone(&shared))));
        registry.hook(Arc::new(GateRequest(Arc::clone(&shared))));
        registry.hook(Arc::new(RecordReply(Arc::clone(&shared))));
        if let Some(reminder) = settings.reminder {
            registry.hook(Arc::new(RemindBudget {
                config: shared,
                every: reminder.every,
            }));
        }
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
    fn one_limit_adds_the_turn_request_and_reply_hooks_with_the_request_gate_late() {
        let contributions =
            registered(serde_json::json!({"limits": {"requests": 5}})).expect("registers");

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
            ]
        );
        assert!(
            contributions
                .hooks()
                .iter()
                .all(|hook| hook.plugin() == "budgeting")
        );
    }

    #[test]
    fn a_reminder_adds_one_tool_result_hook_after_the_context_meter() {
        let contributions = registered(serde_json::json!({
            "limits": {"requests": 40, "cost": 2.0},
            "reminder": {"every": 5},
        }))
        .expect("registers");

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
                (HookPoint::ToolAfter, 1010),
            ]
        );
        assert!(contributions.warnings().is_empty());
        assert!(
            contributions
                .hooks()
                .iter()
                .all(|hook| hook.plugin() == "budgeting")
        );
    }

    #[test]
    fn an_empty_reminder_block_is_a_reminder_on_every_request() {
        let contributions = registered(serde_json::json!({
            "limits": {"requests": 5},
            "reminder": {},
        }))
        .expect("registers");

        assert_eq!(contributions.hooks().len(), 4);
    }

    #[test]
    fn a_reminder_with_nothing_limited_warns_and_registers_no_hook() {
        for settings in [
            serde_json::json!({"reminder": {"every": 5}}),
            serde_json::json!({"reminder": {}}),
            serde_json::json!({"limits": {}, "reminder": {}}),
        ] {
            let contributions = registered(settings.clone()).expect("registers");

            assert!(contributions.hooks().is_empty(), "{settings}");
            assert_eq!(
                contributions.warnings(),
                [servo_agent_sdk::PluginWarning {
                    plugin: "budgeting".to_owned(),
                    message: "budgeting.reminder is set but budgeting.limits is empty, so there \
                              is nothing to remind the model of"
                        .to_owned(),
                }],
                "{settings}"
            );
        }
    }

    #[test]
    fn limits_with_no_reminder_register_no_tool_result_hook() {
        let contributions =
            registered(serde_json::json!({"limits": {"requests": 5}})).expect("registers");

        assert!(
            contributions
                .hooks()
                .iter()
                .all(|hook| hook.hook().point() != HookPoint::ToolAfter)
        );
        assert!(contributions.warnings().is_empty());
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
            serde_json::json!({"limits": {"requests": 5}, "reminder": {"every": 0}}),
            serde_json::json!({"limits": {"requests": 5}, "reminder": true}),
            serde_json::json!({"limits": {"requests": 5}, "reminder": {"evry": 5}}),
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
}

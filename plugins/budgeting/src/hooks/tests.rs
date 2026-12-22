use std::path::Path;
use std::sync::Mutex;

use servo_agent_sdk::protocol::{FinishReason, ModelReply, ModelRequest, SessionId, Usage};
use std::collections::BTreeMap;

use servo_agent_sdk::SessionView;
use servo_agent_sdk::host::SessionState;
use servo_agent_sdk::{
    HookPoint, ModelRef, ModelRequestAnswer, ModelRequestHook, ModelRequestInput,
    ModelResponseAnswer, ModelResponseHook, ModelResponseInput, PriceCatalog, Pricing, Rates,
    StopKind, Tier, TurnStartAnswer, TurnStartHook, TurnStartInput,
};

use super::*;
use crate::ledger::fixtures::Log;

/// What a test changes about the default session: limits on, predictive
/// stopping on, no prices, no known model, no log, a servo home.
struct Setup {
    limits: Limits,
    predictive: bool,
    prices: PriceTable,
    model: Option<(&'static str, &'static str)>,
    log: Option<String>,
    has_home: bool,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            predictive: true,
            prices: PriceTable::new(),
            model: None,
            log: None,
            has_home: true,
        }
    }
}

/// One session's hooks, state, and what its warnings said.
struct Rig {
    home: tempfile::TempDir,
    state: SessionState,
    ctx: SessionCtx,
    warnings: Arc<Mutex<Vec<String>>>,
    turn: CheckTurn,
    gate: GateRequest,
    reply: RecordReply,
}

const SESSION: &str = "sess_1";

impl Setup {
    fn build(self) -> Rig {
        let home = tempfile::tempdir().unwrap();
        if let Some(log) = &self.log {
            let path = crate::ledger::log_path(home.path(), SESSION);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, log).unwrap();
        }
        let config = Arc::new(Config {
            generation: next_generation(),
            limits: self.limits,
            predictive_stopping: self.predictive,
            prices: self.prices,
            servo_home: self.has_home.then(|| home.path().to_path_buf()),
        });
        let state = SessionState::new();
        state.set_view(SessionView {
            model: self.model.map(|(provider, model)| ModelRef {
                provider: provider.to_owned(),
                model: model.to_owned(),
            }),
            ..Default::default()
        });
        let warnings = Arc::new(Mutex::new(Vec::new()));
        let heard = Arc::clone(&warnings);
        state.set_warner(Arc::new(move |plugin: &str, message: &str| {
            heard.lock().unwrap().push(format!("{plugin}: {message}"));
        }));
        let ctx = state.ctx(&SessionId::from(SESSION), Path::new("/work"), "budgeting");
        Rig {
            home,
            state,
            ctx,
            warnings,
            turn: CheckTurn(Arc::clone(&config)),
            gate: GateRequest(Arc::clone(&config)),
            reply: RecordReply(Arc::clone(&config)),
        }
    }
}

impl Rig {
    async fn start_turn(&self, id: &str) -> TurnStartAnswer {
        let turn = TurnId::from(id);
        TurnStartHook::call(&self.turn, TurnStartInput::new(turn, Vec::new()), &self.ctx)
            .await
            .expect("the hook answers")
    }

    async fn ask(&self, request: ModelRequest) -> ModelRequestAnswer {
        ModelRequestHook::call(&self.gate, ModelRequestInput::new(request), &self.ctx)
            .await
            .expect("the hook answers")
    }

    /// A request of the smallest size.
    async fn ask_small(&self) -> ModelRequestAnswer {
        self.ask(request_of_bytes(0)).await
    }

    async fn answer(&self, input_tokens: u64, output_tokens: u64) -> ModelResponseAnswer {
        self.answer_cached(input_tokens, output_tokens, None).await
    }

    /// A reply that read `cached_tokens` of its input from the provider's cache.
    async fn answer_cached(
        &self,
        input_tokens: u64,
        output_tokens: u64,
        cached_tokens: Option<u64>,
    ) -> ModelResponseAnswer {
        let reply = ModelReply::new(
            "ok".to_owned(),
            Vec::new(),
            FinishReason::new(FinishReason::STOP),
            Usage::new(input_tokens, output_tokens, cached_tokens, None),
        );
        ModelResponseHook::call(&self.reply, ModelResponseInput::new(reply), &self.ctx)
            .await
            .expect("the hook answers")
    }

    fn totals(&self) -> Tally {
        self.ctx
            .with_state(|budget: &mut Budget| budget.totals.clone())
    }

    fn ratio(&self) -> f64 {
        self.ctx.with_state(|budget: &mut Budget| budget.ratio)
    }

    fn warnings(&self) -> Vec<String> {
        self.warnings.lock().unwrap().clone()
    }

    fn log_path(&self) -> PathBuf {
        crate::ledger::log_path(self.home.path(), SESSION)
    }
}

/// A request whose estimate is a quarter of `bytes`: the empty tool list adds
/// two bytes of its own, so the prompt is two short.
fn request_of_bytes(bytes: usize) -> ModelRequest {
    ModelRequest::new(
        "x".repeat(bytes.saturating_sub(2)),
        Vec::new(),
        Vec::new(),
        serde_json::Map::new(),
        None,
        false,
        servo_agent_sdk::Media::default(),
    )
}

/// How a person goes on after a limit that was reached.
const RAISE: &str = "raise or remove the limit under `budgeting.limits` in your config, then \
                     resume the session with `servo run -r`";
/// Raising a cost cap does nothing for a model with no price.
const PRICE: &str = "set a price for the model under `providers.<id>.models.<model>.pricing` or \
                     remove `budgeting.limits.cost`, then resume the session with `servo run -r`";
/// Nor for a log that could not be read.
const CHECK_LOG: &str = "check that the session log is readable, or remove the limits under \
                         `budgeting.limits`, then resume the session with `servo run -r`";

fn limit() -> StopKind {
    StopKind::new(StopKind::LIMIT)
}

fn stopped_turn(reason: &str) -> TurnStartAnswer {
    TurnStartAnswer::stop_for(limit(), reason, RAISE)
}

fn stopped_request(reason: &str) -> ModelRequestAnswer {
    ModelRequestAnswer::stop_for(limit(), reason, RAISE)
}

fn only(limits: Limits) -> Setup {
    Setup {
        limits,
        ..Setup::default()
    }
}

fn requests(limit: u64) -> Limits {
    Limits {
        requests: Some(limit),
        ..Limits::default()
    }
}

fn turns(limit: u64) -> Limits {
    Limits {
        turns: Some(limit),
        ..Limits::default()
    }
}

fn tokens(limit: u64) -> Limits {
    Limits {
        tokens: Some(limit),
        ..Limits::default()
    }
}

fn cost(limit: f64) -> Limits {
    Limits {
        cost: Some(limit),
        ..Limits::default()
    }
}

fn gpt5() -> PriceTable {
    PriceTable::new().with_model("openai", "gpt-5", Pricing::per_mtok(10.0, 30.0).unwrap())
}

/// A log of finished rounds: `(turn, tokens in, tokens out)` each.
fn log_of(rounds: &[(&str, u64, u64)]) -> String {
    let mut log = Log::default().created();
    let mut last_turn = "";
    for (index, (turn, input, output)) in rounds.iter().enumerate() {
        if *turn != last_turn {
            log = log.turn(turn);
            last_turn = turn;
        }
        let req = format!("req_{index}");
        log = log.request(turn, &req, 1).reply(&req, *input, *output);
    }
    log.text()
}

#[test]
fn each_hook_sits_at_its_point_and_the_request_gate_runs_after_the_mutators() {
    let config = Arc::new(Config {
        generation: next_generation(),
        limits: Limits::default(),
        predictive_stopping: true,
        prices: PriceTable::new(),
        servo_home: None,
    });
    assert_eq!(
        servo_agent_sdk::RegisteredHook::turn_start(
            "budgeting",
            Arc::new(CheckTurn(Arc::clone(&config)))
        )
        .point(),
        HookPoint::TurnStart
    );
    assert_eq!(
        servo_agent_sdk::RegisteredHook::model_request(
            "budgeting",
            Arc::new(GateRequest(Arc::clone(&config)))
        )
        .point(),
        HookPoint::ModelRequest
    );
    assert_eq!(
        servo_agent_sdk::RegisteredHook::model_response(
            "budgeting",
            Arc::new(RecordReply(Arc::clone(&config)))
        )
        .point(),
        HookPoint::ModelResponse
    );
    assert_eq!(
        GateRequest(config).phase(),
        servo_agent_sdk::HookPhase::Late,
        "after the context-files and secrets mutators, so it sees the final request"
    );
}

#[tokio::test]
async fn a_turn_and_a_request_under_every_limit_go_ahead_and_are_counted() {
    let rig = Setup {
        limits: Limits {
            turns: Some(10),
            requests: Some(10),
            tokens: Some(1_000_000),
            cost: Some(10.0),
        },
        prices: gpt5(),
        model: Some(("openai", "gpt-5")),
        ..Setup::default()
    }
    .build();

    assert_eq!(rig.start_turn("turn_1").await, TurnStartAnswer::Continue);
    assert_eq!(rig.ask_small().await, ModelRequestAnswer::unchanged());

    let totals = rig.totals();
    assert_eq!((totals.turns, totals.requests), (1, 1));
}

#[tokio::test]
async fn the_requests_limit_refuses_the_request_after_the_last_one_allowed() {
    let rig = only(requests(2)).build();
    rig.start_turn("turn_1").await;

    assert_eq!(rig.ask_small().await, ModelRequestAnswer::unchanged());
    assert_eq!(rig.ask_small().await, ModelRequestAnswer::unchanged());
    assert_eq!(
        rig.ask_small().await,
        stopped_request("budget reached: 2 of 2 requests")
    );
    assert_eq!(rig.totals().requests, 2, "a refused request is not counted");
}

#[tokio::test]
async fn a_new_turn_is_refused_at_its_start_once_the_requests_are_used() {
    let rig = only(requests(1)).build();
    rig.start_turn("turn_1").await;
    rig.ask_small().await;

    assert_eq!(
        rig.start_turn("turn_2").await,
        stopped_turn("budget reached: 1 of 1 requests")
    );
}

#[tokio::test]
async fn the_turns_limit_refuses_the_next_turn_and_never_cuts_a_turn_short() {
    let rig = only(turns(2)).build();

    rig.start_turn("turn_1").await;
    for _ in 0..3 {
        assert_eq!(rig.ask_small().await, ModelRequestAnswer::unchanged());
    }
    assert_eq!(rig.start_turn("turn_2").await, TurnStartAnswer::Continue);
    for _ in 0..3 {
        assert_eq!(
            rig.ask_small().await,
            ModelRequestAnswer::unchanged(),
            "the second turn is the last one allowed, not one that is over"
        );
    }

    assert_eq!(
        rig.start_turn("turn_3").await,
        stopped_turn("budget reached: 2 of 2 turns")
    );
}

#[tokio::test]
async fn a_turn_counts_once_however_many_requests_it_sends() {
    let rig = only(Limits::default()).build();
    rig.start_turn("turn_1").await;
    rig.ask_small().await;
    rig.ask_small().await;
    rig.ask_small().await;
    assert_eq!((rig.totals().turns, rig.totals().requests), (1, 3));

    rig.start_turn("turn_2").await;
    rig.ask_small().await;
    assert_eq!((rig.totals().turns, rig.totals().requests), (2, 4));
}

#[tokio::test]
async fn a_turn_the_plugin_stopped_never_counts_so_repeated_stops_do_not_inflate_turns() {
    let rig = only(turns(1)).build();
    rig.start_turn("turn_1").await;
    rig.ask_small().await;

    for turn in ["turn_2", "turn_3", "turn_4"] {
        assert_eq!(
            rig.start_turn(turn).await,
            stopped_turn("budget reached: 1 of 1 turns")
        );
    }

    assert_eq!(rig.totals().turns, 1);
}

#[tokio::test]
async fn the_tokens_limit_counts_what_replies_report_and_stops_at_the_cap() {
    let rig = Setup {
        limits: tokens(1_000),
        predictive: false,
        ..Setup::default()
    }
    .build();
    rig.start_turn("turn_1").await;

    rig.ask_small().await;
    rig.answer(400, 100).await;
    assert_eq!(
        rig.ask_small().await,
        ModelRequestAnswer::unchanged(),
        "500 of 1,000"
    );
    rig.answer(400, 99).await;
    assert_eq!(
        rig.ask_small().await,
        ModelRequestAnswer::unchanged(),
        "999 of 1,000"
    );
    rig.answer(1, 0).await;

    assert_eq!(
        rig.ask_small().await,
        stopped_request("budget reached: 1,000 of 1,000 tokens")
    );
}

#[tokio::test]
async fn the_cost_limit_counts_priced_replies_and_stops_at_the_cap() {
    let rig = Setup {
        limits: cost(1.0),
        predictive: false,
        prices: gpt5(),
        model: Some(("openai", "gpt-5")),
        ..Setup::default()
    }
    .build();
    rig.start_turn("turn_1").await;

    rig.ask_small().await;
    rig.answer(99_999, 0).await;
    assert_eq!(
        rig.ask_small().await,
        ModelRequestAnswer::unchanged(),
        "just under $1.00"
    );
    rig.answer(1, 0).await;

    assert_eq!(
        rig.ask_small().await,
        stopped_request("budget reached: $1.00 of $1.00")
    );
}

/// A price the catalog states, for `openai/gpt-5` and nothing else.
fn catalog_of(price: Pricing) -> PriceTable {
    PriceTable::new().with_catalog(PriceCatalog::new(BTreeMap::from([(
        "openai".to_owned(),
        BTreeMap::from([("gpt-5".to_owned(), Some(price))]),
    )])))
}

/// A model the config states no price for but the catalog knows is priced, so
/// its spend counts against the cap and there is nothing to warn about.
#[tokio::test]
async fn a_model_only_the_catalog_prices_counts_toward_the_cost_limit_without_a_warning() {
    let rig = Setup {
        limits: cost(1.0),
        predictive: false,
        prices: catalog_of(Pricing::per_mtok(10.0, 30.0).unwrap()),
        model: Some(("openai", "gpt-5")),
        ..Setup::default()
    }
    .build();
    rig.start_turn("turn_1").await;

    rig.ask_small().await;
    rig.answer(99_999, 0).await;
    assert_eq!(rig.ask_small().await, ModelRequestAnswer::unchanged());
    rig.answer(1, 0).await;

    assert_eq!(
        rig.ask_small().await,
        stopped_request("budget reached: $1.00 of $1.00")
    );
    assert!(rig.warnings().is_empty(), "{:?}", rig.warnings());
}

/// The price a request will pay depends on how long it is, so the projection
/// before it is sent has to use the catalog's tier for a long prompt.
#[tokio::test]
async fn a_catalog_tier_raises_the_cost_projection_of_a_long_request() {
    let tiered = Pricing::per_mtok(1.0, 4.0).unwrap().with_tiers([Tier {
        over_input_tokens: 200_000,
        rates: Rates::per_mtok(4.0, 8.0, None, None).unwrap(),
    }]);
    let rig = Setup {
        limits: cost(1.0),
        prices: catalog_of(tiered),
        model: Some(("openai", "gpt-5")),
        ..Setup::default()
    }
    .build();
    rig.start_turn("turn_1").await;

    // 1,200,000 bytes is about 300,000 input tokens: $0.30 at the base $1 per
    // million, which would fit, and $1.20 at the tier's $4, which does not.
    assert_eq!(
        rig.ask(request_of_bytes(1_200_000)).await,
        stopped_request(
            "budget reached: the next request would bring cost to about $1.20 of $1.00"
        )
    );
}

/// A reply that read most of its prompt from the cache cost a fraction of one
/// that did not, so a cost cap counting it at the input rate would stop early.
#[tokio::test]
async fn a_reply_that_read_its_prompt_from_the_cache_costs_the_cache_read_rate() {
    let read_at_a_tenth = PriceTable::new().with_model(
        "openai",
        "gpt-5",
        Pricing::new(Rates::per_mtok(10.0, 30.0, Some(1.0), None).unwrap()),
    );
    let rig = Setup {
        limits: cost(1.0),
        predictive: false,
        prices: read_at_a_tenth,
        model: Some(("openai", "gpt-5")),
        ..Setup::default()
    }
    .build();
    rig.start_turn("turn_1").await;
    rig.ask_small().await;

    rig.answer_cached(100_000, 0, Some(90_000)).await;

    // 10,000 fresh at $10 per million and 90,000 cached at $1: $0.19, where the
    // input rate for all of it would be $1.00 and the cap.
    assert_eq!(rig.totals().cost_units, crate::cost::from_usd(0.19));
    assert_eq!(rig.ask_small().await, ModelRequestAnswer::unchanged());
}

/// At $1 per million input tokens each of these is exactly $0.10 and the ten are
/// exactly the cap. Summed as floats they come to 0.9999999999999999, which is
/// under it, and an eleventh request goes out that the owner capped away.
#[tokio::test]
async fn ten_requests_that_cost_exactly_the_cap_stop_the_eleventh() {
    let rig = Setup {
        limits: cost(1.0),
        predictive: false,
        prices: PriceTable::new().with_model(
            "openai",
            "gpt-5",
            Pricing::per_mtok(1.0, 10.0).unwrap(),
        ),
        model: Some(("openai", "gpt-5")),
        ..Setup::default()
    }
    .build();
    rig.start_turn("turn_1").await;

    for _ in 0..10 {
        assert_eq!(rig.ask_small().await, ModelRequestAnswer::unchanged());
        rig.answer(100_000, 0).await;
    }

    assert_eq!(
        rig.ask_small().await,
        stopped_request("budget reached: $1.00 of $1.00")
    );
}

#[tokio::test]
async fn a_model_priced_at_zero_never_reaches_a_cost_limit() {
    let rig = Setup {
        limits: cost(0.01),
        prices: PriceTable::new().with_provider("local", Pricing::per_mtok(0.0, 0.0).unwrap()),
        model: Some(("local", "qwen")),
        ..Setup::default()
    }
    .build();
    assert_eq!(rig.start_turn("turn_1").await, TurnStartAnswer::Continue);
    assert_eq!(rig.ask_small().await, ModelRequestAnswer::unchanged());
    rig.answer(9_000_000, 9_000_000).await;

    assert_eq!(rig.ask_small().await, ModelRequestAnswer::unchanged());
    assert_eq!(rig.totals().cost_units, 0);
    assert!(rig.warnings().is_empty(), "free is priced, not unpriced");
}

#[tokio::test]
async fn with_two_limits_hit_at_once_the_first_in_order_is_the_reason() {
    let rig = Setup {
        limits: Limits {
            requests: Some(1),
            tokens: Some(1),
            ..Limits::default()
        },
        predictive: false,
        ..Setup::default()
    }
    .build();
    rig.start_turn("turn_1").await;
    rig.ask_small().await;
    rig.answer(5, 5).await;

    assert_eq!(
        rig.ask_small().await,
        stopped_request("budget reached: 1 of 1 requests")
    );
}

#[tokio::test]
async fn a_request_whose_input_would_cross_the_token_limit_is_refused_before_it_is_sent() {
    let rig = only(tokens(100_000)).build();
    rig.start_turn("turn_1").await;
    rig.ask_small().await;
    rig.answer(0, 90_000).await;

    // 80,000 bytes is about 20,000 tokens: 110,000 in all.
    assert_eq!(
        rig.ask(request_of_bytes(80_000)).await,
        stopped_request(
            "budget reached: the next request would bring tokens to about 110,000 of 100,000"
        )
    );
    assert_eq!(
        rig.totals().requests,
        1,
        "the refused request is not counted"
    );
}

#[tokio::test]
async fn a_request_that_just_fits_the_token_limit_is_sent() {
    let rig = only(tokens(100_000)).build();
    rig.start_turn("turn_1").await;
    rig.ask_small().await;
    rig.answer(0, 80_000).await;

    assert_eq!(
        rig.ask(request_of_bytes(80_000)).await,
        ModelRequestAnswer::unchanged(),
        "80,000 + 20,000 is exactly the cap"
    );
}

#[tokio::test]
async fn with_predictive_stopping_off_the_same_request_is_sent_and_the_next_is_refused() {
    let rig = Setup {
        limits: tokens(100_000),
        predictive: false,
        ..Setup::default()
    }
    .build();
    rig.start_turn("turn_1").await;
    rig.ask_small().await;
    rig.answer(0, 90_000).await;

    assert_eq!(
        rig.ask(request_of_bytes(80_000)).await,
        ModelRequestAnswer::unchanged()
    );
    rig.answer(20_000, 1_000).await;
    assert_eq!(
        rig.ask_small().await,
        stopped_request("budget reached: 111,000 of 100,000 tokens")
    );
}

#[tokio::test]
async fn a_request_whose_input_would_cross_the_cost_limit_is_refused() {
    let rig = Setup {
        limits: cost(1.0),
        prices: gpt5(),
        model: Some(("openai", "gpt-5")),
        ..Setup::default()
    }
    .build();
    rig.start_turn("turn_1").await;

    // 800,000 bytes is about 200,000 input tokens: $2.00 at $10 per million.
    assert_eq!(
        rig.ask(request_of_bytes(800_000)).await,
        stopped_request(
            "budget reached: the next request would bring cost to about $2.00 of $1.00"
        )
    );
}

#[tokio::test]
async fn the_estimate_is_not_made_when_no_token_or_cost_limit_could_use_it() {
    let rig = only(requests(5)).build();
    rig.start_turn("turn_1").await;

    // A request this large would cross any token limit; none is set.
    assert_eq!(
        rig.ask(request_of_bytes(40_000_000)).await,
        ModelRequestAnswer::unchanged()
    );
    assert_eq!(
        rig.ctx
            .with_state(|budget: &mut Budget| budget.last_estimate),
        None
    );
}

#[tokio::test]
async fn an_estimate_learns_from_the_reply_so_the_next_request_is_judged_as_the_provider_counts() {
    let rig = only(tokens(3_500)).build();
    rig.start_turn("turn_1").await;
    assert!(
        (rig.ratio() - 1.0).abs() < f64::EPSILON,
        "1.0 before any reply"
    );

    // About 1,000 estimated tokens; the provider counts twice that.
    assert_eq!(
        rig.ask(request_of_bytes(4_000)).await,
        ModelRequestAnswer::unchanged()
    );
    rig.answer(2_000, 0).await;
    assert!((rig.ratio() - 2.0).abs() < 1e-9, "{}", rig.ratio());

    // 2,000 used + 1,000 estimated * 2 is 4,000: over. At a ratio of 1.0 it fit.
    assert_eq!(
        rig.ask(request_of_bytes(4_000)).await,
        stopped_request(
            "budget reached: the next request would bring tokens to about 4,000 of 3,500"
        )
    );
}

#[tokio::test]
async fn one_wild_reply_cannot_move_the_ratio_past_four() {
    let rig = only(tokens(u64::MAX)).build();
    rig.start_turn("turn_1").await;
    rig.ask(request_of_bytes(4_000)).await;
    rig.answer(1_000_000, 0).await;
    assert!((rig.ratio() - 4.0).abs() < f64::EPSILON, "{}", rig.ratio());
}

#[tokio::test]
async fn a_reply_that_reports_no_input_tokens_leaves_the_ratio_alone() {
    let rig = only(tokens(u64::MAX)).build();
    rig.start_turn("turn_1").await;
    rig.ask(request_of_bytes(4_000)).await;
    rig.answer(2_000, 0).await;
    rig.ask(request_of_bytes(4_000)).await;
    rig.answer(0, 10).await;
    assert!((rig.ratio() - 2.0).abs() < 1e-9, "{}", rig.ratio());
}

#[tokio::test]
async fn an_unpriced_model_under_a_cost_limit_stops_at_turn_start_and_before_a_request() {
    let mut limits = requests(3);
    limits.cost = Some(5.0);
    let rig = Setup {
        limits,
        model: Some(("openai", "mystery")),
        ..Setup::default()
    }
    .build();

    let reason =
        "budget cannot be checked: openai/mystery has no known price for budgeting.limits.cost";
    assert_eq!(
        rig.start_turn("turn_1").await,
        TurnStartAnswer::stop_for(limit(), reason, PRICE)
    );
    assert_eq!(
        rig.ask_small().await,
        ModelRequestAnswer::stop_for(limit(), reason, PRICE)
    );
    assert_eq!(
        rig.totals().requests,
        0,
        "the refused request is not counted"
    );
    assert!(rig.warnings().is_empty(), "{:?}", rig.warnings());
}

#[tokio::test]
async fn a_cost_limit_with_no_known_model_stops_at_turn_start_and_before_a_request() {
    let rig = only(cost(5.0)).build();

    let reason = "budget cannot be checked: no session model is known for budgeting.limits.cost";
    assert_eq!(
        rig.start_turn("turn_1").await,
        TurnStartAnswer::stop_for(limit(), reason, PRICE)
    );
    assert_eq!(
        rig.ask_small().await,
        ModelRequestAnswer::stop_for(limit(), reason, PRICE)
    );
    assert_eq!(rig.totals().requests, 0);
}

#[tokio::test]
async fn an_unpriced_model_without_a_cost_limit_still_runs_under_the_other_limits() {
    let rig = Setup {
        limits: requests(2),
        model: Some(("openai", "mystery")),
        ..Setup::default()
    }
    .build();

    assert_eq!(rig.start_turn("turn_1").await, TurnStartAnswer::Continue);
    assert_eq!(rig.ask_small().await, ModelRequestAnswer::unchanged());
    assert_eq!(rig.ask_small().await, ModelRequestAnswer::unchanged());
    assert_eq!(
        rig.ask_small().await,
        stopped_request("budget reached: 2 of 2 requests")
    );
    assert!(rig.warnings().is_empty(), "{:?}", rig.warnings());
}

#[tokio::test]
async fn a_cost_limit_names_the_model_that_has_no_known_price_after_a_switch() {
    let rig = Setup {
        limits: cost(5.0),
        prices: gpt5(),
        model: Some(("openai", "gpt-5")),
        ..Setup::default()
    }
    .build();
    rig.start_turn("turn_1").await;
    assert_eq!(rig.ask_small().await, ModelRequestAnswer::unchanged());

    rig.state.set_view(SessionView {
        model: Some(ModelRef {
            provider: "local".to_owned(),
            model: "qwen".to_owned(),
        }),
        ..Default::default()
    });
    assert_eq!(
        rig.ask_small().await,
        ModelRequestAnswer::stop_for(
            limit(),
            "budget cannot be checked: local/qwen has no known price for budgeting.limits.cost",
            PRICE
        )
    );
    assert_eq!(
        rig.totals().requests,
        1,
        "only the priced request was counted"
    );
}

#[tokio::test]
async fn a_reply_adds_its_tokens_and_priced_cost_and_never_stops_the_turn() {
    let rig = Setup {
        limits: tokens(1),
        prices: gpt5(),
        model: Some(("openai", "gpt-5")),
        ..Setup::default()
    }
    .build();

    let outcome = rig.answer(100_000, 10_000).await;

    assert_eq!(
        outcome,
        ModelResponseAnswer::Continue,
        "a reply is not a point to stop at"
    );
    let totals = rig.totals();
    assert_eq!(totals.tokens(), 110_000);
    // $1.00 in plus $0.30 out.
    assert_eq!(totals.cost_units, crate::cost::from_usd(1.3));
}

/// An endpoint that ignores `stream_options.include_usage` reports zero tokens, so
/// `tokens` and `cost` can never reach their caps while `turns` and `requests`
/// still do. The owner is told once, because nothing else shows it.
#[tokio::test]
async fn a_reply_with_no_usage_under_a_token_or_cost_limit_warns_once_per_model() {
    for limits in [tokens(1_000), cost(1.0)] {
        let rig = Setup {
            limits,
            prices: gpt5(),
            model: Some(("openai", "gpt-5")),
            ..Setup::default()
        }
        .build();

        rig.answer(0, 0).await;
        rig.answer(0, 0).await;

        assert_eq!(
            rig.warnings(),
            ["budgeting: openai/gpt-5 reported no token usage, so \
                     budgeting.limits.tokens and budgeting.limits.cost cannot count its replies; \
                     turns and requests are still enforced"],
            "once, however many replies"
        );
    }
}

#[tokio::test]
async fn a_second_model_that_reports_no_usage_gets_its_own_warning() {
    let rig = Setup {
        limits: tokens(1_000),
        model: Some(("openai", "gpt-5")),
        ..Setup::default()
    }
    .build();
    rig.answer(0, 0).await;

    rig.state.set_view(SessionView {
        model: Some(ModelRef {
            provider: "local".to_owned(),
            model: "qwen".to_owned(),
        }),
        ..Default::default()
    });
    rig.answer(0, 0).await;
    rig.answer(0, 0).await;

    let warnings = rig.warnings();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings[1].contains("local/qwen reported no token usage"));
}

/// The warning is about caps that cannot count; with none set there is nothing
/// to warn of, and a reply that did report something is not the problem.
#[tokio::test]
async fn no_usage_warning_without_a_token_or_cost_limit_or_when_any_usage_was_reported() {
    let only_requests = Setup {
        limits: requests(5),
        model: Some(("openai", "gpt-5")),
        ..Setup::default()
    }
    .build();
    only_requests.answer(0, 0).await;

    let reported = Setup {
        limits: tokens(1_000),
        model: Some(("openai", "gpt-5")),
        ..Setup::default()
    }
    .build();
    reported.answer(1, 0).await;
    reported.answer(0, 1).await;

    let unknown_model = only(tokens(1_000)).build();
    unknown_model.answer(0, 0).await;

    for rig in [only_requests, reported, unknown_model] {
        assert!(rig.warnings().is_empty(), "{:?}", rig.warnings());
    }
}

#[tokio::test]
async fn a_reply_from_an_unpriced_or_unknown_model_adds_tokens_and_no_cost() {
    let unpriced = Setup {
        model: Some(("openai", "mystery")),
        ..Setup::default()
    }
    .build();
    let unknown = Setup {
        prices: gpt5(),
        ..Setup::default()
    }
    .build();
    for rig in [unpriced, unknown] {
        rig.answer(5, 7).await;
        let totals = rig.totals();
        assert_eq!((totals.tokens(), totals.cost_units), (12, 0));
    }
}

#[tokio::test]
async fn a_resumed_session_already_at_its_cap_stops_at_its_first_turn() {
    let rig = Setup {
        limits: turns(2),
        log: Some(log_of(&[
            ("turn_1", 10, 1),
            ("turn_1", 10, 1),
            ("turn_2", 10, 1),
        ])),
        ..Setup::default()
    }
    .build();

    assert_eq!(
        rig.start_turn("turn_3").await,
        stopped_turn("budget reached: 2 of 2 turns")
    );
}

#[tokio::test]
async fn a_resumed_session_under_its_cap_carries_the_old_totals_into_the_live_ones() {
    let rig = Setup {
        limits: requests(4),
        log: Some(log_of(&[
            ("turn_1", 10, 1),
            ("turn_1", 10, 1),
            ("turn_2", 10, 1),
        ])),
        ..Setup::default()
    }
    .build();

    assert_eq!(rig.start_turn("turn_3").await, TurnStartAnswer::Continue);
    assert_eq!(
        rig.ask_small().await,
        ModelRequestAnswer::unchanged(),
        "the fourth"
    );
    assert_eq!(
        rig.ask_small().await,
        stopped_request("budget reached: 4 of 4 requests")
    );
}

#[tokio::test]
async fn a_resumed_log_whose_requests_have_no_timestamp_still_enforces_its_caps() {
    let mut log = Log::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .reply("req_1", 100, 0);
    log.0[2].as_object_mut().unwrap().remove("ts");
    let rig = Setup {
        limits: requests(1),
        log: Some(log.text()),
        ..Setup::default()
    }
    .build();

    assert_eq!(
        rig.start_turn("turn_2").await,
        stopped_turn("budget reached: 1 of 1 requests")
    );
}

#[tokio::test]
async fn a_resumed_sessions_tokens_and_cost_are_priced_at_todays_prices() {
    let rig = Setup {
        limits: cost(1.0),
        prices: gpt5(),
        log: Some(log_of(&[("turn_1", 100_000, 0)])),
        ..Setup::default()
    }
    .build();

    // The log's request says openai/gpt-5, which costs $1.00 for 100,000 input.
    assert_eq!(
        rig.start_turn("turn_2").await,
        stopped_turn("budget reached: $1.00 of $1.00")
    );
    assert_eq!(rig.totals().tokens(), 100_000);
}

#[tokio::test]
async fn a_forks_copied_requests_are_not_its_spend() {
    let mut log = Log::default().push({
        let mut created = crate::ledger::fixtures::created_record(Some(
            serde_json::json!({"session_id": "sess_src", "turn": 1, "seq": 5}),
        ));
        created["session_id"] = serde_json::json!(SESSION);
        created
    });
    log = log
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .reply("req_1", 900, 100)
        .finished("turn_1");
    let rig = Setup {
        limits: requests(1),
        log: Some(log.text()),
        ..Setup::default()
    }
    .build();

    assert_eq!(rig.start_turn("turn_2").await, TurnStartAnswer::Continue);
    assert_eq!(rig.totals(), Tally::default());
}

#[tokio::test]
async fn a_session_with_no_log_yet_and_a_host_with_no_servo_home_both_start_from_zero() {
    for rig in [
        only(requests(1)).build(),
        Setup {
            limits: requests(1),
            has_home: false,
            ..Setup::default()
        }
        .build(),
    ] {
        assert_eq!(rig.start_turn("turn_1").await, TurnStartAnswer::Continue);
        assert_eq!(rig.ask_small().await, ModelRequestAnswer::unchanged());
        assert_eq!(rig.totals().requests, 1);
    }
}

#[tokio::test]
async fn a_torn_last_line_in_the_log_does_not_stop_the_session() {
    let mut log = log_of(&[("turn_1", 10, 1)]);
    log.push_str("{\"type\":\"model.req");
    let rig = Setup {
        limits: requests(5),
        log: Some(log),
        ..Setup::default()
    }
    .build();

    assert_eq!(rig.start_turn("turn_2").await, TurnStartAnswer::Continue);
    assert_eq!(rig.totals().requests, 1);
}

#[tokio::test]
async fn a_corrupt_log_stops_the_turn_rather_than_letting_a_cap_lapse_and_a_repair_is_picked_up() {
    let good = log_of(&[("turn_1", 10, 1)]);
    let mut broken = good.lines().next().unwrap().to_owned();
    broken.push_str("\n{not json}\n");
    broken.push_str(good.lines().nth(1).unwrap());
    broken.push('\n');
    let rig = Setup {
        limits: requests(5),
        log: Some(broken),
        ..Setup::default()
    }
    .build();

    let first = rig.start_turn("turn_1").await;

    let TurnStartAnswer::Stop {
        reason, kind, hint, ..
    } = first
    else {
        panic!("a log that cannot be read stops the turn: {first:?}");
    };
    assert_eq!((kind, hint.as_deref()), (Some(limit()), Some(CHECK_LOG)));
    assert_eq!(
        reason,
        format!(
            "budget cannot be checked: could not read {}: line 2: key must be a string at \
                 line 1 column 2",
            rig.log_path().display()
        )
    );

    std::fs::write(rig.log_path(), good).unwrap();
    assert_eq!(
        rig.start_turn("turn_1").await,
        TurnStartAnswer::Continue,
        "the next call reads it again"
    );
    assert_eq!(rig.totals().requests, 1);
}

/// A complete last line that does not parse is corruption like any other, so the
/// cap is not judged from a log with a hole in it.
#[tokio::test]
async fn a_malformed_complete_last_line_stops_the_turn_where_a_torn_one_does_not() {
    let mut log = log_of(&[("turn_1", 10, 1)]);
    log.push_str("{not json}\n");
    let rig = Setup {
        limits: requests(5),
        log: Some(log),
        ..Setup::default()
    }
    .build();

    let outcome = rig.start_turn("turn_2").await;

    let TurnStartAnswer::Stop {
        reason, kind, hint, ..
    } = outcome
    else {
        panic!("a corrupt log stops the turn: {outcome:?}");
    };
    assert_eq!((kind, hint.as_deref()), (Some(limit()), Some(CHECK_LOG)));
    assert!(
        reason.starts_with("budget cannot be checked: could not read "),
        "{reason}"
    );
    assert!(reason.contains("line 5: "), "{reason}");
}

/// The store will not follow a link for the log, so a link in its place is not
/// this session's record and the cap fails closed rather than counting it.
#[cfg(unix)]
#[tokio::test]
async fn a_log_that_is_a_symbolic_link_fails_closed() {
    let rig = only(requests(5)).build();
    let elsewhere = rig.home.path().join("another-sessions-log.jsonl");
    std::fs::write(&elsewhere, log_of(&[("turn_1", 10, 1)])).unwrap();
    std::fs::create_dir_all(rig.log_path().parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&elsewhere, rig.log_path()).unwrap();

    let outcome = rig.start_turn("turn_1").await;

    let TurnStartAnswer::Stop {
        reason, kind, hint, ..
    } = outcome
    else {
        panic!("a linked log stops the turn: {outcome:?}");
    };
    assert_eq!((kind, hint.as_deref()), (Some(limit()), Some(CHECK_LOG)));
    assert!(
        reason.starts_with("budget cannot be checked: could not read "),
        "{reason}"
    );
    assert!(
        reason.ends_with("a symbolic link, which is not followed"),
        "{reason}"
    );
    assert_eq!(rig.totals(), Tally::default(), "nothing was counted");
}

#[tokio::test]
async fn a_log_that_cannot_be_opened_fails_closed_at_a_request_too() {
    let rig = only(requests(5)).build();
    // A directory where the log should be: the read fails, and not with "not found".
    std::fs::create_dir_all(rig.log_path()).unwrap();

    let outcome = rig.ask_small().await;

    let ModelRequestAnswer::Stop {
        reason, kind, hint, ..
    } = outcome
    else {
        panic!("an unreadable log stops the request: {outcome:?}");
    };
    assert_eq!((kind, hint.as_deref()), (Some(limit()), Some(CHECK_LOG)));
    assert!(
        reason.starts_with("budget cannot be checked: could not read "),
        "{reason}"
    );
    assert_eq!(rig.totals(), Tally::default(), "nothing was counted");
}

#[tokio::test]
async fn the_log_is_read_once_per_session() {
    let rig = Setup {
        limits: requests(10),
        log: Some(log_of(&[("turn_1", 10, 1)])),
        ..Setup::default()
    }
    .build();
    rig.start_turn("turn_2").await;
    assert_eq!(rig.totals().requests, 1);

    // Whatever the log grows by afterwards, the live totals are what carry on.
    std::fs::write(
        rig.log_path(),
        log_of(&[("turn_1", 10, 1), ("turn_1", 10, 1), ("turn_1", 10, 1)]),
    )
    .unwrap();
    rig.ask_small().await;

    assert_eq!(rig.totals().requests, 2);
}

#[tokio::test]
async fn with_no_limit_the_reply_recorder_still_counts_usage_and_cache() {
    let rig = Setup {
        prices: PriceTable::new().with_model(
            "openai",
            "gpt-5",
            Pricing::per_mtok(1.0, 10.0).unwrap(),
        ),
        model: Some(("openai", "gpt-5")),
        ..Setup::default()
    }
    .build();

    rig.answer_cached(100, 20, Some(40)).await;

    let totals = rig.totals();
    assert_eq!(totals.turns(), 0, "no request gate runs without a limit");
    assert_eq!(totals.requests(), 0);
    assert_eq!(totals.tokens(), 120);
    assert_eq!(totals.cached_tokens(), Some(40));
    assert_eq!(totals.cache_hit_rate(), Some(0.4));
    assert_eq!(totals.cost_usd(), Some(0.0003));
}

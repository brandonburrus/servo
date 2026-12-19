//! The hooks that keep a session inside its limits.
//!
//! Three points matter. A turn is refused where it starts, a request where it is
//! about to be sent, and a reply is where the spend becomes known. The totals live
//! in the session's plugin state, rebuilt once from the session's own log so a cap
//! holds across a resume.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::protocol::TurnId;
use servo_agent_sdk::{
    Hook, HookEvent, HookOutcome, HookPoint, PriceTable, Pricing, Result, SessionCtx,
};

use crate::UNCHECKABLE_PREFIX;
use crate::ledger;
use crate::settings::Limits;
use crate::totals::{self, Totals};

/// What the hooks were registered with: fixed for the life of the plugin set.
#[derive(Clone, Debug)]
pub(crate) struct Config {
    pub limits: Limits,
    pub predictive_stopping: bool,
    /// The prices the config states, taken when the plugin registered.
    pub prices: PriceTable,
    /// Where sessions are kept, when the host knows.
    pub servo_home: Option<PathBuf>,
}

/// What the plugin keeps for a session.
#[derive(Debug)]
struct Budget {
    /// Whether the totals were rebuilt from the log yet.
    seeded: bool,
    totals: Totals,
    /// The turn the last `TurnStart` announced.
    turn: Option<TurnId>,
    /// The turn already counted in `totals.turns`.
    counted: Option<TurnId>,
    /// The provider and model pairs already warned about as unpriced.
    warned: BTreeSet<(String, String)>,
    /// The provider and model pairs already warned about as reporting no usage.
    warned_no_usage: BTreeSet<(String, String)>,
    /// How the byte estimate has compared with the provider's count, 1.0 until a
    /// reply measures it.
    ratio: f64,
    /// The estimate recorded for the request still waiting on its reply.
    last_estimate: Option<u64>,
    /// The request count at the last reminder, so the next is `every` requests on.
    last_reminded: u64,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            seeded: false,
            totals: Totals::default(),
            turn: None,
            counted: None,
            warned: BTreeSet::new(),
            warned_no_usage: BTreeSet::new(),
            ratio: 1.0,
            last_estimate: None,
            last_reminded: 0,
        }
    }
}

/// Rebuild the totals from the session's own log, once.
///
/// Hook state is in memory, so a resumed session would otherwise start from zero
/// and a cap would hold only for one process. The log is the record of every
/// request the session sent, and it is read here, not asked of the host, because
/// the host's state ends with the process too.
///
/// A log that cannot be read is an `Err` with the words to stop the turn with: a
/// spend cap that lapses because its input was unreadable is worse than a turn that
/// stops. Nothing is marked seeded then, so the next call reads it again.
fn seed(config: &Config, ctx: &SessionCtx) -> Result<(), String> {
    if ctx.with_state(|budget: &mut Budget| budget.seeded) {
        return Ok(());
    }
    // A host with no servo home keeps no sessions, so there is no log to read.
    let totals = match &config.servo_home {
        None => Totals::default(),
        Some(home) => {
            let path = ledger::log_path(home, ctx.session_id().as_str());
            // A blocking read in a hook, once per session. It never awaits, so the
            // hook timeout cannot interrupt it (the timeout is only checked when a
            // hook yields), and on the CLI's current-thread runtime it stops every
            // other task, the TUI's input and drawing included, until it returns:
            // about half a second for a 150 MB log of 200,000 records in a release
            // build, growing with the log. Ceiling: a session with a log far past
            // that stalls its first turn. Upgrade path: skip lines by their `type`
            // before parsing them (`ledger::parse` parses every line, and most of a
            // log is tool output the totals never read), or read it with
            // `spawn_blocking`.
            match ledger::read(&path) {
                Ok(ledger) => Totals::from_ledger(&ledger, &config.prices),
                // No file is a session that has not written anything yet.
                Err(error) if error.is_missing() => Totals::default(),
                Err(error) => {
                    return Err(format!(
                        "{UNCHECKABLE_PREFIX} could not read {}: {error}",
                        path.display()
                    ));
                }
            }
        }
    };
    ctx.with_state(|budget: &mut Budget| {
        budget.totals = totals;
        budget.seeded = true;
    });
    Ok(())
}

/// What the session's current model charges, when the config says.
fn price_of(config: &Config, ctx: &SessionCtx) -> Option<Pricing> {
    let model = ctx.model()?;
    config.prices.get(&model.provider, &model.model)
}

fn stop(reason: String) -> Result<HookOutcome> {
    Ok(HookOutcome::Stop { reason })
}

/// Refuses a turn once a limit is used up.
#[derive(Clone, Debug)]
pub(crate) struct CheckTurn(pub(crate) Arc<Config>);

#[async_trait]
impl Hook for CheckTurn {
    fn point(&self) -> HookPoint {
        HookPoint::TurnStart
    }

    async fn call(&self, event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        let HookEvent::TurnStart { turn, .. } = event else {
            return Ok(HookOutcome::Continue);
        };
        if let Err(reason) = seed(&self.0, ctx) {
            return stop(reason);
        }
        let totals = ctx.with_state(|budget: &mut Budget| {
            budget.turn = Some((*turn).clone());
            budget.totals
        });
        match totals.reached(&self.0.limits, true) {
            Some(reason) => stop(reason),
            None => Ok(HookOutcome::Continue),
        }
    }
}

/// Refuses a request once a limit is used up, or its own input would cross one,
/// and counts the ones it lets through.
#[derive(Clone, Debug)]
pub(crate) struct GateRequest(pub(crate) Arc<Config>);

#[async_trait]
impl Hook for GateRequest {
    fn point(&self) -> HookPoint {
        HookPoint::ModelRequest
    }

    /// Runs after the hooks that rewrite the request (see [`priority`]), so what it
    /// measures is what will be sent.
    ///
    /// [`priority`]: Hook::priority
    fn priority(&self) -> i32 {
        900
    }

    async fn call(&self, event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        let HookEvent::ModelRequest { request } = event else {
            return Ok(HookOutcome::Continue);
        };
        let config = &self.0;
        if let Err(reason) = seed(config, ctx) {
            return stop(reason);
        }
        let (totals, opens_turn) = ctx.with_state(|budget: &mut Budget| {
            // With no `TurnStart` seen there is no way to say the turn was counted,
            // so it counts again: the error that stops sooner.
            let opens = budget.turn.is_none() || budget.counted != budget.turn;
            (budget.totals, opens)
        });
        // Turns are judged where a turn starts. Here the turn is under way, and a
        // used-up turn limit means it is the last one allowed.
        if let Some(reason) = totals.reached(&config.limits, false) {
            return stop(reason);
        }
        let price = price_of(config, ctx);
        let predicts = config.predictive_stopping
            && (config.limits.tokens.is_some() || config.limits.cost.is_some());
        let estimate = predicts.then(|| totals::estimate_input_tokens(request));
        if let Some(estimate) = estimate {
            let ratio = ctx.with_state(|budget: &mut Budget| budget.ratio);
            // Only the input is known before the reply. The output is whatever the
            // model decides to write, so a request that fits can still overshoot,
            // and the check after that reply is what stops the one after it.
            let input = totals::scaled(estimate, ratio);
            if let Some(reason) = totals.would_exceed(&config.limits, input, price) {
                return stop(reason);
            }
        }
        if config.limits.cost.is_some()
            && price.is_none()
            && let Some(model) = ctx.model()
        {
            let first = ctx.with_state(|budget: &mut Budget| {
                budget
                    .warned
                    .insert((model.provider.clone(), model.model.clone()))
            });
            if first {
                ctx.warn(&format!(
                    "budgeting.limits.cost is set but no pricing is configured for {provider}/{model}, \
                     so its spend is not counted; set providers.{provider}.models.{model}.pricing",
                    provider = model.provider,
                    model = model.model,
                ));
            }
        }
        ctx.with_state(|budget: &mut Budget| {
            budget.totals.add_request(opens_turn);
            if opens_turn {
                budget.counted = budget.turn.clone();
            }
            budget.last_estimate = estimate;
        });
        Ok(HookOutcome::Continue)
    }
}

/// Adds what a reply used to the totals.
#[derive(Clone, Debug)]
pub(crate) struct RecordReply(pub(crate) Arc<Config>);

#[async_trait]
impl Hook for RecordReply {
    fn point(&self) -> HookPoint {
        HookPoint::ModelResponse
    }

    async fn call(&self, event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        let HookEvent::ModelResponse { reply } = event else {
            return Ok(HookOutcome::Continue);
        };
        let price = price_of(&self.0, ctx);
        // An endpoint that ignores `stream_options.include_usage` says zero, and a
        // real reply always read at least its prompt. Nothing else shows that the
        // `tokens` and `cost` caps are counting nothing, so say so, once per model.
        let limits = &self.0.limits;
        if reply.usage.input_tokens == 0
            && reply.usage.output_tokens == 0
            && (limits.tokens.is_some() || limits.cost.is_some())
            && let Some(model) = ctx.model()
        {
            let first = ctx.with_state(|budget: &mut Budget| {
                budget
                    .warned_no_usage
                    .insert((model.provider.clone(), model.model.clone()))
            });
            if first {
                ctx.warn(&format!(
                    "{provider}/{model} reported no token usage, so budgeting.limits.tokens and \
                     budgeting.limits.cost cannot count its replies; turns and requests are \
                     still enforced",
                    provider = model.provider,
                    model = model.model,
                ));
            }
        }
        ctx.with_state(|budget: &mut Budget| {
            budget.totals.add_reply(reply.usage, price);
            // The estimate belongs to the request this reply answers, and is spent
            // by it. A reply that reports no input tokens measured nothing.
            if let Some(estimate) = budget.last_estimate.take()
                && let Some(ratio) = totals::calibration(reply.usage.input_tokens, estimate)
            {
                budget.ratio = ratio;
            }
        });
        Ok(HookOutcome::Continue)
    }
}

/// Appends what is left of the budget to a tool result, every `every` requests.
#[derive(Clone, Debug)]
pub(crate) struct RemindBudget {
    pub(crate) config: Arc<Config>,
    pub(crate) every: u64,
}

#[async_trait]
impl Hook for RemindBudget {
    fn point(&self) -> HookPoint {
        HookPoint::ToolAfter
    }

    /// After the context meter (1000), so the budget line is the last thing the
    /// model reads of a result.
    fn priority(&self) -> i32 {
        1010
    }

    async fn call(&self, event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        let HookEvent::ToolAfter { output } = event else {
            return Ok(HookOutcome::Continue);
        };
        // Bytes that are not text have no line to end: a reminder would corrupt them.
        if output.binary {
            return Ok(HookOutcome::Continue);
        }
        // Counted in requests since the last reminder, from the totals the other
        // hooks keep: no log is read here, and a resumed session's seeded count
        // is what the cadence is measured against. Parallel calls from one reply
        // share a request count, so the first takes the reminder and the rest
        // find it spent.
        let Some(totals) = ctx.with_state(|budget: &mut Budget| {
            let since = budget.totals.requests.saturating_sub(budget.last_reminded);
            if since < self.every {
                return None;
            }
            budget.last_reminded = budget.totals.requests;
            Some(budget.totals)
        }) else {
            return Ok(HookOutcome::Continue);
        };
        let line = totals.remaining(&self.config.limits, price_of(&self.config, ctx).is_some());
        let mut text = std::mem::take(&mut output.text);
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&line);
        output.set_text(text);
        Ok(HookOutcome::Continue)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Mutex;

    use servo_agent_sdk::protocol::{FinishReason, ModelReply, ModelRequest, SessionId, Usage};
    use servo_agent_sdk::{BashOutput, CallId, ModelRef, Pricing, SessionState};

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
        every: u64,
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
                every: 1,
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
        remind: RemindBudget,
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
                limits: self.limits,
                predictive_stopping: self.predictive,
                prices: self.prices,
                servo_home: self.has_home.then(|| home.path().to_path_buf()),
            });
            let state = SessionState::new();
            state.set_model(self.model.map(|(provider, model)| ModelRef {
                provider: provider.to_owned(),
                model: model.to_owned(),
            }));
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
                remind: RemindBudget {
                    config,
                    every: self.every,
                },
            }
        }
    }

    impl Rig {
        async fn start_turn(&self, id: &str) -> HookOutcome {
            let turn = TurnId::from(id);
            self.turn
                .call(
                    &mut HookEvent::TurnStart {
                        turn: &turn,
                        messages: &[],
                    },
                    &self.ctx,
                )
                .await
                .expect("the hook answers")
        }

        async fn ask(&self, mut request: ModelRequest) -> HookOutcome {
            self.gate
                .call(
                    &mut HookEvent::ModelRequest {
                        request: &mut request,
                    },
                    &self.ctx,
                )
                .await
                .expect("the hook answers")
        }

        /// A request of the smallest size.
        async fn ask_small(&self) -> HookOutcome {
            self.ask(request_of_bytes(0)).await
        }

        async fn answer(&self, input_tokens: u64, output_tokens: u64) -> HookOutcome {
            let reply = ModelReply {
                text: "ok".to_owned(),
                tool_calls: Vec::new(),
                finish_reason: FinishReason::new(FinishReason::STOP),
                usage: Usage {
                    input_tokens,
                    output_tokens,
                    cached_tokens: None,
                },
            };
            self.reply
                .call(&mut HookEvent::ModelResponse { reply: &reply }, &self.ctx)
                .await
                .expect("the hook answers")
        }

        /// A tool result passing through the reminder hook, as the model will read it.
        async fn tool_output(&self, mut output: BashOutput) -> BashOutput {
            let outcome = self
                .remind
                .call(
                    &mut HookEvent::ToolAfter {
                        output: &mut output,
                    },
                    &self.ctx,
                )
                .await
                .expect("the hook answers");
            assert_eq!(outcome, HookOutcome::Continue, "a reminder never stops");
            output
        }

        async fn tool_result(&self, text: &str) -> String {
            self.tool_output(output(text)).await.text
        }

        fn totals(&self) -> Totals {
            self.ctx.with_state(|budget: &mut Budget| budget.totals)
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

    fn output(text: &str) -> BashOutput {
        BashOutput {
            call_id: CallId::from("call_1"),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            duration_ms: 3,
            text: text.to_owned(),
            truncated: false,
            output_path: None,
            output_bytes: text.len() as u64,
            output_lines: text.lines().count() as u64,
            binary: false,
        }
    }

    /// A reminder session: `limits` set, the reminder every `every` requests.
    fn reminding(limits: Limits, every: u64) -> Rig {
        Setup {
            limits,
            every,
            ..Setup::default()
        }
        .build()
    }

    /// `text` with the budget line on its own line after it.
    fn with_line(text: &str, left: &str) -> String {
        format!("{text}\n[budget left: {left}]")
    }

    /// A request whose estimate is a quarter of `bytes`: the empty tool list adds
    /// two bytes of its own, so the prompt is two short.
    fn request_of_bytes(bytes: usize) -> ModelRequest {
        ModelRequest {
            system_prompt: "x".repeat(bytes.saturating_sub(2)),
            messages: Vec::new(),
            tools: Vec::new(),
            params: serde_json::Map::new(),
            reasoning_effort: None,
        }
    }

    fn stopped(reason: &str) -> HookOutcome {
        HookOutcome::Stop {
            reason: reason.to_owned(),
        }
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
            limits: Limits::default(),
            predictive_stopping: true,
            prices: PriceTable::new(),
            servo_home: None,
        });
        assert_eq!(CheckTurn(Arc::clone(&config)).point(), HookPoint::TurnStart);
        assert_eq!(
            GateRequest(Arc::clone(&config)).point(),
            HookPoint::ModelRequest
        );
        assert_eq!(
            RecordReply(Arc::clone(&config)).point(),
            HookPoint::ModelResponse
        );
        assert_eq!(
            GateRequest(config).priority(),
            900,
            "after the context-files and secrets mutators, so it sees the final request"
        );
    }

    #[tokio::test]
    async fn a_turn_and_a_request_under_every_limit_go_ahead_and_are_counted() {
        let rig = only(Limits {
            turns: Some(10),
            requests: Some(10),
            tokens: Some(1_000_000),
            cost: Some(10.0),
        })
        .build();

        assert_eq!(rig.start_turn("turn_1").await, HookOutcome::Continue);
        assert_eq!(rig.ask_small().await, HookOutcome::Continue);

        let totals = rig.totals();
        assert_eq!((totals.turns, totals.requests), (1, 1));
    }

    #[tokio::test]
    async fn the_requests_limit_refuses_the_request_after_the_last_one_allowed() {
        let rig = only(requests(2)).build();
        rig.start_turn("turn_1").await;

        assert_eq!(rig.ask_small().await, HookOutcome::Continue);
        assert_eq!(rig.ask_small().await, HookOutcome::Continue);
        assert_eq!(
            rig.ask_small().await,
            stopped("budget reached: 2 of 2 requests")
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
            stopped("budget reached: 1 of 1 requests")
        );
    }

    #[tokio::test]
    async fn the_turns_limit_refuses_the_next_turn_and_never_cuts_a_turn_short() {
        let rig = only(turns(2)).build();

        rig.start_turn("turn_1").await;
        for _ in 0..3 {
            assert_eq!(rig.ask_small().await, HookOutcome::Continue);
        }
        assert_eq!(rig.start_turn("turn_2").await, HookOutcome::Continue);
        for _ in 0..3 {
            assert_eq!(
                rig.ask_small().await,
                HookOutcome::Continue,
                "the second turn is the last one allowed, not one that is over"
            );
        }

        assert_eq!(
            rig.start_turn("turn_3").await,
            stopped("budget reached: 2 of 2 turns")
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
                stopped("budget reached: 1 of 1 turns")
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
        assert_eq!(rig.ask_small().await, HookOutcome::Continue, "500 of 1,000");
        rig.answer(400, 99).await;
        assert_eq!(rig.ask_small().await, HookOutcome::Continue, "999 of 1,000");
        rig.answer(1, 0).await;

        assert_eq!(
            rig.ask_small().await,
            stopped("budget reached: 1,000 of 1,000 tokens")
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
            HookOutcome::Continue,
            "just under $1.00"
        );
        rig.answer(1, 0).await;

        assert_eq!(
            rig.ask_small().await,
            stopped("budget reached: $1.00 of $1.00")
        );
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
            assert_eq!(rig.ask_small().await, HookOutcome::Continue);
            rig.answer(100_000, 0).await;
        }

        assert_eq!(
            rig.ask_small().await,
            stopped("budget reached: $1.00 of $1.00")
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
        rig.start_turn("turn_1").await;
        rig.ask_small().await;
        rig.answer(9_000_000, 9_000_000).await;

        assert_eq!(rig.ask_small().await, HookOutcome::Continue);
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
            stopped("budget reached: 1 of 1 requests")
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
            stopped(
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
            HookOutcome::Continue,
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
            HookOutcome::Continue
        );
        rig.answer(20_000, 1_000).await;
        assert_eq!(
            rig.ask_small().await,
            stopped("budget reached: 111,000 of 100,000 tokens")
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
            stopped("budget reached: the next request would bring cost to about $2.00 of $1.00")
        );
    }

    #[tokio::test]
    async fn the_estimate_is_not_made_when_no_token_or_cost_limit_could_use_it() {
        let rig = only(requests(5)).build();
        rig.start_turn("turn_1").await;

        // A request this large would cross any token limit; none is set.
        assert_eq!(
            rig.ask(request_of_bytes(40_000_000)).await,
            HookOutcome::Continue
        );
        assert_eq!(
            rig.ctx
                .with_state(|budget: &mut Budget| budget.last_estimate),
            None
        );
    }

    #[tokio::test]
    async fn an_estimate_learns_from_the_reply_so_the_next_request_is_judged_as_the_provider_counts()
     {
        let rig = only(tokens(3_500)).build();
        rig.start_turn("turn_1").await;
        assert!(
            (rig.ratio() - 1.0).abs() < f64::EPSILON,
            "1.0 before any reply"
        );

        // About 1,000 estimated tokens; the provider counts twice that.
        assert_eq!(
            rig.ask(request_of_bytes(4_000)).await,
            HookOutcome::Continue
        );
        rig.answer(2_000, 0).await;
        assert!((rig.ratio() - 2.0).abs() < 1e-9, "{}", rig.ratio());

        // 2,000 used + 1,000 estimated * 2 is 4,000: over. At a ratio of 1.0 it fit.
        assert_eq!(
            rig.ask(request_of_bytes(4_000)).await,
            stopped("budget reached: the next request would bring tokens to about 4,000 of 3,500")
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
    async fn an_unpriced_model_under_a_cost_limit_warns_once_and_the_other_limits_still_hold() {
        let mut limits = requests(3);
        limits.cost = Some(5.0);
        let rig = Setup {
            limits,
            model: Some(("openai", "mystery")),
            ..Setup::default()
        }
        .build();
        rig.start_turn("turn_1").await;

        assert_eq!(rig.ask_small().await, HookOutcome::Continue);
        assert_eq!(rig.ask_small().await, HookOutcome::Continue);

        assert_eq!(
            rig.warnings(),
            [
                "budgeting: budgeting.limits.cost is set but no pricing is configured for \
              openai/mystery, so its spend is not counted; set \
              providers.openai.models.mystery.pricing"
            ],
            "once, before the spend"
        );
        assert_eq!(rig.ask_small().await, HookOutcome::Continue);
        assert_eq!(
            rig.ask_small().await,
            stopped("budget reached: 3 of 3 requests"),
            "requests are still enforced"
        );
        assert_eq!(rig.warnings().len(), 1);
    }

    #[tokio::test]
    async fn a_second_unpriced_model_gets_its_own_warning() {
        let rig = Setup {
            limits: cost(5.0),
            model: Some(("openai", "mystery")),
            ..Setup::default()
        }
        .build();
        rig.start_turn("turn_1").await;
        rig.ask_small().await;

        rig.state.set_model(Some(ModelRef {
            provider: "local".to_owned(),
            model: "qwen".to_owned(),
        }));
        rig.ask_small().await;
        rig.ask_small().await;

        let warnings = rig.warnings();
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[1].contains("local/qwen"), "{warnings:?}");
    }

    #[tokio::test]
    async fn no_warning_for_a_priced_model_no_cost_limit_or_an_unknown_model() {
        let priced = Setup {
            limits: cost(5.0),
            prices: gpt5(),
            model: Some(("openai", "gpt-5")),
            ..Setup::default()
        }
        .build();
        let no_cost_limit = Setup {
            limits: requests(5),
            model: Some(("openai", "mystery")),
            ..Setup::default()
        }
        .build();
        let unknown_model = only(cost(5.0)).build();

        for rig in [priced, no_cost_limit, unknown_model] {
            rig.start_turn("turn_1").await;
            assert_eq!(rig.ask_small().await, HookOutcome::Continue);
            assert!(rig.warnings().is_empty(), "{:?}", rig.warnings());
        }
    }

    #[tokio::test]
    async fn an_unpriced_model_is_not_stopped_by_a_cost_projection_it_cannot_make() {
        let rig = Setup {
            limits: cost(0.01),
            model: Some(("openai", "mystery")),
            ..Setup::default()
        }
        .build();
        rig.start_turn("turn_1").await;
        assert_eq!(
            rig.ask(request_of_bytes(40_000_000)).await,
            HookOutcome::Continue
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
            HookOutcome::Continue,
            "a reply is not a point to stop at"
        );
        let totals = rig.totals();
        assert_eq!(totals.tokens, 110_000);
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

        rig.state.set_model(Some(ModelRef {
            provider: "local".to_owned(),
            model: "qwen".to_owned(),
        }));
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
            assert_eq!((totals.tokens, totals.cost_units), (12, 0));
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
            stopped("budget reached: 2 of 2 turns")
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

        assert_eq!(rig.start_turn("turn_3").await, HookOutcome::Continue);
        assert_eq!(rig.ask_small().await, HookOutcome::Continue, "the fourth");
        assert_eq!(
            rig.ask_small().await,
            stopped("budget reached: 4 of 4 requests")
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
            stopped("budget reached: $1.00 of $1.00")
        );
        assert_eq!(rig.totals().tokens, 100_000);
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

        assert_eq!(rig.start_turn("turn_2").await, HookOutcome::Continue);
        assert_eq!(rig.totals(), Totals::default());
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
            assert_eq!(rig.start_turn("turn_1").await, HookOutcome::Continue);
            assert_eq!(rig.ask_small().await, HookOutcome::Continue);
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

        assert_eq!(rig.start_turn("turn_2").await, HookOutcome::Continue);
        assert_eq!(rig.totals().requests, 1);
    }

    #[tokio::test]
    async fn a_corrupt_log_stops_the_turn_rather_than_letting_a_cap_lapse_and_a_repair_is_picked_up()
     {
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

        let HookOutcome::Stop { reason } = first else {
            panic!("a log that cannot be read stops the turn: {first:?}");
        };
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
            HookOutcome::Continue,
            "the next call reads it again"
        );
        assert_eq!(rig.totals().requests, 1);
    }

    #[tokio::test]
    async fn a_log_that_cannot_be_opened_fails_closed_at_a_request_too() {
        let rig = only(requests(5)).build();
        // A directory where the log should be: the read fails, and not with "not found".
        std::fs::create_dir_all(rig.log_path()).unwrap();

        let outcome = rig.ask_small().await;

        let HookOutcome::Stop { reason } = outcome else {
            panic!("an unreadable log stops the request: {outcome:?}");
        };
        assert!(
            reason.starts_with("budget cannot be checked: could not read "),
            "{reason}"
        );
        assert_eq!(rig.totals(), Totals::default(), "nothing was counted");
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
    async fn each_hook_ignores_an_event_from_another_point() {
        let rig = only(requests(1)).build();
        let mut input = String::from("hello");

        for outcome in [
            rig.turn
                .call(&mut HookEvent::UserMessage { input: &mut input }, &rig.ctx)
                .await,
            rig.gate
                .call(&mut HookEvent::UserMessage { input: &mut input }, &rig.ctx)
                .await,
            rig.reply
                .call(&mut HookEvent::UserMessage { input: &mut input }, &rig.ctx)
                .await,
        ] {
            assert_eq!(outcome.expect("the hook answers"), HookOutcome::Continue);
        }
        assert_eq!(rig.totals(), Totals::default());
    }

    #[test]
    fn the_reminder_runs_after_a_tool_and_after_the_context_meter() {
        let config = Arc::new(Config {
            limits: requests(1),
            predictive_stopping: true,
            prices: PriceTable::new(),
            servo_home: None,
        });
        let hook = RemindBudget { config, every: 1 };

        assert_eq!(hook.point(), HookPoint::ToolAfter);
        assert_eq!(
            hook.priority(),
            1010,
            "after the context meter's 1000, so the budget is the last thing the model reads"
        );
    }

    #[tokio::test]
    async fn the_first_tool_result_says_what_is_left_of_every_configured_limit() {
        let rig = Setup {
            limits: Limits {
                turns: Some(10),
                requests: Some(40),
                tokens: Some(2_000_000),
                cost: Some(2.0),
            },
            predictive: false,
            prices: gpt5(),
            model: Some(("openai", "gpt-5")),
            ..Setup::default()
        }
        .build();
        rig.start_turn("turn_1").await;
        rig.ask_small().await;
        rig.answer(100_000, 0).await;

        let after = rig.tool_output(output("hi")).await;

        assert_eq!(
            after.text,
            with_line("hi", "9 turns, 39 requests, 1,900,000 tokens, $1.00"),
            "the running turn is already used"
        );
        assert_eq!(after.output_lines, 2, "the counts follow the text");
    }

    #[tokio::test]
    async fn a_cadence_of_one_reminds_after_every_request() {
        let rig = reminding(requests(5), 1);
        rig.start_turn("turn_1").await;

        rig.ask_small().await;
        assert_eq!(rig.tool_result("a").await, with_line("a", "4 requests"));
        rig.ask_small().await;
        assert_eq!(rig.tool_result("b").await, with_line("b", "3 requests"));
        rig.ask_small().await;
        assert_eq!(rig.tool_result("c").await, with_line("c", "2 requests"));
    }

    #[tokio::test]
    async fn a_cadence_of_three_reminds_on_every_third_request() {
        let rig = reminding(requests(10), 3);
        rig.start_turn("turn_1").await;

        let mut told = Vec::new();
        for request in 1..=7 {
            rig.ask_small().await;
            let text = rig.tool_result("out").await;
            told.push((request, text != "out"));
        }

        assert_eq!(
            told,
            [
                (1, false),
                (2, false),
                (3, true),
                (4, false),
                (5, false),
                (6, true),
                (7, false),
            ]
        );
        assert_eq!(
            rig.tool_result("x").await,
            "x",
            "the same request is not told twice"
        );
    }

    #[tokio::test]
    async fn a_reply_with_no_tool_call_is_not_reminded_and_the_next_tool_result_catches_up() {
        let rig = reminding(requests(10), 2);
        rig.start_turn("turn_1").await;

        rig.ask_small().await;
        assert_eq!(rig.tool_result("a").await, "a", "one request is not two");
        // The second reply is prose: no tool runs, so no tool result to carry the line.
        rig.ask_small().await;
        rig.ask_small().await;
        assert_eq!(
            rig.tool_result("b").await,
            with_line("b", "7 requests"),
            "the first tool result once two requests have passed"
        );
        rig.ask_small().await;
        assert_eq!(rig.tool_result("c").await, "c", "counted from the reminder");
        rig.ask_small().await;
        assert_eq!(rig.tool_result("d").await, with_line("d", "5 requests"));
    }

    #[tokio::test]
    async fn parallel_tool_calls_from_one_reply_get_one_line_on_the_first() {
        let rig = reminding(requests(10), 1);
        rig.start_turn("turn_1").await;
        rig.ask_small().await;

        assert_eq!(rig.tool_result("a").await, with_line("a", "9 requests"));
        assert_eq!(rig.tool_result("b").await, "b");
        assert_eq!(rig.tool_result("c").await, "c");

        rig.ask_small().await;
        assert_eq!(
            rig.tool_result("d").await,
            with_line("d", "8 requests"),
            "the next reply's first result is told again"
        );
    }

    #[tokio::test]
    async fn bytes_that_are_not_text_are_left_alone_and_the_line_goes_to_the_next_result() {
        let rig = reminding(requests(10), 1);
        rig.start_turn("turn_1").await;
        rig.ask_small().await;
        let mut binary = output("<binary output, 900 bytes>");
        binary.binary = true;

        let after = rig.tool_output(binary).await;

        assert_eq!(after.text, "<binary output, 900 bytes>");
        assert!(after.binary);
        assert_eq!(
            rig.tool_result("next").await,
            with_line("next", "9 requests"),
            "a result that could not carry the line did not use it up"
        );
    }

    #[tokio::test]
    async fn the_line_sits_on_its_own_line_whatever_the_output_ended_with() {
        let rig = reminding(requests(10), 1);
        rig.start_turn("turn_1").await;

        rig.ask_small().await;
        assert_eq!(rig.tool_result("hi").await, with_line("hi", "9 requests"));
        rig.ask_small().await;
        assert_eq!(rig.tool_result("hi\n").await, with_line("hi", "8 requests"));
        rig.ask_small().await;
        assert_eq!(rig.tool_result("").await, "[budget left: 7 requests]");
    }

    #[tokio::test]
    async fn at_the_cap_what_is_left_is_zero_and_never_negative() {
        let rig = reminding(requests(2), 1);
        rig.start_turn("turn_1").await;
        rig.ask_small().await;
        rig.ask_small().await;
        assert_eq!(rig.tool_result("a").await, with_line("a", "0 requests"));

        // A reply can overshoot a token cap, which only the next request refuses.
        let rig = Setup {
            limits: tokens(1_000),
            predictive: false,
            ..Setup::default()
        }
        .build();
        rig.start_turn("turn_1").await;
        rig.ask_small().await;
        rig.answer(900, 600).await;
        assert_eq!(rig.tool_result("b").await, with_line("b", "0 tokens"));
    }

    #[tokio::test]
    async fn before_any_request_there_is_nothing_to_report() {
        let rig = reminding(requests(10), 1);

        assert_eq!(rig.tool_result("hi").await, "hi");
    }

    #[tokio::test]
    async fn a_resumed_session_already_a_cadence_in_is_reminded_at_its_first_tool_result() {
        let rig = Setup {
            limits: requests(40),
            every: 5,
            log: Some(log_of(&[
                ("turn_1", 10, 1),
                ("turn_1", 10, 1),
                ("turn_2", 10, 1),
                ("turn_2", 10, 1),
                ("turn_2", 10, 1),
                ("turn_2", 10, 1),
            ])),
            ..Setup::default()
        }
        .build();
        rig.start_turn("turn_3").await;
        rig.ask_small().await;

        assert_eq!(
            rig.tool_result("a").await,
            with_line("a", "33 requests"),
            "seven requests since the start, and none of them reminded"
        );
        rig.ask_small().await;
        assert_eq!(
            rig.tool_result("b").await,
            "b",
            "then it is every fifth again"
        );
    }

    #[tokio::test]
    async fn a_resumed_session_with_fewer_requests_than_the_cadence_waits_like_a_fresh_one() {
        let rig = Setup {
            limits: requests(40),
            every: 5,
            log: Some(log_of(&[("turn_1", 10, 1), ("turn_1", 10, 1)])),
            ..Setup::default()
        }
        .build();
        rig.start_turn("turn_2").await;

        for _ in 0..2 {
            rig.ask_small().await;
            assert_eq!(rig.tool_result("x").await, "x");
        }
        rig.ask_small().await;
        assert_eq!(
            rig.tool_result("x").await,
            with_line("x", "35 requests"),
            "the fifth request of the session"
        );
    }

    #[tokio::test]
    async fn a_cost_limit_on_a_model_with_no_price_reads_cost_unpriced() {
        let mut limits = requests(40);
        limits.cost = Some(2.0);
        for model in [Some(("openai", "mystery")), None] {
            let rig = Setup {
                limits,
                model,
                prices: gpt5(),
                ..Setup::default()
            }
            .build();
            rig.start_turn("turn_1").await;
            rig.ask_small().await;

            assert_eq!(
                rig.tool_result("a").await,
                with_line("a", "39 requests, cost unpriced"),
                "{model:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_priced_model_over_its_cost_limit_reads_zero_dollars() {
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
        rig.answer(250_000, 0).await;

        assert_eq!(rig.tool_result("a").await, with_line("a", "$0.00"));
    }

    #[tokio::test]
    async fn the_reminder_changes_no_total() {
        let rig = reminding(requests(10), 1);
        rig.start_turn("turn_1").await;
        rig.ask_small().await;
        let before = rig.totals();

        rig.tool_result("a").await;

        assert_eq!(rig.totals(), before);
    }

    #[tokio::test]
    async fn the_reminder_ignores_an_event_from_another_point() {
        let rig = reminding(requests(10), 1);
        rig.ask_small().await;
        let mut input = String::from("hello");

        let outcome = rig
            .remind
            .call(&mut HookEvent::UserMessage { input: &mut input }, &rig.ctx)
            .await
            .expect("the hook answers");

        assert_eq!(outcome, HookOutcome::Continue);
        assert_eq!(input, "hello");
    }
}

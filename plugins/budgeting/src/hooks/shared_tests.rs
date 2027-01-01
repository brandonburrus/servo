//! The gates against the account a session shares with its tree.

use std::path::Path;
use std::sync::Mutex;

use servo_agent_plugin_sdk::host::SessionState;
use servo_agent_plugin_sdk::protocol::{FinishReason, ModelReply, ModelRequest, SessionId, Usage};
use servo_agent_plugin_sdk::{Error, ModelRef, SessionView, Spend, SpendCap};

use super::*;

/// An account that says what a test tells it and keeps what it is asked for.
#[derive(Debug, Default)]
struct Account {
    limits: Vec<SpendLimit>,
    used: Mutex<Spend>,
    unreadable: Mutex<Option<String>>,
    reserved: Mutex<Vec<Option<Spend>>>,
}

#[async_trait]
impl Spending for Account {
    fn limits(&self) -> Vec<SpendLimit> {
        self.limits.clone()
    }

    async fn restore(&self) -> Result<()> {
        match self.unreadable.lock().unwrap().clone() {
            Some(why) => Err(Error::Other(why)),
            None => Ok(()),
        }
    }

    fn reached(&self) -> Option<LimitReached> {
        let used = *self.used.lock().unwrap();
        self.limits.iter().find_map(|limit| limit.reached(used))
    }

    fn reserve(&self, next: Option<Spend>) -> Option<LimitReached> {
        let used = *self.used.lock().unwrap();
        let refused = self.reached().or_else(|| {
            self.limits
                .iter()
                .find_map(|limit| limit.exceeded(used, next?))
        });
        if refused.is_none() {
            self.reserved.lock().unwrap().push(next);
        }
        refused
    }
}

struct Rig {
    account: Arc<Account>,
    ctx: SessionCtx,
    warnings: Arc<Mutex<Vec<String>>>,
    config: Arc<Config>,
}

impl Rig {
    /// A session whose config sets `own`, under `limits`, asking a model that is
    /// priced at $1 a million tokens when `priced`.
    fn new(own: Limits, limits: Vec<SpendLimit>, priced: bool) -> Self {
        let account = Arc::new(Account {
            limits,
            ..Account::default()
        });
        let mut prices = PriceTable::new();
        if priced {
            let price = Pricing::per_mtok(1.0, 1.0).expect("a price");
            prices = prices.with_model("openai", "gpt-5", price);
        }
        let state = SessionState::new();
        state.set_view(SessionView::default().with_model(Some(ModelRef::new("openai", "gpt-5"))));
        state.set_spending(account.clone());
        let warnings = Arc::new(Mutex::new(Vec::new()));
        let heard = Arc::clone(&warnings);
        state.set_warner(Arc::new(move |_, warning| {
            heard.lock().unwrap().push(warning.message);
        }));
        Self {
            account,
            ctx: state.ctx(&SessionId::from("sess_1"), Path::new("/work"), "budgeting"),
            warnings,
            config: Arc::new(Config {
                generation: next_generation(),
                limits: own,
                predictive_stopping: true,
                prices,
                servo_home: None,
            }),
        }
    }

    async fn start_turn(&self, id: &str) -> TurnStartAnswer {
        let input = TurnStartInput::new(TurnId::from(id), Vec::new());
        TurnStartHook::call(&CheckTurn(Arc::clone(&self.config)), input, &self.ctx)
            .await
            .expect("the hook answers")
    }

    /// Ask with a request of about `tokens` tokens.
    async fn ask(&self, tokens: usize) -> ModelRequestAnswer {
        let request = ModelRequest::new(
            "x".repeat((tokens * 4).saturating_sub(2)),
            Vec::new(),
            Vec::new(),
            serde_json::Map::new(),
            None,
            false,
            servo_agent_plugin_sdk::Media::default(),
        );
        let input = ModelRequestInput::new(request);
        ModelRequestHook::call(&GateRequest(Arc::clone(&self.config)), input, &self.ctx)
            .await
            .expect("the hook answers")
    }

    async fn answer(&self, usage: Usage) {
        let reply = ModelReply::new(
            "ok".to_owned(),
            Vec::new(),
            FinishReason::new(FinishReason::STOP),
            usage,
        );
        let input = ModelResponseInput::new(reply);
        ModelResponseHook::call(&RecordReply(Arc::clone(&self.config)), input, &self.ctx)
            .await
            .expect("the hook answers");
    }

    fn reserved(&self) -> Vec<Option<Spend>> {
        self.account.reserved.lock().unwrap().clone()
    }
}

fn above(cap: SpendCap) -> SpendLimit {
    SpendLimit::new(Some(SessionId::from("sess_top")), false, cap)
}

fn given(cap: SpendCap) -> SpendLimit {
    SpendLimit::new(None, true, cap)
}

/// The limit on this run, as the session it is of has it.
fn run(cap: SpendCap) -> SpendLimit {
    SpendLimit::for_run(None, cap)
}

const DOLLAR: SpendCap = SpendCap::new(None, None, Some(1_000_000_000_000));

fn requests(limit: u64) -> SpendCap {
    SpendCap::new(Some(limit), None, None)
}

fn stopped_request(reason: &str, hint: &str) -> ModelRequestAnswer {
    stop_request(reason.to_owned(), hint)
}

#[tokio::test]
async fn a_request_under_every_limit_is_reserved_and_one_over_a_limit_above_names_it() {
    let rig = Rig::new(Limits::default(), vec![above(requests(2))], false);
    assert_eq!(rig.start_turn("turn_1").await, TurnStartAnswer::Continue);
    assert_eq!(rig.ask(1).await, ModelRequestAnswer::unchanged());
    assert_eq!(
        rig.reserved(),
        [None],
        "with no limit on size none is estimated"
    );

    *rig.account.used.lock().unwrap() = Spend::new(2, 0, 0);
    let reason = "budget reached: 2 of 2 requests, the limit on session sess_top above";
    assert_eq!(rig.ask(1).await, stopped_request(reason, RAISE));
    assert_eq!(
        rig.start_turn("turn_2").await,
        stop_turn(reason.to_owned(), RAISE)
    );
    assert_eq!(rig.reserved().len(), 1);
}

/// The config holds no such limit, so the hint does not send anyone there.
#[tokio::test]
async fn a_limit_the_agent_was_started_with_says_how_to_get_past_it() {
    let rig = Rig::new(Limits::default(), vec![given(requests(1))], false);
    *rig.account.used.lock().unwrap() = Spend::new(1, 0, 0);
    let reason = "budget reached: 1 of 1 requests";
    assert_eq!(rig.ask(1).await, stopped_request(reason, RESTART));
    assert_eq!(
        rig.start_turn("turn_1").await,
        stop_turn(reason.to_owned(), RESTART)
    );
}

/// The plugin's own count of a request the host gave back would stop the session
/// early, so the shared account is the only judge of anything but turns.
#[tokio::test]
async fn the_configs_limits_are_judged_by_the_account_and_turns_by_the_plugin() {
    let own = Limits {
        turns: Some(1),
        requests: Some(1),
        ..Limits::default()
    };
    let rig = Rig::new(own, vec![totals::own(&own)], false);
    rig.start_turn("turn_1").await;
    assert_eq!(rig.ask(1).await, ModelRequestAnswer::unchanged());
    assert_eq!(
        rig.ask(1).await,
        ModelRequestAnswer::unchanged(),
        "the account says none was used"
    );
    assert_eq!(
        rig.start_turn("turn_2").await,
        stop_turn("budget reached: 1 of 1 turns".to_owned(), RAISE)
    );
}

#[tokio::test]
async fn an_estimate_is_reserved_with_its_cost_and_refused_when_it_does_not_fit() {
    let rig = Rig::new(
        Limits::default(),
        vec![above(SpendCap::new(None, Some(100), None))],
        true,
    );
    assert_eq!(rig.ask(40).await, ModelRequestAnswer::unchanged());
    assert_eq!(rig.reserved(), [Some(Spend::new(1, 40, 40_000_000))]);
    assert_eq!(
        rig.ask(101).await,
        stopped_request(
            "budget reached: the next request would bring tokens to about 101 of 100, the limit \
             on session sess_top above",
            RAISE
        )
    );
}

#[tokio::test]
async fn with_predictive_stopping_off_no_estimate_is_reserved() {
    let mut rig = Rig::new(
        Limits::default(),
        vec![above(SpendCap::new(None, Some(100), None))],
        true,
    );
    let config = Arc::get_mut(&mut rig.config).expect("the rig's alone");
    config.predictive_stopping = false;
    assert_eq!(rig.ask(101).await, ModelRequestAnswer::unchanged());
    assert_eq!(rig.reserved(), [None]);
}

/// A limit cannot be judged by a total that is missing something.
#[tokio::test]
async fn a_log_in_the_tree_that_cannot_be_read_stops_the_session_until_it_can() {
    let rig = Rig::new(Limits::default(), vec![above(requests(9))], false);
    *rig.account.unreadable.lock().unwrap() = Some("line 3 is torn".to_owned());
    let reason = "budget cannot be checked: line 3 is torn";
    assert_eq!(rig.ask(1).await, stopped_request(reason, CHECK_LOG));
    assert_eq!(
        rig.start_turn("turn_1").await,
        stop_turn(reason.to_owned(), CHECK_LOG)
    );
    assert!(rig.reserved().is_empty());

    *rig.account.unreadable.lock().unwrap() = None;
    assert_eq!(rig.ask(1).await, ModelRequestAnswer::unchanged());
}

#[tokio::test]
async fn a_cost_limit_anywhere_above_needs_a_price_for_this_sessions_model() {
    let dollar = SpendCap::new(None, None, Some(1_000_000_000_000));
    let rig = Rig::new(Limits::default(), vec![above(dollar)], false);
    assert_eq!(
        rig.ask(1).await,
        stopped_request(
            "budget cannot be checked: openai/gpt-5 has no known price for budgeting.limits.cost",
            PRICE
        )
    );
    let rig = Rig::new(Limits::default(), vec![given(dollar)], false);
    assert_eq!(
        rig.start_turn("turn_1").await,
        stop_turn(
            "budget cannot be checked: openai/gpt-5 has no known price for the cost limit the \
             agent was started with"
                .to_owned(),
            PRICE_GIVEN
        )
    );
}

#[tokio::test]
async fn a_reply_with_no_usage_warns_when_a_limit_above_counts_it() {
    let rig = Rig::new(
        Limits::default(),
        vec![above(SpendCap::new(None, Some(9), None))],
        false,
    );
    rig.answer(Usage::default()).await;
    assert_eq!(rig.warnings.lock().unwrap().len(), 1);

    let rig = Rig::new(Limits::default(), vec![above(requests(9))], false);
    rig.answer(Usage::default()).await;
    assert!(rig.warnings.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_reply_with_no_usage_names_the_limit_an_agent_was_started_with() {
    let rig = Rig::new(
        Limits::default(),
        vec![given(SpendCap::new(None, Some(9), None))],
        false,
    );
    rig.answer(Usage::default()).await;
    let warnings = format!("{:?}", rig.warnings.lock().unwrap());
    assert!(
        warnings.contains("the limits the agent was started with cannot count"),
        "{warnings}"
    );
}

/// Every session another one started has the gates, so with no limit anywhere they
/// have to let everything through.
#[tokio::test]
async fn with_no_limit_anywhere_the_gates_stop_nothing() {
    let rig = Rig::new(Limits::default(), Vec::new(), false);
    assert_eq!(rig.start_turn("turn_1").await, TurnStartAnswer::Continue);
    assert_eq!(rig.ask(1_000).await, ModelRequestAnswer::unchanged());
    assert_eq!(rig.reserved(), [None]);
}

/// Nothing in a config holds it and there may be no session to resume, so the hint is
/// the option of the kind that was reached.
#[tokio::test]
async fn a_limit_on_the_run_says_which_option_to_raise() {
    for (cap, used, reason, hint) in [
        (
            requests(3),
            Spend::new(3, 0, 0),
            "budget reached: 3 of 3 requests, the limit on this run",
            "run it again with a higher --max-requests, or without it",
        ),
        (
            SpendCap::new(None, Some(50), None),
            Spend::new(1, 60, 0),
            "budget reached: 60 of 50 tokens, the limit on this run",
            "run it again with a higher --max-tokens, or without it",
        ),
        (
            DOLLAR,
            Spend::new(1, 0, 1_000_000_000_000),
            "budget reached: $1.00 of $1.00, the limit on this run",
            "run it again with a higher --max-cost, or without it",
        ),
    ] {
        let above = SpendLimit::for_run(Some(SessionId::from("sess_top")), cap);
        for limit in [run(cap), above] {
            let rig = Rig::new(Limits::default(), vec![limit], true);
            assert_eq!(rig.start_turn("turn_1").await, TurnStartAnswer::Continue);
            *rig.account.used.lock().unwrap() = used;
            assert_eq!(rig.ask(1).await, stopped_request(reason, hint));
            assert_eq!(
                rig.start_turn("turn_2").await,
                stop_turn(reason.to_owned(), hint)
            );
        }
    }
}

#[tokio::test]
async fn a_request_that_would_pass_the_runs_limit_names_the_option_too() {
    let cap = SpendCap::new(Some(9), Some(100), None);
    let rig = Rig::new(Limits::default(), vec![run(cap)], false);
    assert_eq!(
        rig.ask(101).await,
        stopped_request(
            "budget reached: the next request would bring tokens to about 101 of 100, the limit \
             on this run",
            "run it again with a higher --max-tokens, or without it"
        )
    );
}

#[tokio::test]
async fn a_cost_limit_on_the_run_needs_a_price_and_says_so_by_its_option() {
    let price = "set a price for the model under providers.<id>.models.<model>.pricing, or run it \
                 again without --max-cost";
    let reason = "budget cannot be checked: openai/gpt-5 has no known price for --max-cost";
    let rig = Rig::new(Limits::default(), vec![run(DOLLAR)], false);
    assert_eq!(rig.ask(1).await, stopped_request(reason, price));
    assert_eq!(
        rig.start_turn("turn_1").await,
        stop_turn(reason.to_owned(), price)
    );
    assert!(rig.reserved().is_empty());

    let rig = Rig::new(Limits::default(), vec![run(DOLLAR)], true);
    assert_eq!(rig.ask(1).await, ModelRequestAnswer::unchanged());
}

/// The first cost limit is the one named, whatever kinds there are.
#[tokio::test]
async fn with_several_cost_limits_the_missing_price_is_told_for_the_first() {
    let rig = Rig::new(Limits::default(), vec![above(DOLLAR), run(DOLLAR)], false);
    assert_eq!(
        rig.ask(1).await,
        stopped_request(
            "budget cannot be checked: openai/gpt-5 has no known price for budgeting.limits.cost",
            PRICE
        )
    );
    let limits = vec![run(requests(9)), run(DOLLAR), above(DOLLAR)];
    let rig = Rig::new(Limits::default(), limits, false);
    let TurnStartAnswer::Stop { reason, .. } = rig.start_turn("turn_1").await else {
        panic!("there is no price");
    };
    assert!(reason.ends_with("for --max-cost"), "{reason}");
}

/// It names limits that are set, and nothing in the config is when only the run has
/// one.
#[tokio::test]
async fn a_reply_with_no_usage_names_the_options_when_only_the_run_is_limited() {
    let tokens = SpendCap::new(None, Some(9), None);
    let options = "openai/gpt-5 reported no token usage, so --max-tokens and --max-cost cannot \
                   count its replies; turns and requests are still enforced";
    let config = "openai/gpt-5 reported no token usage, so budgeting.limits.tokens and \
                  budgeting.limits.cost cannot count its replies; turns and requests are still \
                  enforced";
    for (limits, said) in [
        (vec![run(tokens)], Some(options)),
        (vec![run(tokens), above(requests(9))], Some(options)),
        (vec![run(tokens), above(tokens)], Some(config)),
        (vec![run(requests(9))], None),
    ] {
        let rig = Rig::new(Limits::default(), limits, false);
        rig.answer(Usage::default()).await;
        let warnings = rig.warnings.lock().unwrap();
        assert_eq!(warnings.len(), usize::from(said.is_some()));
        for (warning, said) in warnings.iter().zip(said) {
            assert!(warning.ends_with(said), "{warning}");
        }
    }
}

/// No config holds it, and only an app can change it.
#[tokio::test]
async fn a_budget_the_person_set_says_how_to_get_past_it() {
    let rig = Rig::new(
        Limits::default(),
        vec![SpendLimit::chosen(None, DOLLAR)],
        false,
    );
    *rig.account.used.lock().unwrap() = Spend::new(1, 0, 1_000_000_000_000);
    let reason = "budget reached: $1.00 of $1.00";
    assert_eq!(rig.ask(1).await, stopped_request(reason, RAISE_CHOSEN));
}

//! Going on with a backup model, over whole turns with scripted providers.

use servo_agent_plugin_sdk::{
    EventPayload, HookOutcome, HookPayload, HookPoint, PriceTable, Pricing,
};

use super::super::Error;
use super::*;
use crate::config::{ReasoningProfile, ResolvedModel};

type Script = Vec<Vec<super::super::Result<ModelDelta>>>;

/// One model of the stage: what answers for it, and what it is known to take.
struct Actor {
    plays: Arc<Plays>,
    profile: ReasoningProfile,
}

/// The models a test plays with. The first is the main one, and the rest are its backups.
struct Stage {
    actors: Vec<(&'static str, Actor)>,
    asks: bool,
}

impl std::fmt::Debug for Stage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stage").finish_non_exhaustive()
    }
}

impl Stage {
    fn new(scripts: impl IntoIterator<Item = (&'static str, Script)>) -> Self {
        let actors = scripts.into_iter().map(|(name, script)| {
            let plays = Plays::new(script);
            let profile = ReasoningProfile::default();
            (name, Actor { plays, profile })
        });
        Self {
            actors: actors.collect(),
            asks: false,
        }
    }

    fn asking(mut self) -> Self {
        self.asks = true;
        self
    }

    fn profiled(mut self, name: &str, profile: ReasoningProfile) -> Self {
        let actor = self.actors.iter_mut().find(|(known, _)| *known == name);
        actor.expect("the model is on the stage").1.profile = profile;
        self
    }

    fn unprepared(mut self, name: &str, error: &str) -> Self {
        let actor = self.actors.iter_mut().find(|(known, _)| *known == name);
        actor.expect("the model is on the stage").1.plays = Plays::failing_to_prepare([], error);
        self
    }

    fn actor(&self, name: &str) -> &Actor {
        let actor = self.actors.iter().find(|(known, _)| *known == name);
        &actor.expect("the model is on the stage").1
    }

    /// How often `name` was sent a request.
    fn asked(&self, name: &str) -> usize {
        self.actor(name).plays.asked().len()
    }

    fn session(self: &Arc<Self>, change: impl FnOnce(&mut SessionSettings)) -> (Session, Keeps) {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let (name, main) = &self.actors[0];
        let (provider, model) = name.split_once('/').expect("provider/model");
        let mut set = settings(&cwd);
        set.provider = provider.to_owned();
        set.model = model.to_owned();
        set.reasoning = main.profile.clone();
        set.providers = Some(self.clone());
        change(&mut set);
        let plays = main.plays.clone();
        (session_with_settings(&cwd, &keeps, set, plays), keeps)
    }
}

impl crate::session::Providers for Stage {
    fn resolve(&self, spec: &str) -> super::super::Result<crate::session::ResolvedProvider> {
        let known = self.actors.iter().find(|(name, _)| *name == spec);
        let Some((_, actor)) = known else {
            return Err(Error::Invalid(format!("no model named `{spec}`")));
        };
        let (provider, model) = spec.split_once('/').expect("provider/model");
        Ok((
            actor.plays.clone(),
            crate::session::ModelChoice {
                provider: provider.to_owned(),
                model: model.to_owned(),
                api: format!("{provider}_api"),
            },
            actor.profile.clone(),
        ))
    }

    fn asks_before_backup(&self) -> bool {
        self.asks
    }

    fn backups(&self, _model: &crate::session::ModelChoice) -> Vec<ResolvedModel> {
        self.actors[1..]
            .iter()
            .map(|(name, _)| {
                let (provider, id) = name.split_once('/').expect("provider/model");
                ResolvedModel {
                    provider: provider.to_owned(),
                    id: id.to_owned(),
                }
            })
            .collect()
    }
}

const MAIN: &str = "alpha/main";
const FIRST: &str = "beta/first";
const SECOND: &str = "gamma/second";

fn status(status: u16) -> Error {
    Error::Status {
        status,
        message: format!("HTTP {status}"),
        retry_after_ms: None,
        api_error: None,
    }
}

/// Every attempt the retries allow, each failing with `error`.
fn down(error: &Error) -> Script {
    let attempts = RetryPolicy::immediate().max_attempts;
    (0..attempts).map(|_| vec![Err(error.clone())]).collect()
}

fn answers(text: &str) -> Script {
    vec![saying(text, FinishReason::STOP)]
}

async fn say(session: &mut Session, text: &str) -> super::super::Result<super::super::Turn> {
    session.send(text, &CancellationToken::new()).await
}

/// The text of the last reply.
fn said(session: &Session) -> String {
    let last = session.messages().pop().expect("a message");
    assert!(matches!(last, Message::Assistant { .. }), "{last:?}");
    last.text()
}

/// Each switch the log holds: the model it went to, the one it left, and why.
fn switches(keeps: &Keeps) -> Vec<(String, String, String)> {
    let told = committed(keeps).into_iter().filter_map(|event| {
        let EventPayload::ModelChanged {
            provider,
            model,
            reason: servo_agent_plugin_sdk::ModelChangeReason::Backup,
            from: Some(from),
            error_kind: Some(kind),
            ..
        } = event.payload
        else {
            return None;
        };
        let from = format!("{}/{}", from.provider, from.model);
        Some((
            format!("{provider}/{model}"),
            from,
            kind.as_str().to_owned(),
        ))
    });
    told.collect()
}

/// Each backup the log says was passed over, and why.
fn skipped(keeps: &Keeps) -> Vec<(String, String)> {
    let told = committed(keeps).into_iter().filter_map(|event| {
        let EventPayload::ModelBackupSkipped {
            provider,
            model,
            reason,
            ..
        } = event.payload
        else {
            return None;
        };
        Some((format!("{provider}/{model}"), reason))
    });
    told.collect()
}

fn switch(to: &str, from: &str, kind: &str) -> (String, String, String) {
    (to.to_owned(), from.to_owned(), kind.to_owned())
}

/// How many requests were never closed, how many were answered, and how many ended a turn.
fn ends(keeps: &Keeps) -> (usize, usize, usize) {
    let count = |wanted: fn(&EventPayload) -> bool| committed_of(keeps, wanted).len();
    let sent = count(|payload| matches!(payload, EventPayload::ModelRequest { .. }));
    let retried = count(|payload| matches!(payload, EventPayload::ModelRetry { .. }));
    let answered = count(|payload| matches!(payload, EventPayload::ModelResponse { .. }));
    let failed = count(|payload| matches!(payload, EventPayload::ModelError { .. }));
    (sent - retried - answered - failed, answered, failed)
}

#[tokio::test]
async fn a_provider_that_is_down_hands_the_turn_to_the_backup() {
    for (error, kind) in [
        (status(429), "rate_limit"),
        (status(529), "overloaded"),
        (status(500), "server"),
        (Error::Connect("refused".to_owned()), "connect"),
        (Error::Timeout("no answer".to_owned()), "timeout"),
    ] {
        let stage = Arc::new(Stage::new([
            (MAIN, down(&error)),
            (FIRST, answers("from the backup")),
        ]));
        let (mut session, keeps) = stage.session(|_| {});

        say(&mut session, "hello")
            .await
            .expect("the backup answers");

        assert_eq!(said(&session), "from the backup", "{error}");
        assert_eq!(session.model_selector(), FIRST);
        assert_eq!(switches(&keeps), [switch(FIRST, MAIN, kind)]);
        // The failed request is closed as a retry, and the turn has no error in it.
        assert_eq!(ends(&keeps), (0, 1, 0), "{error}");
        let max = RetryPolicy::immediate().max_attempts as usize;
        assert_eq!((stage.asked(MAIN), stage.asked(FIRST)), (max, 1));
    }
}

#[tokio::test]
async fn a_failure_that_another_provider_would_not_fix_stays_where_it_is() {
    let mut said = servo_agent_plugin_sdk::ApiError::default();
    said.kind = Some("insufficient_quota".to_owned());
    let quota = Error::Status {
        status: 429,
        message: "out of credit".to_owned(),
        retry_after_ms: None,
        api_error: Some(Box::new(said)),
    };
    for error in [status(401), status(403), status(400), quota] {
        let stage = Arc::new(Stage::new([
            (MAIN, vec![vec![Err(error.clone())]]),
            (FIRST, answers("never asked")),
        ]));
        let (mut session, keeps) = stage.session(|_| {});

        say(&mut session, "hello")
            .await
            .expect_err("the turn fails");

        assert_eq!(session.model_selector(), MAIN, "{error}");
        assert_eq!(stage.asked(FIRST), 0);
        assert!(switches(&keeps).is_empty() && skipped(&keeps).is_empty());
    }
}

/// What was said already would be said twice, so a reply that breaks off is not handed on.
#[tokio::test]
async fn a_reply_that_had_started_is_not_handed_to_a_backup() {
    let broken = vec![
        Ok(ModelDelta::Text(TextDelta::new("half a sen".to_owned()))),
        Err(Error::Stream("cut off".to_owned())),
    ];
    let stage = Arc::new(Stage::new([
        (MAIN, vec![broken]),
        (FIRST, answers("never asked")),
    ]));
    let (mut session, keeps) = stage.session(|_| {});

    let _ = say(&mut session, "hello").await;

    assert_eq!(session.model_selector(), MAIN);
    assert_eq!(stage.asked(FIRST), 0);
    assert!(switches(&keeps).is_empty());
}

#[tokio::test]
async fn a_backup_takes_over_between_the_requests_of_one_turn_and_stays() {
    let mut main = vec![running("echo from-the-main-model")];
    main.extend(down(&status(503)));
    let stage = Arc::new(Stage::new([
        (MAIN, main),
        (FIRST, [answers("finished"), answers("and again")].concat()),
    ]));
    let (mut session, keeps) = stage.session(|_| {});

    say(&mut session, "run it")
        .await
        .expect("the backup ends it");
    assert_eq!(said(&session), "finished");
    let seen = serde_json::to_string(&stage.actor(FIRST).plays.asked()[0].messages);
    let seen = seen.expect("messages serialize");
    assert!(seen.contains("from-the-main-model"), "{seen}");

    say(&mut session, "more").await.expect("it still answers");
    assert_eq!(said(&session), "and again");
    assert_eq!(switches(&keeps).len(), 1, "it stays on the backup");
}

#[tokio::test]
async fn backups_are_tried_in_order_and_twice_each() {
    let stage = Arc::new(Stage::new([
        (MAIN, down(&status(529))),
        (FIRST, down(&status(500))),
        (SECOND, answers("the second one")),
    ]));
    let (mut session, keeps) = stage.session(|_| {});

    say(&mut session, "hello")
        .await
        .expect("one of them answers");

    assert_eq!(said(&session), "the second one");
    assert_eq!(stage.asked(FIRST), 2);
    let expected = [
        switch(FIRST, MAIN, "overloaded"),
        switch(SECOND, FIRST, "server"),
    ];
    assert_eq!(switches(&keeps), expected);
}

#[tokio::test]
async fn when_nothing_works_the_turn_ends_with_the_first_error_on_the_first_model() {
    let stage = Arc::new(
        Stage::new([
            (MAIN, down(&status(529))),
            (FIRST, down(&Error::Connect("refused".to_owned()))),
            (SECOND, Vec::new()),
        ])
        .unprepared(SECOND, "no key"),
    );
    let (mut session, keeps) = stage.session(|_| {});

    let error = say(&mut session, "hello").await.expect_err("nothing works");

    let told = error.to_string();
    assert!(told.contains("HTTP 529"), "{told}");
    assert!(
        told.contains("No backup model worked: beta/first:"),
        "{told}"
    );
    assert!(told.contains("refused; gamma/second: no key"), "{told}");
    assert_eq!(session.model_selector(), MAIN);
    let back = switches(&keeps).pop().expect("it went back");
    assert_eq!(back, switch(MAIN, FIRST, "connect"));
    assert_eq!(skipped(&keeps), [(SECOND.to_owned(), "no key".to_owned())]);
    assert_eq!(ends(&keeps), (0, 0, 1), "one error ends the turn");
}

#[tokio::test]
async fn when_the_backup_goes_down_the_main_model_is_tried_first() {
    let mut main = down(&status(529));
    main.extend(answers("back again"));
    let mut first = answers("from the backup");
    first.extend(down(&status(500)));
    let stage = Arc::new(Stage::new([
        (MAIN, main),
        (FIRST, first),
        (SECOND, answers("never asked")),
    ]));
    let (mut session, keeps) = stage.session(|_| {});
    say(&mut session, "one").await.expect("the backup answers");

    say(&mut session, "two")
        .await
        .expect("the main one answers");

    assert_eq!(said(&session), "back again");
    assert_eq!(session.model_selector(), MAIN);
    assert_eq!(stage.asked(SECOND), 0);
    assert_eq!(switches(&keeps).len(), 2);
}

#[tokio::test]
async fn choosing_the_backup_makes_it_the_main_model() {
    let mut first = answers("from the backup");
    first.extend(down(&status(500)));
    let mut main = down(&status(529));
    main.extend(down(&status(529)));
    let stage = Arc::new(Stage::new([
        (MAIN, main),
        (FIRST, first),
        (SECOND, answers("the second one")),
    ]));
    let (mut session, keeps) = stage.session(|_| {});
    let model = session.shared_model();
    session.share_model(&model);
    assert_eq!(model.main(), None);
    say(&mut session, "one").await.expect("the backup answers");
    assert_eq!(model.get(), FIRST);
    assert_eq!(model.main().as_deref(), Some(MAIN), "surfaces say so");
    session.set_model(FIRST).await.expect("it can be chosen");
    assert_eq!(model.main(), None);

    say(&mut session, "two").await.expect("a backup answers");

    // The stage gives every model the same backups, so what was the main one is not among
    // those of the model that was chosen.
    let last = switches(&keeps).pop().expect("a switch");
    assert_eq!(last, switch(SECOND, FIRST, "server"));
}

#[tokio::test]
async fn a_hook_can_refuse_a_backup() {
    let stage = Arc::new(Stage::new([
        (MAIN, down(&status(529))),
        (FIRST, answers("never asked")),
        (SECOND, answers("the second one")),
    ]));
    let (mut session, keeps) = stage.session(|set| {
        let refuses = |payload: &HookPayload| {
            let payload = serde_json::to_string(payload).expect("a payload serializes");
            if payload.contains("first") && !payload.contains("second") {
                HookOutcome::Block {
                    reason: "not that one".to_owned(),
                }
            } else {
                HookOutcome::Continue
            }
        };
        set.hooks = vec![handled("gate", HookPoint::PreModelSwitch, refuses)];
    });

    say(&mut session, "hello").await.expect("the other answers");

    assert_eq!(said(&session), "the second one");
    let (model, why) = skipped(&keeps).pop().expect("one was passed over");
    assert_eq!(model, FIRST);
    assert!(why.contains("not that one"), "{why}");
    assert_eq!(stage.asked(FIRST), 0);
}

#[tokio::test]
async fn a_backup_too_small_for_the_conversation_is_passed_over() {
    let small = ReasoningProfile {
        context_window: Some(10),
        ..Default::default()
    };
    let stage = Arc::new(
        Stage::new([(MAIN, down(&status(529))), (FIRST, answers("never asked"))])
            .profiled(FIRST, small),
    );
    let (mut session, keeps) = stage.session(|_| {});

    let long = "a long question ".repeat(100);
    say(&mut session, &long).await.expect_err("nothing is left");

    let (_, why) = skipped(&keeps).pop().expect("it was passed over");
    assert!(why.contains("context window is 10 tokens"), "{why}");
    assert_eq!(session.model_selector(), MAIN);
    assert!(switches(&keeps).is_empty(), "it never left");
}

#[tokio::test]
async fn a_cost_limit_keeps_a_backup_with_no_price_out() {
    let stage = Arc::new(Stage::new([
        (MAIN, down(&status(529))),
        (FIRST, answers("never asked")),
        (SECOND, answers("priced")),
    ]));
    let (mut session, keeps) = stage.session(|_| {});
    let price = || Pricing::per_mtok(1.0, 1.0).expect("a price");
    let prices = PriceTable::new()
        .with_model("alpha", "main", price())
        .with_model("gamma", "second", price());
    let cap = servo_agent_plugin_sdk::SpendCap::new(None, None, Some(1_000_000));
    let id = session.id().clone();
    session.place.tree.configure(&id, cap, prices);

    say(&mut session, "hello")
        .await
        .expect("the priced one answers");

    assert_eq!(said(&session), "priced");
    let why = "a cost limit is set, and its price is not known".to_owned();
    assert_eq!(skipped(&keeps), [(FIRST.to_owned(), why)]);
}

#[tokio::test]
async fn the_effort_goes_along_where_the_backup_has_it_and_is_not_remembered() {
    for (levels, sent) in [
        (&["low", "high"][..], Some("high")),
        (&["low"][..], Some("low")),
    ] {
        let stage = Arc::new(
            Stage::new([(MAIN, down(&status(529))), (FIRST, answers("hi"))])
                .profiled(MAIN, reasoning_profile(Some("low"), &["low", "high"]))
                .profiled(FIRST, reasoning_profile(Some("low"), levels)),
        );
        let (mut session, keeps) = stage.session(|set| {
            set.reasoning_effort = Some("high".parse().expect("a level"));
        });

        say(&mut session, "hello")
            .await
            .expect("the backup answers");

        let asked = asked_efforts(&stage.actor(FIRST).plays);
        assert_eq!(asked, [sent.map(str::to_owned)], "{levels:?}");
        assert_eq!(remembered(&keeps.events(), FIRST), None);
    }
}

#[tokio::test]
async fn a_key_in_the_reason_of_a_skipped_backup_is_not_told() {
    let stage = Arc::new(
        Stage::new([(MAIN, down(&status(529))), (FIRST, Vec::new())])
            .unprepared(FIRST, "session-secret was refused"),
    );
    let (mut session, keeps) = stage.session(|_| {});
    session.set_redaction(test_redaction());

    let error = say(&mut session, "hello").await.expect_err("nothing works");

    assert!(!error.to_string().contains("session-secret"), "{error}");
    let events = serde_json::to_string(&keeps.events()).expect("the events serialize");
    assert!(!events.contains("session-secret"), "{events}");
}

#[tokio::test]
async fn an_interrupt_while_a_backup_gets_ready_ends_the_turn() {
    let mut stage = Stage::new([(MAIN, down(&status(529))), (FIRST, Vec::new())]);
    stage.actors[1].1.plays = Plays::gated([]);
    let stage = Arc::new(stage);
    let (mut session, keeps) = stage.session(|_| {});
    let cancel = CancellationToken::new();
    let stop = async {
        while stage.actor(FIRST).plays.prepares() == 0 {
            tokio::task::yield_now().await;
        }
        cancel.cancel();
    };

    let (turn, ()) = tokio::join!(session.send("hello", &cancel), stop);

    let turn = turn.expect("an interrupted turn is a turn");
    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Interrupted);
    assert_eq!(session.model_selector(), MAIN);
    assert!(switches(&keeps).is_empty() && skipped(&keeps).is_empty());
}

/// Say `hello` and answer each question about a backup with the next of `answers`: the
/// choice at that place, or a refusal to say.
async fn answering(
    session: &mut Session,
    keeps: &Keeps,
    answers: &[Option<usize>],
) -> super::super::Result<super::super::Turn> {
    let owner = Arc::clone(&session.approvals);
    let replies = async {
        for (turn, answer) in answers.iter().enumerate() {
            let (id, choices) = loop {
                if let Some(asked) = questions(keeps).into_iter().nth(turn)
                    && owner.pending_questions() > 0
                {
                    break asked;
                }
                tokio::task::yield_now().await;
            };
            let reply = match answer {
                Some(at) => servo_agent_plugin_sdk::QuestionReply::AnsweredChoices {
                    choices: vec![choices[*at].clone()],
                    context: None,
                },
                None => servo_agent_plugin_sdk::QuestionReply::Declined,
            };
            owner.resolve_question(&id, reply).expect("it is pending");
        }
    };
    let cancel = CancellationToken::new();
    let (turn, ()) = tokio::join!(session.send("hello", &cancel), replies);
    turn
}

/// The questions the log holds, with their choices.
fn questions(keeps: &Keeps) -> Vec<(servo_agent_plugin_sdk::QuestionId, Vec<String>)> {
    let asked = keeps.events().into_iter().filter_map(|event| {
        let EventPayload::QuestionRequested {
            question_id,
            choices,
            ..
        } = event.payload
        else {
            return None;
        };
        Some((question_id, choices))
    });
    asked.collect()
}

fn attended(session: &Session) {
    session.approvals.set_report(
        crate::session::ApprovalReport::new(servo_agent_plugin_sdk::ApprovalPolicy::Never)
            .with_asks(true),
    );
}

#[tokio::test]
async fn the_owner_is_asked_before_the_first_backup_and_not_before_the_next() {
    let stage = Stage::new([
        (MAIN, down(&status(529))),
        (FIRST, down(&status(500))),
        (SECOND, answers("the second one")),
    ]);
    let (mut session, keeps) = Arc::new(stage.asking()).session(|_| {});
    attended(&session);

    let turn = answering(&mut session, &keeps, &[Some(0)]).await;

    turn.expect("a backup answers");
    assert_eq!(said(&session), "the second one");
    let [(_, choices)] = &questions(&keeps)[..] else {
        panic!("one question: {:?}", questions(&keeps));
    };
    assert_eq!(
        choices,
        &["Switch to beta/first", "Keep trying alpha/main", "Stop"]
    );
}

#[tokio::test]
async fn keeping_on_asks_the_same_model_again_and_then_the_owner() {
    let mut main = down(&status(529));
    main.extend(down(&status(529)));
    main.extend(answers("there it is"));
    let stage = Arc::new(Stage::new([(MAIN, main), (FIRST, answers("never asked"))]).asking());
    let (mut session, keeps) = stage.session(|_| {});
    attended(&session);

    let turn = answering(&mut session, &keeps, &[Some(1), Some(1)]).await;

    turn.expect("the main one answers in the end");
    assert_eq!(said(&session), "there it is");
    assert_eq!(stage.asked(FIRST), 0);
    assert_eq!(questions(&keeps).len(), 2);
    assert_eq!(ends(&keeps), (0, 1, 0), "each failed request is closed");
}

#[tokio::test]
async fn stopping_or_saying_nothing_ends_the_turn_with_the_error() {
    for answer in [Some(2), None] {
        let stage = Stage::new([(MAIN, down(&status(529))), (FIRST, answers("never asked"))]);
        let stage = Arc::new(stage.asking());
        let (mut session, keeps) = stage.session(|_| {});
        attended(&session);

        let error = answering(&mut session, &keeps, &[answer]).await;

        let error = error.expect_err("the turn fails").to_string();
        assert!(!error.contains("backup"), "{error}");
        assert_eq!(session.model_selector(), MAIN);
        assert_eq!((stage.asked(FIRST), ends(&keeps)), (0, (0, 0, 1)));
    }
}

#[tokio::test]
async fn with_nobody_to_ask_it_does_not_switch_and_says_so() {
    let stage = Stage::new([(MAIN, down(&status(529))), (FIRST, answers("never asked"))]);
    let stage = Arc::new(stage.asking());
    let (mut session, keeps) = stage.session(|_| {});

    let error = say(&mut session, "hello").await.expect_err("it fails");

    let error = error.to_string();
    assert!(error.contains("nobody was there to ask"), "{error}");
    assert!(questions(&keeps).is_empty());
    assert_eq!(stage.asked(FIRST), 0);
}

/// An agent has nobody at it: the owner of the session above it is asked, by its name,
/// and both the question and the answer are in that session's log.
#[tokio::test]
async fn an_agent_asks_the_owner_of_the_session_above_it() {
    let above = Keeps::default();
    let cwd = std::env::temp_dir();
    let mut top = session_with(&cwd, &above, Arc::new(UnusedProvider));
    attended(&top);
    let shared = Arc::new(crate::Permissions::default());
    top.set_permissions(Arc::clone(&shared));

    let stage = Stage::new([
        (MAIN, down(&status(529))),
        (FIRST, answers("from the backup")),
    ]);
    let (mut agent, keeps) = Arc::new(stage.asking()).session(|_| {});
    agent.join(crate::child::Place {
        agent: Some(servo_agent_plugin_sdk::AskingAgent::new("2", "checker")),
        ..Default::default()
    });
    agent.permissions = shared;
    let owner = Arc::clone(&top.approvals);
    let reply = async {
        while owner.pending_questions() == 0 {
            tokio::task::yield_now().await;
        }
        let (id, choices) = questions(&above).remove(0);
        let reply = servo_agent_plugin_sdk::QuestionReply::AnsweredChoices {
            choices: vec![choices[0].clone()],
            context: None,
        };
        owner.resolve_question(&id, reply).expect("it is pending");
    };

    let (turn, ()) = tokio::join!(say(&mut agent, "hello"), reply);

    turn.expect("the backup answers");
    assert_eq!(said(&agent), "from the backup");
    assert!(questions(&keeps).is_empty(), "its own log has no question");
    let asked = serde_json::to_string(&above.events()).expect("the events serialize");
    assert!(
        asked.contains("Agent 2 (checker): alpha is overloaded"),
        "{asked}"
    );
}

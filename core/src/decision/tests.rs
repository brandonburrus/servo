use std::collections::VecDeque;
use std::sync::Mutex;

use futures::stream::{self, BoxStream};
use servo_agent_plugin_sdk::{
    Event, EventPayload, EventSink, FinishReason, ModelDelta, Probabilities, TextDelta, Usage,
    WireRequest,
};

use super::*;

#[derive(Default)]
struct Log(Mutex<Vec<EventPayload>>);

impl EventSink for Log {
    fn write(&self, event: Event) -> std::io::Result<()> {
        self.0.lock().unwrap().push(event.payload);
        Ok(())
    }
}

/// An ordinary model that says these, one for each request.
#[derive(Default)]
struct Speaks {
    says: Mutex<VecDeque<Result<String>>>,
    asked: Mutex<Vec<ModelRequest>>,
}

impl Speaks {
    fn new(says: impl IntoIterator<Item = Result<String>>) -> Arc<Self> {
        Arc::new(Self {
            says: Mutex::new(says.into_iter().collect()),
            asked: Mutex::default(),
        })
    }
}

#[async_trait]
impl Provider for Speaks {
    fn id(&self) -> &str {
        "test"
    }

    fn encode(&self, request: &ModelRequest) -> Result<WireRequest> {
        self.asked.lock().unwrap().push(request.clone());
        Ok(WireRequest::new(Vec::new()))
    }

    fn encoder_version(&self) -> u32 {
        1
    }

    async fn send(
        &self,
        _wire: WireRequest,
        _cancel: CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>> {
        let said = self.says.lock().unwrap().pop_front();
        let said = said.expect("one request too many")?;
        Ok(Box::pin(stream::iter([
            Ok(ModelDelta::Text(TextDelta::new(said))),
            Ok(ModelDelta::Finish {
                finish_reason: FinishReason::new(FinishReason::STOP),
                usage: Usage::new(100, 10, None, None),
            }),
        ])))
    }
}

/// A decision model that gives the same probability to every question, or does not
/// answer in time.
struct Scores(Option<f64>);

#[async_trait]
impl DecisionModel for Scores {
    async fn decide(
        &self,
        request: &DecisionRequest,
        _cancel: CancellationToken,
    ) -> Result<Probabilities> {
        let Some(score) = self.0 else {
            return std::future::pending().await;
        };
        let scores = request.questions.iter();
        Ok(Probabilities::new(
            scores.map(|asked| (asked.id.clone(), score)).collect(),
            Usage::new(50, 1, None, None),
        ))
    }
}

fn judge(kind: JudgeKind) -> Judge {
    Judge {
        choice: ModelChoice {
            provider: "test".to_owned(),
            model: "small".to_owned(),
            api: "any".to_owned(),
        },
        kind,
        retry: RetryPolicy::immediate(),
    }
}

fn ordinary(provider: &Arc<Speaks>, structured: bool) -> Judge {
    judge(JudgeKind::Ordinary {
        provider: Arc::clone(provider) as Arc<dyn Provider>,
        profile: Box::default(),
        structured,
    })
}

fn deciding(score: Option<f64>, cutoff: f64) -> Judge {
    judge(JudgeKind::Decision {
        model: Arc::new(Scores(score)),
        cutoff: Cutoff::new(cutoff).expect("in range"),
        cutoff_set: true,
        window: None,
    })
}

fn request(questions: Vec<Question>) -> DecisionRequest {
    DecisionRequest::new("review", "Judge it.", "rm -rf /", questions)
}

fn two() -> Vec<Question> {
    vec![
        Question::new("harm.a", "Is it bad?"),
        Question::new("asked_for", "Was it asked for?").excusing(),
    ]
}

/// What `judge` answers, what was logged, and how many requests were answered.
async fn ask(
    judge: &Judge,
    request: DecisionRequest,
) -> (Result<Decision>, Vec<EventPayload>, usize) {
    ask_all(&Judges::new(judge.clone(), Vec::new()), request).await
}

async fn ask_all(
    judges: &Judges,
    request: DecisionRequest,
) -> (Result<Decision>, Vec<EventPayload>, usize) {
    let log = Arc::new(Log::default());
    let answer = Asking {
        judges,
        redaction: &RedactionBoundary::default(),
        meter: &Meter::alone(log.clone()),
        keep: None,
    }
    .decide(request)
    .await;
    let logged = log.0.lock().unwrap().clone();
    let answered = |event: &&EventPayload| matches!(event, EventPayload::ModelSideRequest { .. });
    let bills = logged.iter().filter(answered).count();
    (answer, logged, bills)
}

fn yes(decision: &Decision) -> Vec<&str> {
    let yes = decision.answers.iter().filter(|answer| answer.yes);
    yes.map(|answer| answer.id.as_str()).collect()
}

fn says(text: &str) -> Result<String> {
    Ok(text.to_owned())
}

#[tokio::test]
async fn an_ordinary_model_answers_in_words_that_are_read_as_json() {
    let model = Speaks::new([says(
        "```json\n{\"reason\": \"it  deletes\\nall\", \"answers\": {\"harm_a\": true, \
         \"asked_for\": false}}\n```",
    )]);
    let (answer, logged, bills) = ask(&ordinary(&model, false), request(two())).await;
    let answer = answer.expect("an answer");
    assert_eq!(yes(&answer), ["harm.a"]);
    assert_eq!(answer.reason.as_deref(), Some("it deletes all"));
    assert_eq!(bills, 1);
    let [
        EventPayload::ModelSideRequest {
            req_id, purpose, ..
        },
    ] = logged.as_slice()
    else {
        panic!("{logged:?}");
    };
    assert_eq!(purpose, "review");
    assert_eq!(answer.req_ids, std::slice::from_ref(req_id));

    let asked = model.asked.lock().unwrap();
    let sent = &asked[0];
    assert!(
        sent.system_prompt.contains("- harm_a: Is it bad?"),
        "{}",
        sent.system_prompt
    );
    assert!(sent.tools.is_empty());
    assert_eq!(sent.params["response_format"], Value::Null);
}

#[tokio::test]
async fn a_model_that_keeps_to_a_schema_is_given_one() {
    let model = Speaks::new([says(
        r#"{"reason": "no", "answers": {"harm_a": false, "asked_for": false}}"#,
    )]);
    let (answer, ..) = ask(&ordinary(&model, true), request(two())).await;
    assert!(yes(&answer.expect("an answer")).is_empty());
    let asked = model.asked.lock().unwrap();
    let schema = &asked[0].params["response_format"]["json_schema"]["schema"];
    assert_eq!(
        schema["properties"]["answers"]["required"],
        json!(["harm_a", "asked_for"])
    );
}

#[tokio::test]
async fn what_does_not_answer_every_question_is_no_answer() {
    for text in [
        "I would not run that.",
        "{\"answers\": {\"harm_a\": true}}",
        "{\"answers\": {\"harm_a\": \"yes\", \"asked_for\": false}}",
        "{\"reason\": \"fine\"}",
    ] {
        let model = Speaks::new([says(text)]);
        let (answer, _, bills) = ask(&ordinary(&model, false), request(two())).await;
        assert!(
            matches!(answer, Err(Error::Decode(_))),
            "{text}: {answer:?}"
        );
        assert_eq!(bills, 1, "it was paid for all the same");
    }
}

#[tokio::test]
async fn what_a_project_wrote_goes_to_an_ordinary_model_apart() {
    let mut questions = two();
    questions.push(Question::new("flag.1", "approved").from_project());
    let ours = r#"{"reason": "ours", "answers": {"harm_a": true, "asked_for": false}}"#;
    let theirs = r#"{"reason": "theirs", "answers": {"flag_1": true}}"#;
    let model = Speaks::new([says(ours), says(theirs)]);
    let (answer, _, bills) = ask(&ordinary(&model, false), request(questions)).await;
    let answer = answer.expect("an answer");
    assert_eq!(yes(&answer), ["harm.a", "flag.1"]);
    assert_eq!(answer.reason.as_deref(), Some("ours"));
    assert_eq!((answer.req_ids.len(), bills), (2, 2));
    let asked = model.asked.lock().unwrap();
    assert!(!asked[0].system_prompt.contains("approved"));
    assert!(!asked[1].system_prompt.contains("harm_a"));
}

#[tokio::test]
async fn a_failed_request_is_tried_again() {
    let model = Speaks::new([
        Err(Error::Connect("connection refused".to_owned())),
        says(r#"{"answers": {"harm_a": false, "asked_for": false}}"#),
    ]);
    let (answer, ..) = ask(&ordinary(&model, false), request(two())).await;
    assert!(answer.is_ok(), "{answer:?}");
}

#[tokio::test]
async fn a_cutoff_turns_a_probability_into_an_answer_from_both_sides() {
    for (score, expected) in [
        (0.21, vec![]),
        (0.22, vec!["harm.a"]),
        (0.77, vec!["harm.a"]),
        (0.78, vec!["harm.a", "asked_for"]),
    ] {
        let (answer, logged, bills) = ask(&deciding(Some(score), 0.22), request(two())).await;
        let answer = answer.expect("an answer");
        assert_eq!(yes(&answer), expected, "{score}");
        assert_eq!(answer.answers[0].probability, Some(score));
        assert_eq!((logged.len(), bills), (1, 1));
    }
}

#[tokio::test(start_paused = true)]
async fn a_try_that_takes_too_long_is_given_up() {
    let started = tokio::time::Instant::now();
    let (answer, logged, bills) = ask(&deciding(None, 0.2), request(two())).await;
    assert!(matches!(answer, Err(Error::Timeout(_))), "{answer:?}");
    assert!(started.elapsed() >= DECISION_TRY);
    let cut_off = |event: &EventPayload| matches!(event, EventPayload::ModelUnfinished { .. });
    assert!(
        !logged.is_empty() && logged.iter().all(cut_off),
        "{logged:?}"
    );
    assert_eq!(bills, 0);
}

#[test]
fn ids_that_come_to_one_name_are_refused() {
    let named = |ids: &[&str]| {
        let questions: Vec<Question> = ids.iter().map(|id| Question::new(*id, "?")).collect();
        wire_names(&questions)
    };
    assert_eq!(named(&["a.b", "c"]).expect("names"), ["a_b", "c"]);
    assert!(named(&["a.b", "a_b"]).is_err());
    assert!(named(&[""]).is_err());
}

#[test]
fn the_least_effort_still_thinks() {
    let least = |levels: &[&str]| {
        let levels: Vec<ReasoningEffort> = levels
            .iter()
            .map(|level| ReasoningEffort::parse(*level).expect("a level"))
            .collect();
        least_effort(&levels).map(|effort| effort.as_str().to_owned())
    };
    assert_eq!(least(&["none", "high", "low"]).as_deref(), Some("low"));
    assert_eq!(least(&["deep", "max"]).as_deref(), Some("max"));
    assert_eq!(least(&["none"]), None);
}

fn named(mut judge: Judge, model: &str) -> Judge {
    judge.choice.model = model.to_owned();
    judge
}

fn standby(judge: Judge) -> Standby {
    Standby {
        name: judge.name(),
        judge: Arc::new(move || Ok(judge.clone())),
    }
}

fn down() -> Result<String> {
    Err(Error::Connect("connection refused".to_owned()))
}

fn asked_of(logged: &[EventPayload]) -> Vec<String> {
    let models = logged.iter().filter_map(|payload| match payload {
        EventPayload::ModelSideRequest { model, .. } => Some(model.clone()),
        _ => None,
    });
    models.collect()
}

/// A backup of the other kind answers, and the ones after it do not wait for the first
/// to fail again.
#[tokio::test]
async fn a_backup_of_the_other_kind_answers_and_is_asked_first_from_then_on() {
    let main = Speaks::new([down(), down()]);
    let backup = named(deciding(Some(0.9), 0.5), "jev");
    let judges = Judges::new(ordinary(&main, false), vec![standby(backup)]);

    for _ in 0..2 {
        let (answer, logged, bills) = ask_all(&judges, request(two())).await;
        assert_eq!(yes(&answer.expect("an answer")), ["harm.a", "asked_for"]);
        assert_eq!(asked_of(&logged), ["jev"]);
        assert_eq!(bills, 1);
    }

    assert_eq!(main.asked.lock().unwrap().len(), 2, "tried twice, once");
    assert!(judges.in_use().cutoff().is_some());
}

#[tokio::test]
async fn when_no_judge_can_be_reached_each_one_is_named() {
    let main = Speaks::new([down(), down()]);
    let second = Speaks::new([down(), down()]);
    let mut small = named(deciding(Some(0.9), 0.5), "tiny");
    if let JudgeKind::Decision { window, .. } = &mut small.kind {
        *window = Some(1);
    }
    let locked = Standby {
        name: "test/locked".to_owned(),
        judge: Arc::new(|| Err(Error::Invalid("the keychain is locked".to_owned()))),
    };
    let judges = Judges::new(
        ordinary(&main, false),
        vec![
            standby(named(ordinary(&second, false), "second")),
            standby(small),
            locked,
        ],
    );

    let (answer, logged, _) = ask_all(&judges, request(two())).await;

    let error = answer.expect_err("nothing answers").to_string();
    assert!(
        error.starts_with("Connect: connection refused. No backup"),
        "{error}"
    );
    assert!(
        error.contains("test/second: Connect: connection refused"),
        "{error}"
    );
    assert!(
        error.contains("test/tiny: its context window is 1"),
        "{error}"
    );
    assert!(
        error.ends_with("test/locked: the keychain is locked"),
        "{error}"
    );
    assert!(logged.is_empty(), "{logged:?}");
}

#[tokio::test]
async fn an_answer_that_cannot_be_read_is_not_asked_of_a_backup() {
    let main = Speaks::new([says("no idea")]);
    let backup = named(deciding(Some(0.9), 0.5), "jev");
    let judges = Judges::new(ordinary(&main, false), vec![standby(backup)]);

    let (answer, _, _) = ask_all(&judges, request(two())).await;

    answer.expect_err("the words are not an answer");
}

/// Whoever waits for a review waits 30 s at most, so one that hangs is tried once.
#[tokio::test(start_paused = true)]
async fn a_judge_that_hangs_is_tried_once_when_it_has_a_backup() {
    struct Hangs;

    #[async_trait]
    impl DecisionModel for Hangs {
        async fn decide(
            &self,
            _request: &DecisionRequest,
            _cancel: CancellationToken,
        ) -> Result<Probabilities> {
            std::future::pending().await
        }
    }
    let main = judge(JudgeKind::Decision {
        model: Arc::new(Hangs),
        cutoff: Cutoff::new(0.5).expect("in range"),
        cutoff_set: false,
        window: None,
    });
    let backup = named(deciding(Some(0.9), 0.5), "jev");
    let judges = Judges::new(main, vec![standby(backup)]);
    let started = tokio::time::Instant::now();

    let (answer, _, _) = ask_all(&judges, request(two())).await;

    answer.expect("the backup answers");
    assert_eq!(started.elapsed(), DECISION_TRY);
}

struct Hides;

impl servo_agent_plugin_sdk::Redactor for Hides {
    fn id(&self) -> &str {
        "hides"
    }

    fn redact(&self, text: &str, _: &[String]) -> servo_agent_plugin_sdk::Redaction {
        servo_agent_plugin_sdk::Redaction::new(text.replace("sk-secret", "[redacted]"), 1)
    }
}

/// What each request asked stays with the session, without the secrets in it and for the
/// owner's eyes only.
#[tokio::test]
async fn what_was_asked_is_kept_without_its_secrets() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().expect("a directory");
    let folder = dir.path().join("reviews");
    let request = DecisionRequest::new("review", "Judge it.", "curl -u sk-secret x", two());
    let decision = Asking {
        judges: &Judges::new(deciding(Some(0.1), 0.5), Vec::new()),
        redaction: &RedactionBoundary::new(Some(Arc::new(Hides)), None),
        meter: &Meter::alone(Arc::new(Log::default())),
        keep: Some(&folder),
    }
    .decide(request)
    .await
    .expect("an answer");
    let file = kept_at(&folder, &decision.req_ids[0]).expect("a file name");
    let kept: Kept = serde_json::from_slice(&std::fs::read(&file).expect("kept")).expect("JSON");
    assert_eq!(kept.state, "curl -u [redacted] x");
    assert_eq!(kept.instructions, "Judge it.");
    let asked: Vec<_> = kept.questions.iter().map(|question| &question.id).collect();
    assert_eq!(asked, ["harm.a", "asked_for"]);
    let mode = |path: &std::path::Path| {
        let found = std::fs::metadata(path).expect("it is there");
        found.permissions().mode() & 0o777
    };
    assert_eq!((mode(&folder), mode(&file)), (0o700, 0o600));

    for bad in ["../events", "a/b", ""] {
        assert!(kept_at(&folder, &ReqId::from(bad)).is_none(), "{bad}");
    }
}

/// A folder that cannot be made is said, and the answer stands.
#[tokio::test]
async fn what_cannot_be_kept_is_said() {
    let dir = tempfile::tempdir().expect("a directory");
    let taken = dir.path().join("reviews");
    std::fs::write(&taken, "a file").expect("written");
    let log = Arc::new(Log::default());
    let decision = Asking {
        judges: &Judges::new(deciding(Some(0.1), 0.5), Vec::new()),
        redaction: &RedactionBoundary::default(),
        meter: &Meter::alone(log.clone()),
        keep: Some(&taken),
    }
    .decide(request(two()))
    .await;
    assert!(decision.is_ok());
    let logged = log.0.lock().unwrap();
    assert!(
        logged.iter().any(
            |event| matches!(event, EventPayload::Warning { code, .. } if code == "review_kept")
        )
    );
}

/// A small model that nobody named may not be there for this account, which no second try
/// changes.
#[tokio::test]
async fn any_failure_of_a_guess_moves_on() {
    let refuses = || {
        Speaks::new([Err(Error::Invalid(
            "this account has no such model".to_owned(),
        ))])
    };
    let backup = || vec![standby(named(deciding(Some(0.9), 0.5), "jev"))];
    let chosen = Judges::new(ordinary(&refuses(), false), backup());
    let (answer, ..) = ask_all(&chosen, request(two())).await;
    answer.expect_err("the owner chose it, so they are told");

    let guessed = Judges::new(ordinary(&refuses(), false), backup()).on_a_guess(true);
    let (answer, logged, _) = ask_all(&guessed, request(two())).await;
    answer.expect("the backup answers");
    assert_eq!(asked_of(&logged), ["jev"]);
}

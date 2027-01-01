use std::sync::Mutex;

use servo_agent_plugin_sdk::{
    ApprovalDecision, ApprovalPolicy, ApprovalReport, CallId, PermissionAnswer, QuestionReply,
    Result as SdkResult, RunTerms,
};
use tokio::task::JoinHandle;

use super::*;
use crate::attention::tests::Heard;
use crate::events::{DiscardEvents, Emitter};
use crate::session::owner::Nobody;

/// Have nobody be there to answer what `requests` hold, for as long as this is kept.
#[must_use]
pub(crate) fn nobody_at(
    requests: &OwnerRequests,
    wanted: OnAskDetached,
) -> watch::Sender<Attendance> {
    let there = watch::Sender::default();
    requests.attended_by(there.subscribe(), Arc::new(move || wanted));
    there
}

const MINUTE: Duration = Duration::from_secs(60);
const TEN: OnAskDetached = OnAskDetached::After(Duration::from_secs(600));

/// A desk whose terminals come and go as a test says.
struct Desk {
    requests: Arc<OwnerRequests>,
    there: watch::Sender<Attendance>,
    wanted: Arc<Mutex<OnAskDetached>>,
}

impl Desk {
    /// One that nobody is at.
    fn new(wanted: OnAskDetached) -> Self {
        let report = ApprovalReport::new(ApprovalPolicy::Never).with_asks(true);
        let requests = Arc::new(OwnerRequests::new(report));
        let there = watch::Sender::default();
        let wanted = Arc::new(Mutex::new(wanted));
        let config = Arc::clone(&wanted);
        requests.attended_by(
            there.subscribe(),
            Arc::new(move || *config.lock().expect("the config")),
        );
        Self {
            requests,
            there,
            wanted,
        }
    }

    fn attended(wanted: OnAskDetached) -> Self {
        let desk = Self::new(wanted);
        desk.comes();
        desk
    }

    fn comes(&self) {
        self.there.send_modify(|now| now.surfaces += 1);
    }

    fn goes(&self) {
        self.there.send_modify(|now| {
            now.surfaces -= 1;
            now.left_at = Some(Instant::now());
        });
    }

    fn previews(&self, count: usize) {
        self.there.send_modify(|now| now.previews = count);
    }

    fn arriving(&self, count: usize) {
        self.there.send_modify(|now| now.arriving = count);
    }
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Approval,
    Permission,
    Question,
}

const KINDS: [Kind; 3] = [Kind::Approval, Kind::Permission, Kind::Question];

/// What became of a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Became {
    Answered,
    Refused,
    TakenBack,
}

impl<T> From<Result<Answer<T>, RecvError>> for Became {
    fn from(answer: Result<Answer<T>, RecvError>) -> Self {
        match answer {
            Ok(Ok(_)) => Self::Answered,
            Ok(Err(Nobody)) => Self::Refused,
            Err(_) => Self::TakenBack,
        }
    }
}

impl Kind {
    /// Ask one, and say what becomes of it and after how long.
    fn asks(self, desk: &Desk) -> JoinHandle<(Became, Duration)> {
        let requests = Arc::clone(&desk.requests);
        let asked = Instant::now();
        match self {
            Self::Approval => {
                let id = ApprovalId::from("apr_1");
                let mut answer = requests.wait_for(id.clone(), true, true);
                tokio::spawn(async move {
                    let became = requests.wait(Waiting::Approval(&id), &mut answer).await;
                    (became.into(), asked.elapsed())
                })
            }
            Self::Permission => {
                let id = PermissionId::from("perm_1");
                let mut answer = requests.wait_for_permission(id.clone(), Vec::new(), true);
                tokio::spawn(async move {
                    let became = requests.wait(Waiting::Permission(&id), &mut answer).await;
                    (became.into(), asked.elapsed())
                })
            }
            Self::Question => {
                let id = QuestionId::from("q_1");
                let emitter = Emitter::new(Arc::new(DiscardEvents));
                let call = CallId::from("call_1");
                let asking = requests.begin_question(id.clone(), call, emitter, None);
                let (mut answer, attempt) = asking.expect("it is asked");
                tokio::spawn(async move {
                    let became = requests.wait(Waiting::Question(&id), &mut answer).await;
                    drop(attempt);
                    (became.into(), asked.elapsed())
                })
            }
        }
    }

    fn answer(self, desk: &Desk) -> SdkResult<()> {
        let requests = &desk.requests;
        match self {
            Self::Approval => {
                requests.resolve_approval(&"apr_1".into(), ApprovalDecision::AllowOnce)
            }
            Self::Permission => {
                requests.resolve_permission(&"perm_1".into(), PermissionAnswer::Once)
            }
            Self::Question => {
                let reply = QuestionReply::Answered("yes".to_owned());
                requests.resolve_question(&"q_1".into(), reply)
            }
        }
    }
}

/// Let `time` go by, and see that nothing became of `asked`.
async fn waits(asked: &JoinHandle<(Became, Duration)>, time: Duration, what: &str) {
    tokio::time::sleep(time).await;
    assert!(!asked.is_finished(), "{what}");
}

/// What became of `asked` and after how many whole minutes.
async fn ended(asked: JoinHandle<(Became, Duration)>) -> (Became, u64) {
    let ended = tokio::time::timeout(24 * 60 * MINUTE, asked).await;
    let (became, after) = ended.expect("it ends").expect("it did not fall over");
    (became, after.as_secs() / 60)
}

#[tokio::test(start_paused = true)]
async fn a_question_waits_for_a_person_however_long_that_takes() {
    for kind in KINDS {
        let desk = Desk::attended(OnAskDetached::Wait);
        let asked = kind.asks(&desk);
        waits(&asked, MINUTE, "somebody is there").await;
        desk.goes();
        waits(&asked, 30 * 24 * 60 * MINUTE, "nobody is there").await;
        desk.comes();
        kind.answer(&desk).expect("it is still open");
        assert_eq!(asked.await.expect("it ends").0, Became::Answered);
    }
}

#[tokio::test(start_paused = true)]
async fn a_question_is_refused_at_once_while_nobody_is_there() {
    for kind in KINDS {
        let desk = Desk::attended(OnAskDetached::Refuse);
        let open = kind.asks(&desk);
        waits(&open, 90 * MINUTE, "somebody is there").await;
        desk.goes();
        assert_eq!(ended(open).await, (Became::Refused, 90), "{kind:?}");

        assert_eq!(ended(kind.asks(&desk)).await, (Became::Refused, 0));
        let late = kind.answer(&desk).expect_err("it is refused").to_string();
        assert!(late.contains("pending"), "{late}");

        desk.comes();
        let back = kind.asks(&desk);
        waits(&back, 90 * MINUTE, "somebody is there again").await;
        kind.answer(&desk).expect("it is open");
        assert_eq!(ended(back).await.0, Became::Answered);
    }
}

/// From when the last terminal went, or from the question when that is later.
#[tokio::test(start_paused = true)]
async fn a_question_is_refused_once_nobody_has_been_there_for_the_time() {
    for kind in KINDS {
        let desk = Desk::attended(TEN);
        let open = kind.asks(&desk);
        waits(&open, 30 * MINUTE, "somebody is there").await;
        desk.goes();
        assert_eq!(ended(open).await, (Became::Refused, 40), "{kind:?}");

        tokio::time::sleep(5 * MINUTE).await;
        let later = kind.asks(&desk);
        assert_eq!(ended(later).await, (Became::Refused, 10), "{kind:?}");

        let answered = kind.asks(&desk);
        waits(&answered, 9 * MINUTE, "its time is not up").await;
        kind.answer(&desk).expect("it is in time");
        assert_eq!(ended(answered).await, (Became::Answered, 9), "{kind:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_terminal_that_comes_back_stops_the_time_and_it_starts_over_after_it() {
    for kind in KINDS {
        let desk = Desk::new(TEN);
        let asked = kind.asks(&desk);
        waits(&asked, 9 * MINUTE, "its time is not up").await;
        desk.comes();
        waits(&asked, 60 * MINUTE, "somebody is there").await;
        desk.goes();
        waits(&asked, 9 * MINUTE, "it starts over").await;
        // One that is gone again before anything has seen it counts too.
        desk.comes();
        desk.goes();
        assert_eq!(ended(asked).await, (Became::Refused, 88), "{kind:?}");
    }
}

/// It may be the terminal of a person who was quick enough.
#[tokio::test(start_paused = true)]
async fn whoever_is_connecting_as_the_time_is_up_is_waited_for() {
    for comes in [true, false] {
        let desk = Desk::new(TEN);
        let asked = Kind::Question.asks(&desk);
        waits(&asked, 9 * MINUTE, "its time is not up").await;
        desk.arriving(1);
        waits(&asked, 2 * MINUTE, "somebody is on their way").await;
        if comes {
            desk.comes();
        }
        desk.arriving(0);
        if comes {
            waits(&asked, 60 * MINUTE, "somebody is there").await;
            Kind::Question.answer(&desk).expect("it is open");
            assert_eq!(ended(asked).await, (Became::Answered, 71));
        } else {
            assert_eq!(ended(asked).await, (Became::Refused, 11));
        }
    }
}

/// Somebody reads it there, but the time goes on as if they did not.
#[tokio::test(start_paused = true)]
async fn a_question_in_a_preview_does_not_run_out_of_time() {
    for kind in KINDS {
        let desk = Desk::new(TEN);
        let asked = kind.asks(&desk);
        waits(&asked, 9 * MINUTE, "its time is not up").await;
        desk.previews(1);
        waits(&asked, 5 * MINUTE, "it is on a screen").await;
        desk.previews(0);
        assert_eq!(ended(asked).await, (Became::Refused, 14));

        let desk = Desk::new(TEN);
        let asked = kind.asks(&desk);
        desk.previews(1);
        waits(&asked, MINUTE, "it is on a screen").await;
        desk.previews(0);
        assert_eq!(ended(asked).await, (Became::Refused, 10));
    }
}

#[tokio::test(start_paused = true)]
async fn a_preview_does_not_keep_open_what_is_refused_at_once() {
    let desk = Desk::new(OnAskDetached::Refuse);
    desk.previews(1);
    let asked = Kind::Permission.asks(&desk);
    assert_eq!(ended(asked).await, (Became::Refused, 0));
}

/// The person can change it while the session runs.
#[tokio::test(start_paused = true)]
async fn what_becomes_of_a_question_is_read_whenever_the_last_terminal_goes() {
    let desk = Desk::new(OnAskDetached::Wait);
    let asked = Kind::Permission.asks(&desk);
    waits(&asked, MINUTE, "it waits").await;
    *desk.wanted.lock().expect("the config") = OnAskDetached::Refuse;
    // Whoever connects and is no terminal changes nothing.
    desk.arriving(1);
    desk.arriving(0);
    waits(&asked, MINUTE, "it goes on as it began").await;
    desk.comes();
    waits(&asked, MINUTE, "somebody is there").await;
    desk.goes();
    assert_eq!(ended(asked).await, (Became::Refused, 3));
}

#[tokio::test(start_paused = true)]
async fn a_time_past_the_end_of_the_clock_never_comes() {
    let desk = Desk::new(OnAskDetached::After(Duration::MAX));
    let asked = Kind::Approval.asks(&desk);
    waits(&asked, 24 * 60 * MINUTE, "it waits").await;
    Kind::Approval.answer(&desk).expect("it is open");
    assert_eq!(asked.await.expect("it ends").0, Became::Answered);
}

/// The session ends then, and takes back whatever it asked.
#[tokio::test(start_paused = true)]
async fn a_question_that_is_taken_back_is_not_refused() {
    let Desk {
        requests,
        there,
        wanted,
    } = Desk::new(TEN);
    let desk = Desk {
        requests,
        there: watch::Sender::default(),
        wanted,
    };
    let asked = Kind::Question.asks(&desk);
    waits(&asked, MINUTE, "its time is not up").await;
    drop(there);
    waits(&asked, 60 * MINUTE, "nobody is counted any more").await;
    desk.requests.cancel_all_questions();
    assert_eq!(ended(asked).await.0, Became::TakenBack);
}

#[tokio::test(start_paused = true)]
async fn the_owner_is_told_of_what_waits_and_not_of_what_is_refused_at_once() {
    for (wanted, told) in [
        (OnAskDetached::Wait, vec!["Needs you: question"]),
        (TEN, vec!["Needs you: question"]),
        (OnAskDetached::Refuse, vec![]),
    ] {
        let desk = Desk::new(wanted);
        let heard = Heard::by(&desk.requests);
        let asked = Kind::Question.asks(&desk);
        tokio::time::sleep(MINUTE).await;
        assert_eq!(heard.lines(), told, "{wanted:?}");
        asked.abort();
    }
}

/// Whoever answers as the time is up is told what became of it, and no turn hears another
/// thing than they did.
#[test]
fn an_answer_that_comes_as_the_time_is_up_counts_or_is_too_late() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a runtime");
    let time = Duration::from_millis(3);
    let (mut counted, mut late) = (0, 0);
    for round in 0..99 {
        let kind = KINDS[round % KINDS.len()];
        let desk = Desk::new(OnAskDetached::After(time));
        let asked = {
            let _in = runtime.enter();
            kind.asks(&desk)
        };
        // Around the time, now before it and now after.
        std::thread::sleep(time + Duration::from_micros(round as u64 * 20));
        let taken = kind.answer(&desk).is_ok();
        let (became, _) = runtime.block_on(asked).expect("it ends");
        let expected = match taken {
            true => Became::Answered,
            false => Became::Refused,
        };
        assert_eq!(became, expected, "{kind:?} in round {round}");
        *(if taken { &mut counted } else { &mut late }) += 1;
    }
    println!("{counted} counted and {late} came too late");
}

/// What a run says goes before the config, until the run is over.
#[tokio::test(start_paused = true)]
async fn a_run_can_have_a_question_wait_that_the_config_refuses() {
    for kind in KINDS {
        let desk = Desk::new(OnAskDetached::Refuse);
        desk.requests
            .hold_to(&RunTerms::default().with_on_ask(Some(OnAsk::Wait)));
        let asked = kind.asks(&desk);
        waits(&asked, 30 * 24 * 60 * MINUTE, "nobody is there").await;
        kind.answer(&desk).expect("it is still open");
        assert_eq!(asked.await.expect("it ends").0, Became::Answered);

        desk.requests.hold_to(&RunTerms::default());
        assert_eq!(ended(kind.asks(&desk)).await, (Became::Refused, 0));
    }
}

/// A run's own time for a question holds whoever is there, and goes before the config.
#[tokio::test(start_paused = true)]
async fn a_run_can_give_a_question_a_time() {
    for kind in KINDS {
        for config in [OnAskDetached::Refuse, OnAskDetached::Wait] {
            let desk = Desk::attended(config);
            let terms = RunTerms::default().with_ask_timeout_ms(Some(5 * 60_000));
            desk.requests.hold_to(&terms);
            let asked = kind.asks(&desk);
            waits(&asked, 4 * MINUTE, "it has a minute left").await;
            assert_eq!(ended(asked).await, (Became::Refused, 5));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn the_time_that_questions_wait_is_counted_once() {
    let desk = Desk::new(OnAskDetached::Wait);
    let waited = desk.requests.waited();
    let up = tokio::spawn({
        let waited = Arc::clone(&waited);
        let at = Instant::now() + 2 * MINUTE;
        async move {
            let started = Instant::now();
            waited.passed(at, Duration::ZERO).await;
            started.elapsed()
        }
    });
    tokio::time::sleep(MINUTE).await;
    let first = Kind::Question.asks(&desk);
    waits(&first, 10 * MINUTE, "nobody answers").await;
    assert_eq!(waited.so_far().as_secs(), 600);
    assert!(!up.is_finished(), "the time stands still");
    Kind::Question.answer(&desk).expect("it is still open");
    first.await.expect("it ends");
    assert_eq!(up.await.expect("it ends").as_secs(), 12 * 60);
}

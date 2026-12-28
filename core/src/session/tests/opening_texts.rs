//! The texts of plugins that a conversation starts with.

use super::hook_texts::{last_asked, resumed, sent};
use super::*;
use crate::child::Hosting;
use crate::session::Identity;
use servo_agent_sdk::{
    AutomationRun, ContextEdit, ContextOp, EventPayload, OpeningText, SessionOps, TurnReason,
    WorkOrigin,
};

/// Says whatever it holds now, and what it was asked in.
#[derive(Default)]
struct Notes {
    text: Mutex<Option<&'static str>>,
    asked: Mutex<Vec<Option<WorkOrigin>>>,
}

impl Notes {
    fn saying(text: &'static str) -> Arc<Self> {
        let notes = Self::default();
        *notes.text.lock().unwrap() = Some(text);
        Arc::new(notes)
    }

    fn times(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

#[async_trait]
impl OpeningText for Notes {
    fn name(&self) -> &str {
        "notes"
    }

    async fn text(&self, session: Arc<dyn SessionOps>) -> Option<String> {
        self.asked.lock().unwrap().push(session.work_origin());
        self.text.lock().unwrap().map(str::to_owned)
    }
}

fn plays<const N: usize>(replies: [&str; N]) -> Arc<Plays> {
    Plays::new(replies.map(|text| saying(text, FinishReason::STOP)))
}

fn opened(keeps: &Keeps, plays: &Arc<Plays>, notes: &Arc<Notes>) -> Session {
    let cwd = std::env::temp_dir();
    let provider = Arc::clone(plays) as Arc<dyn Provider>;
    let session = session_with_settings(&cwd, keeps, settings(&cwd), provider);
    given(session, notes)
}

/// A run of an automation has nobody who could see what it saves.
#[tokio::test]
async fn a_run_of_an_automation_is_not_the_owners_work() {
    let cwd = std::env::temp_dir();
    for (automation, origin) in [
        (None, WorkOrigin::Owner),
        (Some(AutomationRun::new("news")), WorkOrigin::Automation),
    ] {
        let mut settings = settings(&cwd);
        settings.automation = automation;
        let provider = plays(["one"]) as Arc<dyn Provider>;
        let mut session = session_with_settings(&cwd, &Keeps::default(), settings, provider);
        let identity = Identity::pending();
        session.share_identity(&identity);
        sent(&mut session, "go").await;
        let hosting = Hosting::new("sess_1".into(), 0, &cwd).with_identity(identity);
        assert_eq!(hosting.work_origin(), origin);
    }
}

struct Here;

impl servo_agent_sdk::SessionRef for Here {
    fn id(&self) -> servo_agent_sdk::SessionId {
        "sess_1".into()
    }

    fn depth(&self) -> u8 {
        0
    }
}

#[async_trait]
impl SessionOps for Here {
    async fn spawn(
        &self,
        _: servo_agent_sdk::ChildSpec,
    ) -> servo_agent_sdk::Result<servo_agent_sdk::Spawned> {
        Err(servo_agent_sdk::Error::Invalid("it starts none".to_owned()))
    }

    fn work_origin(&self) -> Option<WorkOrigin> {
        Some(WorkOrigin::Owner)
    }
}

/// `session` with the handle that a host gives it, and `notes`.
fn given(mut session: Session, notes: &Arc<Notes>) -> Session {
    session.set_session_handle(Arc::new(Here));
    session.set_opening_texts(vec![Arc::clone(notes) as Arc<dyn OpeningText>]);
    session
}

#[tokio::test]
async fn a_conversation_starts_with_the_text_and_has_it_once() {
    let keeps = Keeps::default();
    let model = plays(["one", "two"]);
    let notes = Notes::saying("a fact");
    let mut session = opened(&keeps, &model, &notes);

    assert_eq!(sent(&mut session, "go").await, TurnReason::Completed);
    assert_eq!(last_asked(&model), ["notes: a fact", "go"]);

    *notes.text.lock().unwrap() = Some("another fact");
    sent(&mut session, "more").await;
    let whole = ["notes: a fact", "go", "one", "more"];
    assert_eq!(last_asked(&model), whole);

    let model = plays(["three"]);
    let cwd = std::env::temp_dir();
    let mut session = given(resumed(&cwd, &model, keeps.events(), Vec::new()), &notes);
    sent(&mut session, "third").await;
    let whole = ["notes: a fact", "go", "one", "more", "two", "third"];
    assert_eq!(last_asked(&model), whole);
    assert_eq!(*notes.asked.lock().unwrap(), [Some(WorkOrigin::Owner)]);
}

#[tokio::test]
async fn a_text_that_was_removed_comes_back_as_it_is_now() {
    let model = plays(["one", "two"]);
    let notes = Notes::saying("a fact");
    let mut session = opened(&Keeps::default(), &model, &notes);
    sent(&mut session, "go").await;

    let id = session.transcript.entries()[0].id.clone().expect("an id");
    let edit = ContextEdit::new(ContextOp::Drop, vec![id], None);
    session
        .transcript
        .apply(&EventPayload::ContextEdit { edit });
    *notes.text.lock().unwrap() = Some("a newer fact");
    sent(&mut session, "more").await;

    // What was removed leaves the request through the `context` plugin, which isn't here.
    let whole = ["notes: a fact", "go", "one", "notes: a newer fact", "more"];
    assert_eq!(last_asked(&model), whole);
}

#[tokio::test]
async fn a_conversation_that_began_without_a_text_gets_none_later() {
    let keeps = Keeps::default();
    let model = plays(["one", "two"]);
    let notes = Arc::new(Notes::default());
    let mut session = opened(&keeps, &model, &notes);
    sent(&mut session, "go").await;
    *notes.text.lock().unwrap() = Some("a fact");
    sent(&mut session, "more").await;
    assert_eq!(last_asked(&model), ["go", "one", "more"]);

    let model = plays(["three"]);
    let cwd = std::env::temp_dir();
    let mut session = given(resumed(&cwd, &model, keeps.events(), Vec::new()), &notes);
    sent(&mut session, "third").await;
    assert_eq!(last_asked(&model), ["go", "one", "more", "two", "third"]);
    assert_eq!(notes.times(), 1);
}

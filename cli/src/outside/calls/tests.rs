use std::sync::Mutex;

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::{ContextEntry, ContextInfo, ModelRef, MsgId, SessionId};
use servo_agent_plugin_sdk::testing::FakeSession;
use servo_agent_plugin_sdk::{
    AgentState, ContextEdit, ExitStatus, LineRan as Printed, OwnModel, OwnReply, SessionRef,
    SessionState, SessionView, Spawned, TurnId,
};

use super::*;

/// A session that answers as it was told to, and keeps what it was asked.
struct Session {
    agents: FakeSession,
    heard: Mutex<Vec<String>>,
    owner: Mutex<Option<QuestionReply>>,
    line: Mutex<Option<LineOutcome>>,
}

impl Session {
    fn hear(&self, line: String) {
        self.heard.lock().expect("no panic").push(line);
    }

    fn heard(&self) -> Vec<String> {
        std::mem::take(&mut self.heard.lock().expect("no panic"))
    }
}

impl SessionRef for Session {
    fn id(&self) -> SessionId {
        SessionId::from("ses_1")
    }

    fn depth(&self) -> u8 {
        0
    }
}

#[async_trait]
impl SessionOps for Session {
    async fn spawn(&self, _: ChildSpec) -> Result<Spawned> {
        Err(Error::Invalid("not here".to_owned()))
    }

    async fn start_child(&self, spec: ChildSpec) -> Result<Arc<dyn ChildHandle>> {
        self.agents.start_child(spec).await
    }

    async fn agent(&self, id: &str) -> Result<Option<Arc<dyn ChildHandle>>> {
        self.agents.agent(id).await
    }

    async fn start_turn(&self, turn: OwnTurn) -> Result<TurnId> {
        self.hear(format!("turn, {}: {}", turn.cause, turn.text));
        Ok(TurnId::from("turn_1"))
    }

    fn tell_model(&self, told: Told) -> Result<()> {
        self.hear(format!("told: {}", told.text));
        Ok(())
    }

    async fn rename(&self, title: &str) -> Result<()> {
        self.hear(format!("title: {title}"));
        Ok(())
    }

    async fn warn_owner(&self, code: &str, warning: &Warning) -> Result<()> {
        self.hear(format!("{code} warns: {warning:?}"));
        Ok(())
    }

    async fn context(&self) -> Result<ContextInfo> {
        let mut info = ContextInfo::default();
        info.entries = vec![
            ContextEntry::new("msg_1", "user", 5),
            ContextEntry::new("msg_2", "assistant", 5),
        ];
        info.limit = Some(1_000);
        Ok(info)
    }

    async fn context_text(&self, ids: &[MsgId]) -> Result<String> {
        Ok(ids.iter().map(|id| format!("text of {id}")).collect())
    }

    async fn ask_owner(&self, question: QuestionRequest) -> Result<Option<QuestionReply>> {
        self.hear(format!("{:?}: {}", question.title, question.question));
        Ok(self.owner.lock().expect("no panic").take())
    }

    fn own_model(&self, choice: &OwnChoice) -> Result<Arc<dyn OwnModel>> {
        let (provider, model) = match choice {
            OwnChoice::Beside(model) => (model.provider.clone(), "small".to_owned()),
            OwnChoice::Named(name) => ("named".to_owned(), name.clone()),
            _ => return Err(Error::Invalid("not here".to_owned())),
        };
        Ok(Arc::new(Small(ModelRef::new(provider, model))))
    }

    async fn edit_context(&self, edit: ContextEdit) -> Result<()> {
        self.hear(format!(
            "{} {:?} {:?}",
            edit.op.as_str(),
            edit.msg_ids,
            edit.text
        ));
        Ok(())
    }

    async fn run_line(&self, line: PluginLine, _: &CancellationToken) -> Result<LineOutcome> {
        assert!(line.own.is_dir(), "its folder is there");
        self.hear(format!("{:?} within {:?}", line.line, line.limit));
        let outcome = self.line.lock().expect("no panic").take();
        Ok(outcome.expect("an outcome"))
    }
}

struct Small(ModelRef);

#[async_trait]
impl OwnModel for Small {
    fn model(&self) -> ModelRef {
        self.0.clone()
    }

    fn context_window(&self) -> Option<u64> {
        None
    }

    fn most(&self, _: &OwnRequest) -> Option<u64> {
        None
    }

    async fn ask(&self, request: OwnRequest) -> Result<OwnReply> {
        let text = format!("{} of {}", request.max_output_tokens, request.input);
        Ok(OwnReply::new(text, ReplyEnd::Complete))
    }
}

struct World {
    calls: Calls,
    session: Arc<Session>,
    state: SessionState,
    notices: Arc<Mutex<Vec<String>>>,
    _temp: tempfile::TempDir,
}

fn world() -> World {
    let temp = tempfile::tempdir().expect("a folder");
    let state = SessionState::new();
    state.set_session_dir(Some(temp.path().join("session")));
    let notices = Arc::new(Mutex::new(Vec::new()));
    let told = Arc::clone(&notices);
    state.set_noticer(Arc::new(move |_, text| {
        told.lock().expect("no panic").push(text.to_owned());
    }));
    let session = Arc::new(Session {
        agents: FakeSession::new(servo_agent_core::fold),
        heard: Mutex::default(),
        owner: Mutex::default(),
        line: Mutex::default(),
    });
    state.set_session_handle(Some(session.clone()));
    let calls = Calls {
        plugin: "shop".to_owned(),
        ctx: state.ctx(&SessionId::from("ses_1"), temp.path(), "shop"),
        servo_home: Some(temp.path().join("home")),
        project: temp.path().join("project"),
        commands: false,
    };
    World {
        calls,
        session,
        state,
        notices,
        _temp: temp,
    }
}

impl World {
    async fn ask(&self, method: &str, params: Value) -> Value {
        let answer = self.calls.answer(method, params).await;
        answer.unwrap_or_else(|error| panic!("{method}: {error}"))
    }

    async fn refused(&self, method: &str, params: Value) -> String {
        let answer = self.calls.answer(method, params).await;
        answer.expect_err("it is refused").to_string()
    }
}

#[tokio::test]
async fn a_plugin_speaks_in_its_own_name() {
    let world = world();
    world
        .ask(StartTurn::METHOD, json!({"text": "Look.", "cause": " "}))
        .await;
    world
        .ask(StartTurn::METHOD, json!({"text": "Go.", "cause": "a sale"}))
        .await;
    world.ask(TellModel::METHOD, json!({"text": "News."})).await;
    world.ask(Rename::METHOD, json!({"title": "Sales"})).await;
    assert_eq!(
        world.session.heard(),
        [
            "turn, the plugin shop: Look.",
            "turn, a sale: Go.",
            "told: News.",
            "title: Sales",
        ]
    );
    world.ask(Log::METHOD, json!({"message": "Sold."})).await;
    assert_eq!(*world.notices.lock().expect("no panic"), ["Sold."]);
    world
        .ask(Log::METHOD, json!({"message": "No stock.", "hint": "Buy."}))
        .await;
    let warned = world.session.heard().remove(0);
    assert!(warned.starts_with("shop warns"), "{warned}");
    assert!(warned.contains("No stock.") && warned.contains("Buy."));
}

#[tokio::test]
async fn the_conversation_is_read_message_by_message() {
    let world = world();
    let read = world.ask(ReadContext::METHOD, Value::Null).await;
    assert_eq!(
        read,
        json!({"limit": 1000, "messages": [
            {"id": "msg_1", "role": "user", "text": "text of msg_1"},
            {"id": "msg_2", "role": "assistant", "text": "text of msg_2"},
        ]})
    );
}

#[tokio::test]
async fn what_the_model_still_reads_can_be_changed() {
    let world = world();
    let edit = |op: &str| json!({"op": op, "messages": ["msg_1"], "text": "short"});
    for (op, text) in [
        ("drop", "None"),
        ("summarize", "Some(\"short\")"),
        ("pin", "None"),
    ] {
        world.ask(EditContext::METHOD, edit(op)).await;
        let heard = world.session.heard().pop().expect("it was asked");
        assert!(heard.starts_with(op) && heard.contains("msg_1"), "{heard}");
        assert!(heard.ends_with(text), "{heard}");
    }
    let nothing = json!({"messages": ["msg_1"]});
    let refused = world.calls.answer(EditContext::METHOD, nothing).await;
    assert!(refused.unwrap_err().to_string().contains("op is drop"));
}

#[tokio::test]
async fn the_owner_is_told_which_plugin_asks() {
    let world = world();
    let question = json!({"question": "Which?", "choices": ["a", "b"]});
    let nobody = world.ask(AskOwner::METHOD, question.clone()).await;
    assert_eq!(nobody, json!({"answered": false, "choices": []}));
    assert_eq!(
        world.session.heard(),
        ["Some(\"The plugin shop asks\"): Which?"]
    );
    let answers = [
        (
            QuestionReply::AnsweredChoices {
                choices: vec!["b".to_owned()],
                context: None,
            },
            json!({"answered": true, "choices": ["b"]}),
        ),
        (
            QuestionReply::Answered("neither".to_owned()),
            json!({"answered": true, "choices": [], "text": "neither"}),
        ),
        (
            QuestionReply::Declined,
            json!({"answered": false, "choices": []}),
        ),
    ];
    for (reply, said) in answers {
        *world.session.owner.lock().expect("no panic") = Some(reply);
        assert_eq!(world.ask(AskOwner::METHOD, question.clone()).await, said);
    }
}

#[tokio::test]
async fn a_model_is_asked_beside_the_conversation() {
    let world = world();
    let request = json!({"instructions": "Sum up.", "input": "a page"});
    let refused = world.refused(AskModel::METHOD, request.clone()).await;
    assert!(refused.contains("no model yet"), "{refused}");
    let mut view = SessionView::default();
    view.model = Some(ModelRef::new("acme", "large"));
    world.state.set_view(view);
    let said = world.ask(AskModel::METHOD, request).await;
    assert_eq!(said["model"], "acme/small");
    assert_eq!(said["complete"], true);
    let said = world
        .ask(
            AskModel::METHOD,
            json!({"input": "it", "model": "x", "max_output_tokens": 9}),
        )
        .await;
    assert_eq!(said["text"], "9 of it");
    assert_eq!(said["model"], "named/x");
}

#[tokio::test]
async fn a_line_says_what_came_of_it() {
    let world = world();
    let status = ExitStatus::new(Some(3), None);
    let outcomes = [
        (
            LineOutcome::Ran(Printed::new(status, "out", "err").with_cut(true)),
            json!({"exit_code": 3, "stdout": "out", "stderr": "err", "cut": true}),
        ),
        (
            LineOutcome::Refused("a rule says no".to_owned()),
            json!({"stdout": "", "stderr": "", "cut": false, "problem": "a rule says no"}),
        ),
        (
            LineOutcome::Cancelled,
            json!({"stdout": "", "stderr": "", "cut": false, "problem": "it was called off"}),
        ),
    ];
    for (outcome, said) in outcomes {
        *world.session.line.lock().expect("no panic") = Some(outcome);
        let line = json!({"line": "ls", "about": "to look", "timeout_s": 999_999});
        assert_eq!(world.ask(RunLine::METHOD, line).await, said);
        assert_eq!(world.session.heard(), ["\"ls\" within 3600s"]);
    }
    let own = world.calls.ctx.plugin_dir().expect("its folder");
    let left = std::fs::read_dir(own).expect("it is there").count();
    assert_eq!(left, 0, "no folder of a line stays");
}

#[tokio::test]
async fn an_agent_is_started_told_and_waited_for() {
    let world = world();
    let started = world
        .ask(
            StartAgent::METHOD,
            json!({"task": "count", "label": "counter", "read_only": true}),
        )
        .await;
    let id = started["id"].clone();
    world
        .ask(TellAgent::METHOD, json!({"id": id, "text": "faster"}))
        .await;
    let agent = world.session.agents.started_agents().remove(0);
    assert!(agent.spec().read_only);
    assert_eq!(agent.sent(), ["faster"]);
    agent.finish(AgentState::Finished, Some("42"));
    let ended = world.ask(WaitForAgent::METHOD, json!({"id": id})).await;
    assert_eq!(ended["answer"], "42");
    assert_eq!(ended["state"], json!(AgentState::Finished));
    world.ask(StopAgent::METHOD, json!({"id": id})).await;
    let refused = world.refused(StopAgent::METHOD, json!({"id": "9"})).await;
    assert!(refused.contains("there is no agent 9"), "{refused}");
}

#[tokio::test]
async fn what_is_kept_is_shared_as_far_as_it_was_said() {
    let world = world();
    for scope in ["session", "project", "user"] {
        let key = json!({"scope": scope, "key": "n"});
        assert_eq!(world.ask(ReadStore::METHOD, key.clone()).await, json!({}));
        let write = json!({"scope": scope, "key": "n", "value": scope});
        world.ask(WriteStore::METHOD, write).await;
        let kept = world.ask(ReadStore::METHOD, key).await;
        assert_eq!(kept, json!({"value": scope}));
    }
    let other = Calls {
        plugin: "shop".to_owned(),
        ctx: world.calls.ctx.clone(),
        servo_home: world.calls.servo_home.clone(),
        project: world.calls.project.join("other"),
        commands: true,
    };
    let read = |scope: &str| json!({"scope": scope, "key": "n"});
    let there = other.answer(ReadStore::METHOD, read("user")).await;
    assert_eq!(there.expect("it is read"), json!({"value": "user"}));
    let there = other.answer(ReadStore::METHOD, read("project")).await;
    assert_eq!(there.expect("it is read"), json!({}));

    world
        .ask(WriteStore::METHOD, json!({"scope": "user", "key": "n"}))
        .await;
    assert_eq!(
        world.ask(ReadStore::METHOD, read("user")).await,
        json!({}),
        "a write without a value drops it"
    );
}

#[tokio::test]
async fn what_cannot_be_read_is_not_written_over() {
    let world = world();
    let file = world.calls.store(StoreScope::User).expect("a place");
    std::fs::create_dir_all(file.parent().expect("a folder")).expect("it is made");
    std::fs::write(&file, "half a fi").expect("it is written");
    let write = json!({"scope": "user", "key": "n", "value": 1});
    let refused = world.refused(WriteStore::METHOD, write).await;
    assert!(refused.contains("cannot be read"), "{refused}");
    let left = std::fs::read_to_string(&file).expect("it is there");
    assert_eq!(left, "half a fi");
}

#[tokio::test]
async fn what_servo_does_not_have_is_refused() {
    let world = world();
    let refused = world.refused("keys.read", json!({})).await;
    assert!(refused.contains("Servo has no keys.read"), "{refused}");
    let refused = world.refused(Rename::METHOD, json!({"name": "x"})).await;
    assert!(refused.contains(Rename::METHOD), "{refused}");
    world.state.set_session_handle(None);
    let refused = world.refused(Rename::METHOD, json!({"title": "x"})).await;
    assert!(refused.contains("the session is over"), "{refused}");
}

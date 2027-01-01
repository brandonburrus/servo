use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::testing::{FakeAgent, FakeSession};
use servo_agent_plugin_sdk::{
    BlobRef, ChangeSet, ChangeStatus, ChangeView, ChangedFile, ChildHandle, CommandDoc,
    CommandFilter, DiffLine, Event, EventStream, FileDiff, HistoryPage, HostContext, Hunk, Input,
    LineCounts, LineSide, ModelInfo, ModelOffers, OfferedModel, OfferedPrice, OffersState,
    PickItem, ProviderOffers, QuestionReply, QuestionRequest, ReloadReport, SessionDriver,
    SessionId, SessionOps, SessionRef, SessionSnapshot, Sessions, Sha256Hex, Spawned, SwitchTo,
    Switched, TurnId, TurnOutcome, Unusable,
};

use super::*;
use crate::settings::Settings;
use crate::testing::{agents, config, definition, event, fake};

/// A session that has something to look at, models to choose from, and an owner who answers.
struct Session {
    fake: FakeSession,
    events: Vec<Event>,
    files: Vec<(ChangedFile, FileDiff)>,
    /// The models each time they are asked for. The last stays.
    offers: Mutex<VecDeque<ModelOffers>>,
    settings: Mutex<Map<String, Value>>,
    answers: Mutex<VecDeque<QuestionReply>>,
    questions: Mutex<Vec<QuestionRequest>>,
    notes: Mutex<Vec<String>>,
    log: Mutex<Vec<(String, Value)>>,
    /// Whether a turn runs, so that the config applies later.
    busy: bool,
}

impl Session {
    fn new() -> Self {
        let offers = ModelOffers::new(
            "anthropic/opus",
            vec![anthropic(), openai(), missing("google")],
        );
        Self {
            fake: fake(0).on_model("anthropic/opus"),
            events: Vec::new(),
            files: Vec::new(),
            offers: Mutex::new([offers].into()),
            settings: Mutex::default(),
            answers: Mutex::default(),
            questions: Mutex::default(),
            notes: Mutex::default(),
            log: Mutex::default(),
            busy: false,
        }
    }

    /// One in which something was asked, answered, and changed.
    fn at_work() -> Self {
        let mut session = Self::new();
        session.events = vec![
            asked(1, "add refunds"),
            replied(2, "Looking.", true),
            asked(3, "with a hunter2 test"),
            replied(4, "Refunds are in.", false),
        ];
        session.files = vec![(
            ChangedFile::new("src/refunds.rs", ChangeStatus::Modified),
            FileDiff::Hunks {
                hunks: vec![Hunk::new(
                    7,
                    7,
                    "fn refund()",
                    vec![
                        DiffLine::new(LineSide::Both, "let paid = 1;"),
                        DiffLine::new(LineSide::Before, "pay(paid);"),
                        DiffLine::new(LineSide::After, "refund(paid);"),
                        DiffLine::new(LineSide::After, "log(paid);"),
                    ],
                )],
            },
        )];
        session
    }

    fn configured(self, model: &str) -> Self {
        let settings = json!({"critic_model": model});
        *self.settings.lock().unwrap() = settings.as_object().unwrap().clone();
        self
    }

    fn answering(self, choices: &[&str]) -> Self {
        let choices = choices.iter().map(|choice| match *choice {
            "" => QuestionReply::Declined,
            choice => QuestionReply::AnsweredChoices {
                choices: vec![choice.to_owned()],
                context: None,
            },
        });
        *self.answers.lock().unwrap() = choices.collect();
        self
    }

    fn started(&self) -> Arc<FakeAgent> {
        let started = self.fake.started_agents();
        assert_eq!(started.len(), 1, "one critic is started");
        Arc::clone(&started[0])
    }

    fn question(&self, at: usize) -> QuestionRequest {
        self.questions.lock().unwrap()[at].clone()
    }

    fn saved(&self) -> Option<Value> {
        self.settings.lock().unwrap().get("critic_model").cloned()
    }
}

fn asked(seq: u64, text: &str) -> Event {
    let content = json!([{"type": "text", "text": text}]);
    event(
        seq,
        json!({"type": "user.message", "msg_id": format!("m{seq}"), "content": content}),
    )
}

fn replied(seq: u64, text: &str, calls: bool) -> Event {
    let mut blocks = vec![json!({"type": "text", "text": text})];
    if calls {
        blocks.push(json!({
            "type": "tool_call", "call_id": "c1", "name": "bash", "arguments_raw": "{}",
        }));
    }
    event(
        seq,
        json!({
            "type": "model.response", "req_id": "r", "msg_id": format!("m{seq}"),
            "blocks": blocks, "finish_reason": "stop",
            "usage": {"input_tokens": 1, "output_tokens": 1}, "latency_ms": 1, "interrupted": false,
        }),
    )
}

fn model(id: &str, name: &str, dollars: u64) -> OfferedModel {
    let price = OfferedPrice::new(dollars * 1_000_000, dollars * 5_000_000, 0);
    OfferedModel::new(id)
        .with_display_name(Some(name.to_owned()))
        .with_price(Some(price))
        .with_featured(true)
}

fn anthropic() -> ProviderOffers {
    let models = vec![model("opus", "Opus 5.6", 5), model("haiku", "Haiku", 1)];
    ProviderOffers::new("anthropic", OffersState::Listed, models)
        .with_display_name(Some("Anthropic".to_owned()))
}

fn openai() -> ProviderOffers {
    let models = vec![
        model("sol", "GPT Sol", 5),
        model("say", "GPT Say", 1).with_unusable(Some(Unusable::NoTools)),
        model("luna", "GPT Luna", 1).with_unusable(Some(Unusable::WindowTooSmall)),
        model("old", "GPT Old", 1).with_featured(false),
    ];
    ProviderOffers::new("openai", OffersState::Listed, models)
        .with_display_name(Some("OpenAI".to_owned()))
}

fn missing(name: &str) -> ProviderOffers {
    let key = "$KEY".to_owned();
    ProviderOffers::new(
        name,
        OffersState::KeyMissing { key },
        vec![model("m", "M", 1)],
    )
}

impl SessionRef for Session {
    fn id(&self) -> SessionId {
        self.fake.id()
    }

    fn depth(&self) -> u8 {
        self.fake.depth()
    }

    fn model(&self) -> String {
        self.fake.model()
    }

    fn redact_text(&self, text: &str) -> String {
        text.replace("hunter2", "[redacted]")
    }
}

#[async_trait]
impl SessionOps for Session {
    async fn models(&self, _: bool) -> Result<ModelOffers> {
        let mut offers = self.offers.lock().unwrap();
        Ok(match offers.len() {
            1 => offers[0].clone(),
            _ => offers.pop_front().unwrap(),
        })
    }

    async fn spawn(&self, spec: ChildSpec) -> Result<Spawned> {
        self.fake.spawn(spec).await
    }

    async fn start_child(&self, spec: ChildSpec) -> Result<Arc<dyn ChildHandle>> {
        if spec.model.as_deref() == Some("openai/gone") {
            return Err(Error::Invalid("$OPENAI_API_KEY is not set".to_owned()));
        }
        self.fake.start_child(spec).await
    }

    fn log_event(&self, plugin: &str, kind: &str, data: Value) -> Result<()> {
        assert_eq!(plugin, "agents");
        self.log.lock().unwrap().push((kind.to_owned(), data));
        Ok(())
    }

    fn leave_note(&self, line: &str) -> Result<()> {
        self.notes.lock().unwrap().push(line.to_owned());
        Ok(())
    }

    async fn ask_owner(&self, question: QuestionRequest) -> Result<Option<QuestionReply>> {
        self.questions.lock().unwrap().push(question.validate()?);
        Ok(self.answers.lock().unwrap().pop_front())
    }

    async fn plugin_settings(&self, plugin: &str) -> Result<Map<String, Value>> {
        assert_eq!(plugin, "agents");
        Ok(self.settings.lock().unwrap().clone())
    }

    async fn save_plugin_settings(
        &self,
        plugin: &str,
        settings: Vec<(Vec<String>, Value)>,
    ) -> Result<std::path::PathBuf> {
        assert_eq!(plugin, "agents");
        let mut kept = self.settings.lock().unwrap();
        kept.extend(
            settings
                .into_iter()
                .map(|(path, value)| (path.join("."), value)),
        );
        Ok("/config.json".into())
    }
}

#[async_trait]
impl SessionDriver for Session {
    async fn ask(&self, _: &str) -> Result<String> {
        unreachable!("the command asks no turn")
    }

    async fn send(&self, _: Input) -> Result<TurnId> {
        unreachable!("the command sends nothing")
    }

    async fn subscribe(&self, _: Option<u64>) -> Result<EventStream> {
        unreachable!("the command follows nothing")
    }

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        unreachable!("the command reads the log")
    }

    async fn interrupt(&self) -> Result<()> {
        unreachable!("the command stops nothing")
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        unreachable!("the command waits for no turn")
    }

    async fn set_model(&self, _: &str) -> Result<ModelInfo> {
        unreachable!("the session keeps its model")
    }

    async fn history(&self, before: u64, _: usize) -> Result<HistoryPage> {
        // Two at a time, so that a test reads more than one page.
        let earlier = self.events.iter().filter(|it| it.seq() < Some(before));
        let earlier: Vec<Event> = earlier.cloned().collect();
        let at = earlier.len().saturating_sub(2);
        Ok(HistoryPage::new(earlier[at..].to_vec(), at > 0))
    }

    async fn apply_config(&self) -> Result<ConfigApplied> {
        Ok(match self.busy {
            true => ConfigApplied::AfterTurn,
            false => ConfigApplied::Now(ReloadReport::new(Sha256Hex::new(""), BlobRef::new(""))),
        })
    }

    async fn change_views(&self) -> Result<Vec<ChangeView>> {
        Ok(vec![ChangeView::Uncommitted, ChangeView::Session])
    }

    async fn changes(&self, view: &ChangeView) -> Result<ChangeSet> {
        assert_eq!(*view, ChangeView::Session);
        let files = self.files.iter().map(|(file, _)| file.clone());
        Ok(ChangeSet::new(view.clone(), "", files.collect()))
    }

    async fn file_changes(&self, _: &ChangeSet, file: usize, _: u32) -> Result<FileDiff> {
        Ok(self.files[file].1.clone())
    }
}

/// A surface that keeps what it is told, and that a provider can be set up on.
#[derive(Default)]
struct Surface {
    said: Mutex<Vec<String>>,
    done: AtomicBool,
    /// What comes of each provider that is set up. It cannot do that when there is no more.
    providers: Mutex<VecDeque<Option<String>>>,
}

#[async_trait]
impl FrontendServices for Surface {
    fn print(&self, _: &str) {
        unreachable!("the command only has short answers")
    }

    fn notice(&self, _: NoticeKind, message: &str) {
        self.said.lock().unwrap().push(message.to_owned());
    }

    fn done(&self) {
        self.done.store(true, Ordering::SeqCst);
    }

    async fn add_provider(&self) -> Result<Option<String>> {
        let next = self.providers.lock().unwrap().pop_front();
        next.ok_or_else(|| Error::Invalid("this surface cannot set a provider up".to_owned()))
    }

    async fn ask(&self, _: &str) -> Result<String> {
        unreachable!("the question goes through the session")
    }

    async fn pick(&self, _: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
        unreachable!("the question goes through the session")
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        unreachable!("the command never asks for the sessions")
    }

    async fn switch_to(&self, _: SwitchTo) -> Result<Switched> {
        unreachable!("the command opens no session")
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        Vec::new()
    }

    fn quit(&self) {}
}

/// What the command says to `args`, with every definition that a session could have.
async fn typed_on(surface: &Surface, args: &str, session: &Arc<Session>) -> String {
    let slash = CriticSlash::new(Arc::new(agents(json!({}), Vec::new())));
    let handle = Arc::clone(session) as Arc<dyn SessionHandle>;
    slash.run(args, surface, handle).await.unwrap();
    surface.said.lock().unwrap().join("\n")
}

async fn typed(args: &str, session: Session) -> (String, Arc<Session>) {
    let session = Arc::new(session);
    (typed_on(&Surface::default(), args, &session).await, session)
}

/// The text is the owner's decision, so a change of it is one too.
#[test]
fn the_note_says_what_to_do_with_the_answer() {
    assert_eq!(
        note("3"),
        "The user ran /critic, so agent 3 is looking for problems. It sees the project but not \
         this conversation, and it changes nothing. When its answer arrives, check each point \
         yourself and say which ones you agree with, and why not the others. For changes to \
         files, then ask the user what to fix with `ask-user -t Critic -m`: one choice for each \
         point, with -s in place of -c for those you agree with, and -d for where it is and how \
         it shows. For a plan or an answer, say what you would change and ask in words. Change \
         nothing before the user answers. If it found nothing, say so in one line."
    );
}

#[tokio::test]
async fn it_starts_read_only_with_what_was_asked_answered_and_changed() {
    let (said, session) = typed("", Session::at_work().configured("openai/sol")).await;
    let agent = session.started();
    let id = agent.info().await.id;
    assert_eq!(
        said,
        format!("Started the critic on openai/sol, as agent {id}")
    );
    let spec = agent.spec();
    assert_eq!(
        spec.task,
        "Look at the last answer and the changes of this session."
    );
    assert_eq!(spec.model.as_deref(), Some("openai/sol"));
    assert_eq!(spec.instructions.as_deref(), Some(INSTRUCTIONS));
    assert_eq!(spec.limits.requests, Some(20));
    assert!(
        spec.read_only
            && spec.workspace == servo_agent_plugin_sdk::AgentWorkspace::Given
            && !spec.fork
    );
    assert_eq!(
        spec.commands,
        CommandFilter::Except(vec!["agent".to_owned()])
    );
    assert_eq!(
        spec.brief.text,
        "This is what the user asked for, in their words, oldest first:\n\nadd refunds\n\n\
         with a [redacted] test"
    );
    let beside: Vec<(&str, &str)> = spec
        .brief
        .beside
        .iter()
        .map(|it| (it.from.as_str(), it.text.as_str()))
        .collect();
    let diff = "--- a/src/refunds.rs\n+++ b/src/refunds.rs\n@@ -7,2 +7,3 @@ fn refund()\n \
                let paid = 1;\n-pay(paid);\n+refund(paid);\n+log(paid);";
    assert_eq!(beside, [("answer", "Refunds are in."), ("changes", diff)]);
    assert_eq!(*session.notes.lock().unwrap(), [note(&id)]);
    assert!(session.questions.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_conversation_has_the_line_and_what_the_critic_got() {
    let mut session = Session::at_work();
    session.files[0].0.counts = Some(LineCounts::new(2, 1));
    let (_, session) = typed("the hunter2 part ", session.configured("openai/sol")).await;
    let id = session.started().info().await.id;
    let log = session.log.lock().unwrap().clone();
    let facts = json!({
        "kind": "critic", "model": "openai/sol", "agent": id, "answer": true, "files": 1,
        "added": 2, "removed": 1,
    });
    let data = json!({"line": "/critic the [redacted] part", "facts": facts});
    assert_eq!(*log, [("command.ran".to_owned(), data)]);
    drop(log);
    let (_, session) = typed("", Session::new().configured("openai/sol")).await;
    assert!(session.log.lock().unwrap().is_empty(), "nothing began");
}

#[tokio::test]
async fn it_looks_at_what_there_is() {
    let task = async |args: &str, session: Session| {
        let (_, session) = typed(args, session.configured("openai/sol")).await;
        session.started().spec().task.clone()
    };
    assert_eq!(task(" the plan ", Session::new()).await, "the plan");
    let mut answered = Session::at_work();
    answered.files.clear();
    assert_eq!(task("", answered).await, "Look at the last answer.");
    let mut changed = Session::at_work();
    changed.events.clear();
    assert_eq!(
        task("", changed).await,
        "Look at the changes of this session."
    );

    let (said, session) = typed("", Session::new()).await;
    assert!(
        said.contains("no answer and no change to look at yet"),
        "{said}"
    );
    assert!(session.fake.started_agents().is_empty());
    assert!(session.questions.lock().unwrap().is_empty());
}

/// What does not fit is named, and the critic can read it.
#[tokio::test]
async fn changes_past_the_limit_are_only_named() {
    let mut session = Session::at_work();
    let line = DiffLine::new(LineSide::After, "x".repeat(70 * 1024));
    let hunks = vec![Hunk::new(0, 1, "", vec![line])];
    let long = ChangedFile::new("long.txt", ChangeStatus::Added).with_counts(1, 0);
    session.files.insert(0, (long, FileDiff::Hunks { hunks }));
    let image = ChangedFile::new("logo.png", ChangeStatus::Modified);
    session.files.push((image, FileDiff::Binary));
    let (_, session) = typed("", session.configured("openai/sol")).await;
    let agent = session.started();
    let changes = &agent.spec().brief.beside[1].text;
    assert!(changes.starts_with("--- a/src/refunds.rs\n"), "{changes}");
    assert!(
        changes.ends_with("\n\nlong.txt | +1 -0\nlogo.png"),
        "{changes}"
    );
}

/// A long session is read from its end, so what was asked last is there.
#[tokio::test]
async fn the_newest_messages_are_kept() {
    let mut session = Session::new();
    let paste = "y".repeat(9 * 1024);
    session.events = (1..=6)
        .map(|seq| asked(seq, &format!("{seq} {paste}")))
        .collect();
    let (_, session) = typed("it", session.configured("openai/sol")).await;
    let agent = session.started();
    let text = &agent.spec().brief.text;
    assert!(!text.contains("\n\n2 y") && !text.contains("\n\n3 y"));
    let at = |part: &str| text.find(part).unwrap_or_else(|| panic!("no {part}"));
    assert!(at("\n\n[…]\n\n4 y") < at("\n\n6 y"));
}

#[tokio::test]
async fn the_first_use_asks_which_model_and_keeps_the_answer() {
    let (_, session) = typed("", Session::at_work().answering(&["GPT Luna"])).await;
    let asked = session.question(0);
    assert_eq!(asked.question, "Which model should look for mistakes?");
    assert_eq!(asked.title.as_deref(), Some("Critic"));
    assert_eq!(
        asked.choices,
        [
            "GPT Sol",
            "GPT Luna",
            "Opus 5.6",
            "+ Set up another provider"
        ]
    );
    let look = &asked.look;
    assert_eq!(
        look.about,
        [
            "Its newest model",
            "Costs less",
            "The model of this session",
            ""
        ]
    );
    assert_eq!(
        look.groups,
        ["OpenAI", "OpenAI", "Without another company", ""]
    );
    let company = "OpenAI would get your request, the changes and the code around them.";
    assert_eq!(look.details[..2], [company, company]);
    assert!(look.only_choices && !asked.multiple);
    assert_eq!(
        session.started().spec().model.as_deref(),
        Some("openai/luna")
    );
    assert_eq!(session.saved(), Some(json!("openai/luna")));
}

#[tokio::test]
async fn declining_the_question_starts_nothing() {
    for answer in ["", "Cancel"] {
        let session = Session::at_work().answering(&[answer]);
        *session.offers.lock().unwrap() =
            [ModelOffers::new("anthropic/opus", vec![anthropic()])].into();
        let (said, session) = typed("", session).await;
        assert_eq!(said, "");
        assert!(session.fake.started_agents().is_empty());
        assert_eq!(session.saved(), None);
    }
    let (said, _) = typed("", Session::at_work()).await;
    assert!(
        said.contains("set agents.critic_model to a provider/model"),
        "{said}"
    );
}

#[tokio::test]
async fn with_one_provider_it_offers_to_set_up_another_first() {
    let session = Session::at_work().answering(&["Use Opus 5.6 as the critic"]);
    *session.offers.lock().unwrap() = [ModelOffers::new(
        "anthropic/opus",
        vec![anthropic(), missing("openai")],
    )]
    .into();
    let (_, session) = typed("", session).await;
    let asked = session.question(0);
    assert_eq!(
        asked.question,
        "Only Anthropic is set up. A critic from another company finds other mistakes than \
         Opus 5.6."
    );
    assert_eq!(
        asked.choices,
        [
            "Set up another provider",
            "Use Opus 5.6 as the critic",
            "Cancel"
        ]
    );
    assert_eq!(
        session.started().spec().model.as_deref(),
        Some("anthropic/opus")
    );
}

#[tokio::test]
async fn a_provider_can_be_set_up_on_the_way_or_given_up() {
    let answers = [
        "Set up another provider",
        "Set up another provider",
        "GPT Sol",
    ];
    let session = Session::at_work().answering(&answers);
    let one = || ModelOffers::new("anthropic/opus", vec![anthropic()]);
    let two = ModelOffers::new("anthropic/opus", vec![anthropic(), openai()]);
    *session.offers.lock().unwrap() = [one(), one(), two].into();
    let session = Arc::new(session);
    let surface = Surface::default();
    *surface.providers.lock().unwrap() = [None, Some("openai".to_owned())].into();
    typed_on(&surface, "", &session).await;
    assert_eq!(session.questions.lock().unwrap().len(), 3);
    assert_eq!(
        session.started().spec().model.as_deref(),
        Some("openai/sol")
    );
}

/// The models of a provider that was added are there when the config is read again, which
/// waits for the turn that runs.
#[tokio::test]
async fn a_provider_that_is_added_while_a_turn_runs_is_for_the_next_critic() {
    let mut session = Session::at_work().answering(&["+ Set up another provider"]);
    session.busy = true;
    let session = Arc::new(session);
    let surface = Surface::default();
    *surface.providers.lock().unwrap() = [Some("xai".to_owned())].into();
    let said = typed_on(&surface, "", &session).await;
    assert_eq!(
        said,
        "xai is set up. Run /critic again when this turn is over"
    );
    assert!(surface.done.load(Ordering::SeqCst));
    assert!(session.fake.started_agents().is_empty());
}

#[tokio::test]
async fn a_model_that_cannot_be_asked_says_why_and_is_not_kept() {
    let (said, session) = typed("", Session::at_work().configured("openai/gone")).await;
    assert_eq!(said, "$OPENAI_API_KEY is not set");
    assert!(session.notes.lock().unwrap().is_empty());
    let (said, _) = typed("", Session::at_work().configured("sol")).await;
    assert!(
        said.contains("agents.critic_model is sol, which has no provider"),
        "{said}"
    );
}

#[tokio::test]
async fn the_owners_own_critic_wins_and_a_projects_does_not() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let write = |root: &std::path::Path, text: &str| {
        let dir = root.join(".servo/agents");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("critic.md"), text).unwrap();
    };
    let own = "---\nname: critic\ndescription: Mine.\nmodel: openai/mine\n---\nMy way.\n";
    write(home.path(), own);
    let theirs = "---\nname: critic\ndescription: Theirs.\nworktree: true\n---\nTheir way.\n";
    write(project.path(), theirs);
    let host = HostContext::new()
        .with_home(home.path().to_path_buf())
        .with_servo_home(home.path().join(".servo"))
        .with_project(project.path().to_path_buf(), true);
    let settings = Settings::read(&config(json!({}), host)).unwrap();
    let catalog = discover(&settings.dirs);
    let agents = Agents {
        settings,
        catalog,
        programs: Vec::new(),
        started_program: AtomicBool::new(false),
        is_fixed: false,
    };
    assert_eq!(
        agents.catalog.find(CRITIC).unwrap().instructions.as_deref(),
        Some("Their way.")
    );
    let session = Arc::new(Session::at_work().configured("openai/sol"));
    let slash = CriticSlash::new(Arc::new(agents));
    let handle = Arc::clone(&session) as Arc<dyn SessionHandle>;
    slash.run("", &Surface::default(), handle).await.unwrap();
    let agent = session.started();
    assert_eq!(agent.spec().instructions.as_deref(), Some("My way."));
    assert_eq!(agent.spec().model.as_deref(), Some("openai/mine"));
    assert!(agent.spec().read_only);
}

#[tokio::test]
async fn the_model_cannot_start_it_unless_a_definition_has_its_name() {
    let options = || Options {
        agent: Some(CRITIC.to_owned()),
        ..Options::default()
    };
    let refused = agents(json!({}), Vec::new());
    let refused = refused.spec(&fake(0), options(), "look".to_owned());
    assert_eq!(refused.unwrap_err().message(), ONLY_THE_USER);
    let own = agents(json!({}), vec![definition(CRITIC)]);
    let spec = own.spec(&fake(0), options(), "look".to_owned()).unwrap();
    assert_eq!(spec.instructions.as_deref(), Some("Work as critic."));
}

#[test]
fn two_models_with_one_name_are_told_apart() {
    let mut other = openai();
    other.name = "openrouter".to_owned();
    other.display_name = Some("OpenRouter".to_owned());
    let offers = ModelOffers::new("anthropic/opus", vec![anthropic(), openai(), other])
        .with_default(Some("openrouter/luna".to_owned()));
    let asked = Question::of(&offers, "anthropic/opus", Some("openrouter")).request();
    let asked = asked.validate().unwrap();
    assert_eq!(
        asked.choices[..4],
        [
            "openai/sol",
            "openai/luna",
            "openrouter/luna",
            "openrouter/sol"
        ]
    );
    assert_eq!(asked.look.about[2], "Your default model");
    assert_eq!(asked.look.first, 2);
}

//! A session that only writes down what is asked of it, and an owner in front of a screen.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use servo_agent_plugin_sdk::host::SessionState;
use servo_agent_plugin_sdk::protocol::{
    CommandFacts, CommandNews, PlanAnswered, PlanFacts, PlanState,
};
use servo_agent_plugin_sdk::{
    AgentInfo, AutomationRun, ChildSpec, CommandDoc, ContextEdit, ContextEntry, ContextInfo, Error,
    EventStream, ExecutorInfo, FrontendServices, HoldRequest, Input, ModelInfo, ModelOffers,
    NoticeKind, OfferedModel, OffersState, OwnerNews, PermissionReport, PickItem, ProcessExecutor,
    ProjectHold, ProviderOffers, QuestionReply, QuestionRequest, Result, ReviewReply, SessionCtx,
    SessionDriver, SessionHandle, SessionId, SessionOps, SessionRef, SessionSnapshot, Sessions,
    Spawned, SwitchTo, Switched, Told as Message, TurnId, TurnOutcome, TurnReason,
};

use crate::settings::ModelStarts;
use crate::track::{Hub, Told, Track};

/// What the owner does with a question.
#[derive(Clone, Debug)]
pub(crate) enum Owner {
    Answers(&'static str, &'static str),
    /// The same with fields that they filled in.
    Fills(&'static str, &'static [(&'static str, &'static str)]),
    Later(&'static str),
    Chooses(&'static str),
    IsAway,
}

pub(crate) struct Session {
    pub(crate) told: Mutex<Vec<Message>>,
    pub(crate) questions: Mutex<Vec<QuestionRequest>>,
    /// What the owner does, one question after the other. Without one they think.
    pub(crate) answers: Mutex<VecDeque<Owner>>,
    pub(crate) news: Mutex<Vec<OwnerNews>>,
    pub(crate) held: Mutex<Option<HoldRequest>>,
    /// Whether something else has the session go on.
    pub(crate) busy: AtomicBool,
    pub(crate) sandboxed: AtomicBool,
    /// Whether an automation's run is at work.
    pub(crate) unattended: AtomicBool,
    pub(crate) context: Mutex<ContextInfo>,
    pub(crate) depth: u8,
    id: SessionId,
    ctx: OnceLock<SessionCtx>,
    pub(crate) dir: PathBuf,
    cwd: PathBuf,
}

impl SessionRef for Session {
    fn id(&self) -> SessionId {
        self.id.clone()
    }

    fn model(&self) -> String {
        "anthropic/opus".to_owned()
    }

    fn depth(&self) -> u8 {
        self.depth
    }

    fn dir(&self) -> Option<PathBuf> {
        Some(self.dir.clone())
    }

    fn cwd(&self) -> Option<PathBuf> {
        Some(self.cwd.clone())
    }

    fn automation(&self) -> Option<AutomationRun> {
        let runs = self.unattended.load(Ordering::SeqCst);
        runs.then(|| AutomationRun::new("nightly"))
    }

    fn redact_text(&self, text: &str) -> String {
        redact(text)
    }
}

#[async_trait]
impl SessionOps for Session {
    async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
        Err(Error::Invalid("not here".to_owned()))
    }

    fn plugin_ctx(&self, _plugin: &str) -> Option<SessionCtx> {
        self.ctx.get().cloned()
    }

    async fn models(&self, _refresh: bool) -> Result<ModelOffers> {
        let model = |id: &str, called: &str, featured| {
            let mut model = OfferedModel::new(id);
            model.display_name = Some(called.to_owned());
            model.effort = Some("high".to_owned());
            model.featured = featured;
            model
        };
        let provider = |name: &str, models| ProviderOffers::new(name, OffersState::Listed, models);
        let others = vec![model("gpt", "GPT", true)];
        let own = vec![
            model("opus", "Opus", true),
            model("haiku", "Haiku", false),
            model("fable", "Fable", true),
        ];
        let providers = vec![provider("openai", others), provider("anthropic", own)];
        Ok(ModelOffers::new("anthropic/opus", providers))
    }

    async fn agents(&self) -> Result<Vec<AgentInfo>> {
        Ok(Vec::new())
    }

    async fn hold_project(&self, request: HoldRequest) -> Result<ProjectHold> {
        let plugin = request.plugin.clone();
        *self.held.lock().unwrap() = Some(request);
        let enforced = self.sandboxed.load(Ordering::SeqCst);
        let folders = match enforced {
            true => vec!["target/".to_owned()],
            false => Vec::new(),
        };
        Ok(ProjectHold::new(plugin, enforced, true, folders))
    }

    fn project_hold(&self) -> Option<ProjectHold> {
        let held = self.held.lock().unwrap();
        let plugin = held.as_ref()?.plugin.clone();
        Some(ProjectHold::new(plugin, true, true, Vec::new()))
    }

    fn release_project(&self, _plugin: &str) -> Result<()> {
        *self.held.lock().unwrap() = None;
        Ok(())
    }

    fn tell_model(&self, told: Message) -> Result<()> {
        self.told.lock().unwrap().push(told);
        Ok(())
    }

    async fn context(&self) -> Result<ContextInfo> {
        Ok(self.context.lock().unwrap().clone())
    }

    async fn edit_context(&self, edit: ContextEdit) -> Result<()> {
        self.context.lock().unwrap().edits.push(edit);
        Ok(())
    }

    async fn ask_owner(&self, question: QuestionRequest) -> Result<Option<QuestionReply>> {
        let question = question.validate()?;
        self.questions.lock().unwrap().push(question);
        let answer = self.answers.lock().unwrap().pop_front();
        Ok(match answer {
            None => std::future::pending().await,
            Some(Owner::IsAway) => None,
            Some(Owner::Later(notes)) => Some(QuestionReply::Reviewed(ReviewReply::later(notes))),
            Some(Owner::Answers(answer, notes)) => {
                Some(QuestionReply::Reviewed(ReviewReply::new(answer, notes)))
            }
            Some(Owner::Fills(answer, given)) => {
                let given = given
                    .iter()
                    .map(|(id, value)| (id.to_string(), value.to_string()));
                let reply = ReviewReply::new(answer, "").with_given(given.collect());
                Some(QuestionReply::Reviewed(reply))
            }
            Some(Owner::Chooses(choice)) => Some(QuestionReply::AnsweredChoices {
                choices: vec![choice.to_owned()],
                context: None,
            }),
        })
    }

    fn tell_owner(&self, news: OwnerNews) {
        self.news.lock().unwrap().push(news);
    }

    fn goes_on(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl SessionDriver for Session {
    async fn ask(&self, _task: &str) -> Result<String> {
        Err(Error::Invalid("not here".to_owned()))
    }

    async fn send(&self, _input: Input) -> Result<TurnId> {
        Err(Error::Invalid("not here".to_owned()))
    }

    async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
        Err(Error::Invalid("not here".to_owned()))
    }

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        Ok(SessionSnapshot::default())
    }

    async fn interrupt(&self) -> Result<()> {
        Ok(())
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        Err(Error::Invalid("no turn".to_owned()))
    }

    async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
        Err(Error::Invalid("not here".to_owned()))
    }

    async fn permissions(&self) -> Result<PermissionReport> {
        Ok(PermissionReport::default())
    }
}

/// A surface that writes down which session it is to open.
#[derive(Default)]
pub(crate) struct Screen {
    pub(crate) opened: Mutex<Vec<SwitchTo>>,
    /// Why it can't open one.
    pub(crate) refuses: Option<&'static str>,
}

#[async_trait]
impl FrontendServices for Screen {
    fn print(&self, _: &str) {}

    fn notice(&self, _: NoticeKind, _: &str) {}

    fn done(&self) {}

    fn submit(&self, _: String) -> Result<()> {
        Ok(())
    }

    async fn ask(&self, _: &str) -> Result<String> {
        Ok(String::new())
    }

    async fn pick(&self, _: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
        Ok(None)
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        unreachable!("nothing asks for the sessions")
    }

    async fn switch_to(&self, to: SwitchTo) -> Result<Switched> {
        if let Some(why) = self.refuses {
            return Err(Error::Invalid(why.to_owned()));
        }
        self.opened.lock().unwrap().push(to);
        Ok(Switched::new(SessionId::from("ses_2")))
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        Vec::new()
    }

    fn quit(&self) {}
}

pub(crate) fn redact(text: &str) -> String {
    text.replace("sk-secret", "[redacted]")
}

pub(crate) struct World {
    pub(crate) temp: tempfile::TempDir,
    pub(crate) session: Arc<Session>,
    #[expect(dead_code, reason = "the context looks things up in it")]
    state: SessionState,
    said: Arc<Mutex<Vec<String>>>,
    recorded: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
    pub(crate) warned: Arc<Mutex<Vec<String>>>,
    pub(crate) hub: Arc<Hub>,
}

impl World {
    pub(crate) fn new() -> Self {
        Self::at(tempfile::tempdir().expect("a folder"), "ses_1", None)
    }

    /// The same session in a new process, after one that was killed.
    pub(crate) fn again(self) -> Self {
        Self::at(self.temp, "ses_1", None)
    }

    /// The session that this one hands its work off to.
    pub(crate) fn next(&self) -> Self {
        let from = Some(self.session.dir.clone());
        Self::at(tempfile::tempdir().expect("a folder"), "ses_2", from)
    }

    pub(crate) fn handle(&self) -> Arc<dyn SessionHandle> {
        self.session.clone()
    }

    fn at(temp: tempfile::TempDir, id: &str, from: Option<PathBuf>) -> Self {
        let root = temp.path().canonicalize().expect("a path");
        let project = root.join("project");
        std::fs::create_dir_all(&project).expect("a folder");
        let dir = root.join("session");
        let state = SessionState::new();
        state.set_session_dir(Some(dir.clone()));
        state.set_handed_off_dir(from);
        let env = vec![("PATH".to_owned(), std::env::var("PATH").unwrap_or_default())];
        let info = ExecutorInfo::new(true, "test");
        state.set_confinement(Arc::new(ProcessExecutor::new("test", info)), env);
        state.set_redactor(Some(Arc::new(redact)));
        let said = Arc::new(Mutex::new(Vec::new()));
        let told = Arc::clone(&said);
        state.set_noticer(Arc::new(move |kind, text| {
            let NoticeKind::Plan(note) = kind else {
                panic!("{text} is not about the plan");
            };
            told.lock().unwrap().push(format!("{} {text}", note.mark()));
        }));
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let told = Arc::clone(&recorded);
        state.set_recorder(Arc::new(move |_, kind, data| {
            told.lock().unwrap().push((kind.to_owned(), data));
        }));
        let warned = Arc::new(Mutex::new(Vec::new()));
        let told = Arc::clone(&warned);
        state.set_warner(Arc::new(move |_, warning| {
            told.lock().unwrap().push(warning.message.clone());
        }));
        let mut context = ContextInfo::default();
        context.entries = vec![
            ContextEntry::new("msg_1", "user", 5),
            ContextEntry::new("msg_2", "assistant", 5).with_tool_calls(true),
        ];
        let session = Arc::new(Session {
            told: Mutex::default(),
            questions: Mutex::default(),
            answers: Mutex::default(),
            news: Mutex::default(),
            held: Mutex::default(),
            busy: AtomicBool::new(false),
            sandboxed: AtomicBool::new(true),
            unattended: AtomicBool::new(false),
            context: Mutex::new(context),
            depth: 0,
            id: SessionId::from(id),
            ctx: OnceLock::new(),
            dir,
            cwd: project.clone(),
        });
        state.set_session_handle(Some(session.clone()));
        let ctx = state.ctx(&SessionId::from(id), &project, crate::ID);
        let _ = session.ctx.set(ctx);
        Self {
            temp,
            session,
            state,
            said,
            recorded,
            warned,
            hub: Arc::default(),
        }
    }

    pub(crate) fn track(&self) -> Arc<Track> {
        let ctx = self.session.plugin_ctx(crate::ID).expect("a context");
        self.hub.track(&ctx)
    }

    pub(crate) fn facts(&self) -> PlanFacts {
        self.track().facts().expect("a plan")
    }

    /// What the conversation says since this was last asked.
    pub(crate) fn said(&self) -> Vec<String> {
        std::mem::take(&mut *self.said.lock().unwrap())
    }

    /// What the model was told since this was last asked.
    pub(crate) fn told(&self) -> Vec<Message> {
        std::mem::take(&mut *self.session.told.lock().unwrap())
    }

    /// The one thing that it was told.
    pub(crate) fn only_told(&self) -> Message {
        let mut told = self.told();
        assert_eq!(told.len(), 1, "{told:#?}");
        told.remove(0)
    }

    pub(crate) fn answered(&self) -> Vec<PlanAnswered> {
        let recorded = self.recorded.lock().unwrap();
        let answers = recorded.iter();
        answers
            .filter_map(|(kind, data)| PlanAnswered::read(crate::ID, kind, data))
            .collect()
    }

    /// How the log last says that the plan stands.
    pub(crate) fn stood(&self) -> Option<PlanFacts> {
        let recorded = self.recorded.lock().unwrap().clone();
        recorded.iter().rev().find_map(|(kind, data)| {
            match CommandNews::read(crate::ID, kind, data)? {
                CommandNews::Stands {
                    facts: CommandFacts::Plan(facts),
                    ..
                } => Some(facts),
                _ => None,
            }
        })
    }

    pub(crate) fn owner(&self, does: Owner) {
        self.session.answers.lock().unwrap().push_back(does);
    }

    pub(crate) fn is_held(&self) -> bool {
        self.session.held.lock().unwrap().is_some()
    }

    /// Which messages Servo has pinned.
    pub(crate) fn pinned(&self) -> Vec<String> {
        let context = self.session.context.lock().unwrap();
        let pins = servo_agent_plugin_sdk::plugin_pins(&context.edits);
        pins.into_iter().map(|(id, ..)| id.to_string()).collect()
    }

    /// Have the model write a file of plan `id`.
    pub(crate) fn writes(&self, id: u32, name: &str, what: impl AsRef<[u8]>) {
        let folder = format!("plan/{id}/{name}");
        let file = self.session.dir.join(folder);
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
        std::fs::write(file, what).expect("a file");
    }

    pub(crate) async fn starts(&self) -> String {
        let track = self.track();
        let starts = track.start_for_model(ModelStarts::Allow, "it is large");
        starts.await.expect("plan mode")
    }

    /// Have the model write a plan with `tasks` and propose it, and the owner `does`.
    pub(crate) async fn proposes(&self, tasks: &[&str], why: &str, does: Owner) {
        let id = self.facts().id;
        self.writes(id, "plan.md", plan(tasks));
        self.owner(does);
        self.track().propose(why).await.expect("it is proposed");
        self.settles().await;
    }

    /// A plan with `tasks` that the owner approved, of which nothing was said yet.
    pub(crate) async fn works_on(tasks: &[&str]) -> Self {
        let world = Self::new();
        world.starts().await;
        world
            .proposes(tasks, "", Owner::Answers("approve", ""))
            .await;
        assert_eq!(world.facts().state, PlanState::Working);
        world.said();
        world.told();
        world
    }

    /// Wait until the answers that there are were carried out.
    pub(crate) async fn settles(&self) {
        for _ in 0..500 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            if self.session.answers.lock().unwrap().is_empty() {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
    }

    pub(crate) fn hears(&self) -> Option<Told> {
        self.track().heard()
    }

    /// A turn in which the model ran a command, and how it ended.
    pub(crate) fn takes_a_turn(&self, reason: TurnReason) {
        let turn = TurnId::from("turn_1");
        self.track().turn_started(&turn);
        self.track().ran();
        self.track().turn_ended(&turn, reason);
    }
}

pub(crate) fn plan(tasks: &[&str]) -> String {
    let tasks: Vec<String> = tasks.iter().map(|task| format!("  - {task}\n")).collect();
    let tasks = tasks.concat();
    format!("---\ntitle: Keep sessions\ntasks:\n{tasks}---\n\nThey are slow.\n\nSo change it.\n")
}

//! A session that only writes down what is asked of it, a second model that says what a test
//! has it say, and an owner in front of a screen.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use servo_agent_plugin_sdk::host::SessionState;
use servo_agent_plugin_sdk::protocol::{CommandFacts, CommandNews, GoalFacts};
use servo_agent_plugin_sdk::{
    CallId, ChildSpec, CommandDoc, Error, EventStream, ExecutorInfo, FrontendServices, Input,
    ModelInfo, NoticeKind, OpenPage, OwnTurn, OwnerNews, Page, PageAct, PageAnswer, PageContent,
    PageFilled, PageQuestion, PermissionCheck, PermissionVerdict, PickItem, ProcessExecutor,
    QuestionReply, QuestionRequest, ReplyEnd, Result, SessionCtx, SessionDriver, SessionHandle,
    SessionId, SessionOps, SessionRef, SessionSnapshot, Sessions, Spawned, SpendLimit, Spending,
    SummarizerReply, SummarizerRequest, SwitchTo, Switched, TurnId, TurnOutcome, TurnReason,
};

use crate::goal::{Goal, Stands, Wish};
use crate::track::{Hub, Told, Track};

/// What the owner does with a question in the conversation.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Owner {
    Chooses(&'static str),
    Declines,
    IsAway,
    /// They close the session, which takes the question back.
    Closes,
}

#[derive(Default)]
pub(crate) struct Session {
    pub(crate) turns: Mutex<Vec<OwnTurn>>,
    pub(crate) questions: Mutex<Vec<QuestionRequest>>,
    /// What the owner does, one question after the other. Without one they think.
    pub(crate) answers: Mutex<VecDeque<Owner>>,
    pub(crate) news: Mutex<Vec<OwnerNews>>,
    pub(crate) interrupted: AtomicUsize,
    /// Whether something else has the session go on.
    pub(crate) busy: AtomicBool,
    /// What the second model says, one request after the other.
    pub(crate) verdicts: Mutex<VecDeque<Result<SummarizerReply>>>,
    pub(crate) judged: Mutex<Vec<SummarizerRequest>>,
    pub(crate) over: AtomicBool,
    pub(crate) depth: u8,
    ctx: OnceLock<SessionCtx>,
    dir: PathBuf,
    cwd: PathBuf,
}

impl SessionRef for Session {
    fn id(&self) -> SessionId {
        SessionId::from("ses_1")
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

    fn redact_text(&self, text: &str) -> String {
        redact(text)
    }

    fn hooks_active(&self, _plugin: &str) -> bool {
        true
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

    async fn start_turn(&self, turn: OwnTurn) -> Result<TurnId> {
        if self.over.load(Ordering::SeqCst) {
            return Err(Error::Invalid("it is over".to_owned()));
        }
        let mut turns = self.turns.lock().unwrap();
        turns.push(turn);
        Ok(TurnId::from(format!("own_{}", turns.len())))
    }

    async fn ask_owner(&self, question: QuestionRequest) -> Result<Option<QuestionReply>> {
        let question = question.validate()?;
        self.questions.lock().unwrap().push(question);
        let answer = self.answers.lock().unwrap().pop_front();
        match answer {
            None => std::future::pending().await,
            Some(Owner::Declines) => Ok(Some(QuestionReply::Declined)),
            Some(Owner::IsAway) => Ok(None),
            Some(Owner::Closes) => Err(Error::Other("the question was cancelled".to_owned())),
            Some(Owner::Chooses(choice)) => Ok(Some(QuestionReply::AnsweredChoices {
                choices: vec![choice.to_owned()],
                context: None,
            })),
        }
    }

    fn tell_owner(&self, news: OwnerNews) {
        self.news.lock().unwrap().push(news);
    }

    fn goes_on(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    async fn ask_summarizer(&self, request: SummarizerRequest) -> Result<SummarizerReply> {
        self.judged.lock().unwrap().push(request);
        let verdict = self.verdicts.lock().unwrap().pop_front();
        verdict.expect("a second model was asked")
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
        self.interrupted.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        Err(Error::Invalid("no turn".to_owned()))
    }

    async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
        Err(Error::Invalid("not here".to_owned()))
    }

    async fn check_permissions(&self, line: &str) -> Result<PermissionCheck> {
        let verdict = match line.starts_with("rm ") {
            true => PermissionVerdict::Deny,
            false => PermissionVerdict::Ask,
        };
        Ok(PermissionCheck::new(verdict, Vec::new()))
    }
}

/// Run the session's commands with `more` in their environment.
fn confine(state: &SessionState, more: Vec<(String, String)>) {
    let mut env: Vec<(String, String)> = ["PATH", "HOME"]
        .map(|name| (name.to_owned(), std::env::var(name).unwrap_or_default()))
        .to_vec();
    env.push(("GIT_CONFIG_GLOBAL".to_owned(), "/dev/null".to_owned()));
    env.extend(more);
    let info = ExecutorInfo::new(true, "test");
    state.set_confinement(Arc::new(ProcessExecutor::new("test", info)), env);
}

pub(crate) fn redact(text: &str) -> String {
    text.replace("sk-secret", "[redacted]")
}

/// What the session cost, or that its model has no price.
#[derive(Debug, Default)]
pub(crate) struct Purse {
    pub(crate) spent: AtomicU64,
    pub(crate) unknown: AtomicBool,
}

#[async_trait]
impl Spending for Purse {
    fn limits(&self) -> Vec<SpendLimit> {
        Vec::new()
    }

    async fn restore(&self) -> Result<()> {
        Ok(())
    }

    fn reached(&self) -> Option<servo_agent_plugin_sdk::LimitReached> {
        None
    }

    fn reserve(
        &self,
        _: Option<servo_agent_plugin_sdk::Spend>,
    ) -> Option<servo_agent_plugin_sdk::LimitReached> {
        None
    }

    fn cost_micros(&self) -> Option<u64> {
        let known = !self.unknown.load(Ordering::SeqCst);
        known.then(|| self.spent.load(Ordering::SeqCst))
    }
}

pub(crate) struct World {
    pub(crate) temp: tempfile::TempDir,
    pub(crate) session: Arc<Session>,
    state: SessionState,
    said: Arc<Mutex<Vec<(NoticeKind, String)>>>,
    stands: Arc<Mutex<Vec<CommandNews>>>,
    pub(crate) warned: Arc<Mutex<Vec<String>>>,
    pub(crate) hub: Arc<Hub>,
    pub(crate) purse: Arc<Purse>,
}

impl World {
    pub(crate) fn new() -> Self {
        Self::at(0, tempfile::tempdir().expect("a folder"))
    }

    /// The same session in a new process.
    pub(crate) fn again(self) -> Self {
        // It ended without a word, as a process does that is killed.
        Self::at(self.session.depth, self.temp)
    }

    pub(crate) fn at(depth: u8, temp: tempfile::TempDir) -> Self {
        let root = temp.path().canonicalize().expect("a path");
        let project = root.join("project");
        std::fs::create_dir_all(&project).expect("a folder");
        let dir = root.join("session");
        let state = SessionState::new();
        state.set_session_dir(Some(dir.clone()));
        confine(&state, Vec::new());
        state.set_redactor(Some(Arc::new(redact)));
        let said = Arc::new(Mutex::new(Vec::new()));
        let told = Arc::clone(&said);
        state.set_noticer(Arc::new(move |kind, text| {
            told.lock().unwrap().push((kind, text.to_owned()));
        }));
        let stands = Arc::new(Mutex::new(Vec::new()));
        let told = Arc::clone(&stands);
        state.set_recorder(Arc::new(move |plugin, kind, data| {
            let news = CommandNews::read(plugin, kind, &data).expect("news of a command");
            told.lock().unwrap().push(news);
        }));
        let warned = Arc::new(Mutex::new(Vec::new()));
        let told = Arc::clone(&warned);
        state.set_warner(Arc::new(move |_, warning| {
            told.lock().unwrap().push(warning.message.clone());
        }));
        let purse = Arc::new(Purse::default());
        state.set_spending(purse.clone());
        let session = Arc::new(Session {
            depth,
            dir,
            cwd: project.clone(),
            ..Session::default()
        });
        state.set_session_handle(Some(session.clone()));
        let ctx = state.ctx(&SessionId::from("ses_1"), &project, crate::ID);
        let _ = session.ctx.set(ctx);
        Self {
            temp,
            session,
            state,
            said,
            stands,
            warned,
            hub: Arc::default(),
            purse,
        }
    }

    pub(crate) fn state(&self) -> &SessionState {
        &self.state
    }

    /// Have git say on standard error what it does.
    pub(crate) fn traces_git(&self) {
        let trace = ("GIT_TRACE".to_owned(), "1".to_owned());
        confine(&self.state, vec![trace]);
    }

    pub(crate) fn ctx(&self) -> SessionCtx {
        self.session.plugin_ctx(crate::ID).expect("a context")
    }

    pub(crate) fn handle(&self) -> Arc<dyn SessionHandle> {
        self.session.clone()
    }

    pub(crate) fn project(&self) -> PathBuf {
        self.session.cwd.clone()
    }

    pub(crate) fn track(&self) -> Arc<Track> {
        self.hub.track(&self.ctx())
    }

    pub(crate) fn goal(&self) -> Goal {
        self.track().state().goal.clone().expect("a goal")
    }

    /// What was said of the goal since this was last asked. Each line begins as its kind says.
    pub(crate) fn said(&self) -> Vec<String> {
        let said = std::mem::take(&mut *self.said.lock().unwrap());
        let line = |(kind, text): (NoticeKind, String)| {
            let NoticeKind::Goal(note) = kind else {
                panic!("{text} is not about the goal");
            };
            assert!(text.starts_with(note.head()), "{note:?}: {text}");
            text
        };
        said.into_iter().map(line).collect()
    }

    /// How the goal stood each time the conversation was told, since this was last asked, and
    /// whether that was with the message that set it.
    pub(crate) fn stood(&self) -> Vec<(bool, GoalFacts)> {
        let stands = std::mem::take(&mut *self.stands.lock().unwrap());
        let facts = |news| match news {
            CommandNews::Stands {
                begins,
                facts: CommandFacts::Goal(facts),
                ..
            } => (begins, facts),
            other => panic!("{other:?} is not about the goal"),
        };
        stands.into_iter().map(facts).collect()
    }

    /// Set `wish`, in a turn that the owner's message starts.
    pub(crate) async fn set(&self, wish: Wish) -> Arc<Track> {
        let track = self.track();
        let text = wish.text.clone();
        track.wish(wish);
        track.turn_started(&TurnId::from("turn_1"));
        let told = track.heard(&text, None).await;
        assert!(
            matches!(&told, Some(Told::Brief(brief)) if brief.contains("goal done")),
            "{told:?}"
        );
        track.say_what_waits();
        track
    }

    /// End the turn that runs. `worked` says that it ran a command.
    pub(crate) async fn ends(&self, id: &str, worked: bool) {
        self.ends_as(id, worked, TurnReason::Completed).await;
    }

    pub(crate) async fn ends_as(&self, id: &str, worked: bool, reason: TurnReason) {
        let track = self.track();
        if worked {
            self.runs("cargo test", 0, "31 passed");
        }
        track.turn_ended(&TurnId::from(id), reason).await;
    }

    pub(crate) fn runs(&self, command: &str, code: i32, printed: &str) {
        let what = ("Run it".to_owned(), command.to_owned());
        self.track().ran(what, format!("exit code {code}"), printed);
    }

    pub(crate) fn turns(&self) -> usize {
        self.session.turns.lock().unwrap().len()
    }

    /// Have the second model say `text`.
    pub(crate) fn judges(&self, text: &str) {
        let reply = SummarizerReply::new(text, ReplyEnd::Complete, Default::default());
        self.session.verdicts.lock().unwrap().push_back(Ok(reply));
    }

    pub(crate) fn owner(&self, does: Owner) {
        self.session.answers.lock().unwrap().push_back(does);
    }

    pub(crate) fn spend(&self, micros: u64) {
        self.purse.spent.fetch_add(micros, Ordering::SeqCst);
    }

    /// Wait until the goal stands as `stands`.
    pub(crate) async fn until(&self, stands: Stands) {
        for _ in 0..500 {
            if self.goal().stands == stands {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("it stands as {:?}", self.goal().stands);
    }
}

pub(crate) fn wish(text: &str) -> Wish {
    crate::form::fresh(text, crate::settings::Limits::default())
}

pub(crate) fn call(id: &str) -> CallId {
    CallId::from(id)
}

/// What the owner does on pages, in order.
pub(crate) enum Does {
    Act(&'static str),
    /// Fill in the lines.
    Fills([&'static str; 4]),
    GoesBack,
}

#[derive(Default)]
pub(crate) struct Shown {
    pub(crate) pages: Mutex<Vec<Page>>,
    pub(crate) questions: Mutex<Vec<PageQuestion>>,
    pub(crate) told: Mutex<Vec<String>>,
    does: Mutex<VecDeque<Does>>,
}

#[derive(Default)]
pub(crate) struct Screen {
    pub(crate) said: Mutex<Vec<String>>,
    pub(crate) sent: Mutex<Vec<(String, Option<String>)>>,
    pub(crate) shown: Arc<Shown>,
    pub(crate) done: AtomicBool,
    /// Whether it can show no page.
    pub(crate) plain: bool,
    /// Whether it can send no message.
    pub(crate) refuses: bool,
}

impl Screen {
    pub(crate) fn doing(does: impl IntoIterator<Item = Does>) -> Self {
        let screen = Self::default();
        *screen.shown.does.lock().unwrap() = does.into_iter().collect();
        screen
    }

    pub(crate) fn all(&self) -> String {
        self.said.lock().unwrap().join("\n")
    }

    /// The last page, as text.
    pub(crate) fn page(&self) -> String {
        drawn(self.shown.pages.lock().unwrap().last().expect("a page"))
    }
}

/// A page as text: its title, each row with its cells and what is beside it, and the keys.
pub(crate) fn drawn(page: &Page) -> String {
    let PageContent::Browser { browser, sheets } = &page.content else {
        panic!("only rows are shown");
    };
    let mut text = page.title.clone();
    for (at, row) in browser.rows.iter().enumerate() {
        let cells: Vec<&str> = row.cells.iter().map(|cell| cell.text.as_str()).collect();
        let line = format!("{} {}  {}", row.mark.text, row.text, cells.join(" "));
        text.push_str(&format!("\n{}", line.trim()));
        for part in sheets.read(at, servo_agent_plugin_sdk::Sheet::Details) {
            match part {
                servo_agent_plugin_sdk::PagePart::Field { name, value, .. } => {
                    text.push_str(&format!("\n  | {name}: {value}"));
                }
                other => text.push_str(&format!("\n  | {other:?}")),
            }
        }
    }
    let keys: Vec<&str> = browser
        .actions
        .iter()
        .map(|action| action.label.as_str())
        .collect();
    text.push_str(&format!("\n[{}]", keys.join(", ")));
    text
}

struct Up(Arc<Shown>);

#[async_trait]
impl OpenPage for Up {
    async fn next(&self) -> Option<PageAct> {
        let does = self.0.does.lock().unwrap().pop_front();
        match does? {
            Does::Act(action) => Some(PageAct::new(action, Vec::new())),
            Does::GoesBack => None,
            Does::Fills(_) => panic!("nothing was asked"),
        }
    }

    async fn ask(&self, question: PageQuestion) -> Option<PageAnswer> {
        self.0.questions.lock().unwrap().push(question);
        let does = self.0.does.lock().unwrap().pop_front();
        match does {
            Some(Does::Fills(lines)) => {
                let typed = lines.map(str::to_owned).to_vec();
                Some(PageAnswer::Filled(PageFilled::default().with_typed(typed)))
            }
            Some(Does::GoesBack) => None,
            _ => panic!("it was asked"),
        }
    }

    fn show(&self, page: Page) {
        self.0.pages.lock().unwrap().push(page);
    }

    fn say(&self, text: &str) {
        self.0.told.lock().unwrap().push(text.to_owned());
    }
}

#[async_trait]
impl FrontendServices for Screen {
    fn print(&self, markdown: &str) {
        self.said.lock().unwrap().push(markdown.to_owned());
    }

    fn notice(&self, _kind: NoticeKind, message: &str) {
        self.print(message);
    }

    fn done(&self) {
        self.done.store(true, Ordering::SeqCst);
    }

    fn submit(&self, text: String) -> Result<()> {
        if self.refuses {
            return Err(Error::Invalid("not sent".to_owned()));
        }
        self.sent.lock().unwrap().push((text, None));
        Ok(())
    }

    fn submit_as(&self, text: String, line: String) -> Result<()> {
        self.sent.lock().unwrap().push((text, Some(line)));
        Ok(())
    }

    async fn ask(&self, _: &str) -> Result<String> {
        Ok(String::new())
    }

    async fn pick(&self, _: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
        Ok(None)
    }

    async fn open_page(&self, page: Page) -> Result<Box<dyn OpenPage>> {
        if self.plain {
            return Err(Error::Invalid("no pages".to_owned()));
        }
        self.shown.pages.lock().unwrap().push(page);
        Ok(Box::new(Up(Arc::clone(&self.shown))))
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        unreachable!("nothing asks for the sessions")
    }

    async fn switch_to(&self, _: SwitchTo) -> Result<Switched> {
        Err(Error::Invalid("this surface opens no session".to_owned()))
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        Vec::new()
    }

    fn quit(&self) {}
}

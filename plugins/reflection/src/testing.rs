//! A project whose sessions, memories, and model are what a test says, and an owner in front
//! of a screen.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use jiff::Timestamp;
use serde_json::Value;
use servo_agent_plugin_sdk::GitHubReader;
use servo_agent_plugin_sdk::host::SessionState;
use servo_agent_plugin_sdk::{
    AgentDraft, AgentSources, ChildSpec, CommandDoc, CommandHook, ConfigAdmin, ConfigApplied,
    ConfigApply, ConfigChange, ConfigDraft, ConfigEntry, ContextDraft, ContextSources,
    ContextStrategy, Error, EventStream, FileDiff, FrontendServices, HookSources, Input,
    KeptMemory, KnownAgent, KnownServer, KnownSkill, KnownTool, KnownWorkflow, LineSide,
    McpSources, Memories, MemoryBy, MemoryEdit, MemoryMade, MemoryNeed, MemoryProblem, MemoryStore,
    ModelInfo, ModelOffers, ModelPick, ModelRef, NoDraft, NoticeKind, OpenPage, OwnChoice,
    OwnModel, OwnReply, OwnRequest, Page, PageAct, PageAnswer, PageContent, PagePart, PageQuestion,
    PastCommand, PastPart, PastSession, PastSessions, PastTask, PastText, PastWhat, PastWords,
    PickItem, ProjectContext, ReplyEnd, Result, ServiceHandle, SessionCtx, SessionDriver,
    SessionHandle, SessionId, SessionMemory, SessionOps, SessionRef, SessionSnapshot, Sessions,
    SkillDraft, SkillSources, Spawned, StricterRule, SwitchTo, Switched, Theme, ThemeAdmin,
    ThemeList, TurnId, TurnOutcome, WorkOrigin, WorkflowDraft, WorkflowSources,
};

use crate::kept::{Kept, now};
use crate::pass::{Hub, Reflection};
use crate::settings::{Change, Settings};

pub(crate) const HOUR: i64 = 60 * 60;

/// The notes, and every edit that was asked for.
#[derive(Default)]
pub(crate) struct Notes {
    pub(crate) there: Mutex<Memories>,
    pub(crate) edits: Mutex<Vec<MemoryEdit>>,
    /// What becomes of the next edits. Without one an edit is made, or waits when it says why.
    pub(crate) next: Mutex<VecDeque<std::result::Result<MemoryMade, MemoryProblem>>>,
    pub(crate) undone: Mutex<Vec<String>>,
    /// The notes that a session started with, whichever it is.
    pub(crate) start: Mutex<Vec<SessionMemory>>,
    pub(crate) needs: Mutex<Vec<(String, bool, MemoryNeed)>>,
    pub(crate) marks: Mutex<Vec<String>>,
    pub(crate) broken: AtomicBool,
}

#[async_trait]
impl MemoryStore for Notes {
    async fn read(&self) -> std::result::Result<Memories, MemoryProblem> {
        match self.broken.load(Ordering::SeqCst) {
            true => Err(MemoryProblem::Unreadable("no such folder".to_owned())),
            false => Ok(self.there.lock().unwrap().clone()),
        }
    }

    async fn edit(&self, edit: MemoryEdit) -> std::result::Result<MemoryMade, MemoryProblem> {
        let waits = edit.waits.is_some();
        self.edits.lock().unwrap().push(edit);
        self.next
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(match waits {
                true => Ok(MemoryMade::Waits),
                false => Ok(MemoryMade::Made),
            })
    }

    async fn undo(&self, name: &str) -> std::result::Result<(), MemoryProblem> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(MemoryProblem::Changed);
        }
        self.undone.lock().unwrap().push(name.to_owned());
        Ok(())
    }

    async fn at_start(
        &self,
        _: &SessionId,
    ) -> std::result::Result<Vec<SessionMemory>, MemoryProblem> {
        Ok(self.start.lock().unwrap().clone())
    }

    async fn needed(
        &self,
        _: &SessionId,
        needs: Vec<(String, bool, MemoryNeed)>,
    ) -> std::result::Result<(), MemoryProblem> {
        self.needs.lock().unwrap().extend(needs);
        Ok(())
    }

    async fn mark(&self, name: &str) -> std::result::Result<bool, MemoryProblem> {
        self.marks.lock().unwrap().push(name.to_owned());
        Ok(true)
    }
}

/// The model that reads. A request and its answer cost what `price` says, or nothing is known.
#[derive(Default)]
pub(crate) struct Reader {
    pub(crate) answers: Mutex<VecDeque<Result<OwnReply>>>,
    pub(crate) asked: Mutex<Vec<OwnRequest>>,
    pub(crate) price: Mutex<Option<u64>>,
    /// Which model each session was to be read by.
    pub(crate) chosen: Mutex<Vec<OwnChoice>>,
}

struct Asked(Arc<Reader>, ModelRef);

#[async_trait]
impl OwnModel for Asked {
    fn model(&self) -> ModelRef {
        self.1.clone()
    }

    fn context_window(&self) -> Option<u64> {
        Some(200_000)
    }

    fn most(&self, _: &OwnRequest) -> Option<u64> {
        *self.0.price.lock().unwrap()
    }

    async fn ask(&self, request: OwnRequest) -> Result<OwnReply> {
        self.0.asked.lock().unwrap().push(request);
        let answer = self.0.answers.lock().unwrap().pop_front();
        answer.unwrap_or_else(|| Err(Error::Other("the provider is down".to_owned())))
    }
}

#[derive(Default)]
pub(crate) struct Past {
    pub(crate) list: Mutex<Vec<PastSession>>,
    pub(crate) texts: Mutex<HashMap<String, PastText>>,
    pub(crate) read: Mutex<Vec<String>>,
}

struct Shares(Arc<Past>);

#[async_trait]
impl PastSessions for Shares {
    async fn list(&self) -> Result<Vec<PastSession>> {
        Ok(self.0.list.lock().unwrap().clone())
    }

    async fn read(&self, id: &SessionId) -> Result<PastText> {
        self.0.read.lock().unwrap().push(id.to_string());
        let texts = self.0.texts.lock().unwrap();
        let text = texts.get(id.as_str()).cloned();
        text.ok_or_else(|| Error::Other("its log is damaged".to_owned()))
    }
}

pub(crate) struct Session {
    pub(crate) reader: Arc<Reader>,
    pub(crate) past: Arc<Past>,
    pub(crate) origin: Mutex<WorkOrigin>,
    pub(crate) busy: AtomicBool,
    ctx: OnceLock<SessionCtx>,
}

impl SessionRef for Session {
    fn id(&self) -> SessionId {
        SessionId::from("ses_now")
    }

    fn depth(&self) -> u8 {
        0
    }

    fn dir(&self) -> Option<PathBuf> {
        None
    }

    fn cwd(&self) -> Option<PathBuf> {
        None
    }

    fn redact_text(&self, text: &str) -> String {
        text.replace("hunter2", "[redacted]")
    }

    fn hooks_active(&self, _: &str) -> bool {
        true
    }
}

fn not_here<T>() -> Result<T> {
    Err(Error::Invalid("not here".to_owned()))
}

#[async_trait]
impl SessionOps for Session {
    async fn models(&self, _: bool) -> Result<ModelOffers> {
        Ok(ModelOffers::default())
    }

    async fn spawn(&self, _: ChildSpec) -> Result<Spawned> {
        not_here()
    }

    fn plugin_ctx(&self, _: &str) -> Option<SessionCtx> {
        self.ctx.get().cloned()
    }

    fn work_origin(&self) -> Option<WorkOrigin> {
        Some(*self.origin.lock().unwrap())
    }

    fn own_model(&self, choice: &OwnChoice) -> Result<Arc<dyn OwnModel>> {
        self.reader.chosen.lock().unwrap().push(choice.clone());
        let model = match choice {
            OwnChoice::Named(name) if name.starts_with("gone/") => {
                return Err(Error::Invalid("no provider is called gone".to_owned()));
            }
            OwnChoice::Named(name) => {
                let (provider, model) = name.split_once('/').unwrap_or_default();
                ModelRef::new(provider, model)
            }
            OwnChoice::Beside(model) => ModelRef::new(&model.provider, "small"),
            _ => unreachable!("reflection asks for no other"),
        };
        Ok(Arc::new(Asked(Arc::clone(&self.reader), model)))
    }

    fn past_sessions(&self) -> Result<Arc<dyn PastSessions>> {
        Ok(Arc::new(Shares(Arc::clone(&self.past))))
    }
}

#[async_trait]
impl SessionDriver for Session {
    async fn ask(&self, _: &str) -> Result<String> {
        not_here()
    }

    async fn send(&self, _: Input) -> Result<TurnId> {
        not_here()
    }

    async fn subscribe(&self, _: Option<u64>) -> Result<EventStream> {
        not_here()
    }

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        not_here()
    }

    async fn interrupt(&self) -> Result<()> {
        not_here()
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        not_here()
    }

    async fn set_model(&self, _: &str) -> Result<ModelInfo> {
        not_here()
    }

    async fn apply_config(&self) -> Result<ConfigApplied> {
        match self.busy.load(Ordering::SeqCst) {
            true => Ok(ConfigApplied::AfterTurn),
            false => Err(Error::Other("it does not load".to_owned())),
        }
    }
}

/// A project with an `AGENTS.md`, which takes any line until it is full.
#[derive(Default)]
pub(crate) struct Files {
    pub(crate) is_full: AtomicBool,
}

impl ContextSources for Files {
    fn find(&self, root: &Path) -> ProjectContext {
        let Ok(text) = std::fs::read_to_string(root.join("AGENTS.md")) else {
            return ProjectContext::default();
        };
        let mut files = vec!["AGENTS.md".to_owned()];
        files.extend(
            root.join("web/AGENTS.md")
                .is_file()
                .then(|| "web/AGENTS.md".to_owned()),
        );
        let main = ContextStrategy::new("AGENTS.md", text.lines().count(), files);
        let mut all = vec![main.with_is_main(true)];
        if root.join("CLAUDE.md").is_file() {
            all.push(ContextStrategy::new(
                "CLAUDE.md",
                1,
                vec!["CLAUDE.md".to_owned()],
            ));
        }
        let long = self.is_full.load(Ordering::SeqCst);
        ProjectContext::new(all).with_too_long(match long {
            true => vec!["AGENTS.md".to_owned()],
            false => Vec::new(),
        })
    }

    fn add(
        &self,
        root: &Path,
        line: &str,
        _: Option<&str>,
    ) -> std::result::Result<Vec<ContextDraft>, NoDraft> {
        if self.is_full.load(Ordering::SeqCst) {
            return Err(NoDraft::Full("AGENTS.md".to_owned()));
        }
        let old = std::fs::read_to_string(root.join("AGENTS.md")).ok();
        let text = old.clone().unwrap_or_default();
        match text.contains(line) {
            true => Err(NoDraft::Said),
            false => {
                let new = format!("{text}- {line}\n");
                Ok(vec![ContextDraft::new("AGENTS.md", old, new)])
            }
        }
    }
}

/// Workflows of which one has a step for each heading and a command for each `- run:`.
pub(crate) struct Flows;

impl WorkflowSources for Flows {
    fn guide(&self) -> &str {
        "THE GUIDE"
    }

    fn find(&self) -> Vec<KnownWorkflow> {
        let ship = KnownWorkflow::new("ship", "Ship it");
        let text = "---\nname: tidy\ndescription: Tidy up\n---\n\n# Tidy\n";
        let tidy = KnownWorkflow::new("tidy", "Tidy up").with_text(Some(text.to_owned()));
        vec![ship, tidy]
    }

    fn check(&self, text: &str) -> std::result::Result<WorkflowDraft, String> {
        let all = |mark: &str| -> Vec<String> {
            let lines = text.lines().filter_map(|line| line.strip_prefix(mark));
            lines.map(str::to_owned).collect()
        };
        let first = |mark: &str| all(mark).into_iter().next().unwrap_or_default();
        let steps = all("# ");
        match steps.is_empty() {
            true => Err("workflow:1: it has no steps".to_owned()),
            false => Ok(WorkflowDraft::new(first("name: "), first("description: "))
                .with_outline(steps)
                .with_limits(first("limits: "))
                .with_commands(all("- run: "))),
        }
    }
}

/// Agent definitions of front matter with `name`, `description`, `read_only`, and maybe `model`.
pub(crate) struct Agents(pub(crate) PathBuf);

pub(crate) const TIDIER: &str =
    "---\nname: tidier\ndescription: Tidies\nmodel: small\nread_only: true\n---\nTidy up.\n";

impl AgentSources for Agents {
    fn find(&self) -> Vec<KnownAgent> {
        let file = (self.0.join(".servo/agents/tidier.md"), TIDIER.to_owned());
        let tidier = KnownAgent::new("tidier", "Tidies").with_file(Some(file));
        vec![KnownAgent::new("mine", "Of the owner"), tidier]
    }

    fn folder(&self) -> Option<PathBuf> {
        Some(self.0.join(".servo/agents"))
    }

    fn write(&self, old: Option<&str>, draft: &AgentDraft) -> std::result::Result<String, String> {
        if draft.name.contains(' ') {
            return Err("name may only use lowercase letters".to_owned());
        }
        let model = old.is_some_and(|old| old.contains("\nmodel: small\n"));
        Ok(format!(
            "---\nname: {}\ndescription: {}\n{}read_only: {}\n---\n{}\n",
            draft.name,
            draft.description,
            if model { "model: small\n" } else { "" },
            draft.read_only,
            draft.instructions
        ))
    }

    fn check(&self, text: &str) -> std::result::Result<AgentDraft, String> {
        let first = |mark: &str| {
            let mut lines = text.lines().filter_map(|line| line.strip_prefix(mark));
            lines.next().map(str::to_owned)
        };
        let (_, body) = text.split_once("\n---\n").ok_or("it is no definition")?;
        let others = first("model: ").map(|_| "model".to_owned());
        let name = first("name: ").unwrap_or_default();
        Ok(
            AgentDraft::new(name, first("description: ").unwrap_or_default())
                .with_instructions(body.trim().to_owned())
                .with_read_only(first("read_only: ").as_deref() == Some("true"))
                .with_others(others.into_iter().collect()),
        )
    }
}

/// The MCP servers that a test says there are.
#[derive(Default)]
pub(crate) struct Servers(pub(crate) Mutex<Vec<KnownServer>>);

impl McpSources for Servers {
    fn find(&self) -> Vec<KnownServer> {
        self.0.lock().unwrap().clone()
    }
}

/// `mcp-jira`, whose tools are named with whether each only reads.
pub(crate) fn jira(tools: &[(&str, bool)]) -> KnownServer {
    let tools = tools
        .iter()
        .map(|(name, reads)| KnownTool::new(*name, *reads));
    KnownServer::new("jira", "mcp-jira", tools.collect())
}

/// One hook that runs already.
struct Hooks;

impl HookSources for Hooks {
    fn find(&self) -> Vec<CommandHook> {
        vec![CommandHook::new(
            "turn_end",
            "task",
            vec!["docs".to_owned()],
        )]
    }

    fn find_all(&self) -> Vec<CommandHook> {
        self.find()
    }
}

/// Skills of front matter with `name`, `description`, and maybe `user-invocable`.
pub(crate) struct Skills(pub(crate) PathBuf);

pub(crate) const RELEASE: &str =
    "---\nname: release\ndescription: Ships\nuser-invocable: false\n---\nTag it.\n";

impl SkillSources for Skills {
    fn find(&self) -> Vec<KnownSkill> {
        let file = self.0.join(".servo/skills/release/SKILL.md");
        let release = KnownSkill::new("release", "Ships").with_file(Some((file, RELEASE.into())));
        vec![KnownSkill::new("mine", "Of the owner"), release]
    }

    fn folder(&self) -> Option<PathBuf> {
        Some(self.0.join(".servo/skills"))
    }

    fn write(&self, old: Option<&str>, draft: &SkillDraft) -> std::result::Result<String, String> {
        if draft.name.contains(' ') {
            return Err("name may only use lowercase letters".to_owned());
        }
        let hidden = old.is_some_and(|old| old.contains("user-invocable: false"));
        Ok(format!(
            "---\nname: {}\ndescription: {}\n{}---\n{}\n",
            draft.name,
            draft.description,
            if hidden {
                "user-invocable: false\n"
            } else {
                ""
            },
            draft.instructions
        ))
    }

    fn check(&self, text: &str) -> std::result::Result<SkillDraft, String> {
        let first = |mark: &str| {
            let mut lines = text.lines().filter_map(|line| line.strip_prefix(mark));
            lines.next().map(str::to_owned)
        };
        let (_, body) = text.split_once("\n---\n").ok_or("it is no skill")?;
        let others = first("user-invocable: ").map(|_| "user-invocable".to_owned());
        let name = first("name: ").unwrap_or_default();
        Ok(
            SkillDraft::new(name, first("description: ").unwrap_or_default())
                .with_instructions(body.trim().to_owned())
                .with_others(others.into_iter().collect()),
        )
    }
}

pub(crate) struct World {
    pub(crate) home: tempfile::TempDir,
    pub(crate) notes: Arc<Notes>,
    pub(crate) session: Arc<Session>,
    pub(crate) reflection: Arc<Reflection>,
    pub(crate) context: Arc<Files>,
    pub(crate) servers: Arc<Servers>,
    state: SessionState,
    noticed: Arc<Mutex<Vec<String>>>,
}

pub(crate) fn settings() -> Settings {
    Settings {
        auto: true,
        model: None,
        every: Duration::from_secs(30 * 60),
        idle: Duration::from_secs(3 * 60 * 60),
        day_micros: 1_000_000,
        changes: vec![Change::Memory],
    }
}

impl World {
    pub(crate) fn new() -> Self {
        Self::with(settings())
    }

    pub(crate) fn with(settings: Settings) -> Self {
        let home = tempfile::tempdir().expect("a folder");
        let project = home.path().join("shop");
        std::fs::create_dir(&project).expect("a folder");
        let context = Arc::new(Files::default());
        let agents = ServiceHandle::<dyn AgentSources>::of(Arc::new(Agents(project.clone())));
        let servers = Arc::<Servers>::default();
        let skills = ServiceHandle::<dyn SkillSources>::of(Arc::new(Skills(project.clone())));
        let notes = Arc::new(Notes::default());
        let reader = Reader::default();
        *reader.price.lock().unwrap() = Some(1_000);
        let session = Arc::new(Session {
            reader: Arc::new(reader),
            past: Arc::default(),
            origin: Mutex::new(WorkOrigin::Owner),
            busy: AtomicBool::new(true),
            ctx: OnceLock::new(),
        });
        let reflection = Arc::new(Reflection {
            kept: Kept::new(home.path()),
            project: "/work/shop".to_owned(),
            settings,
            memories: ServiceHandle::of(notes.clone()),
            root: Some(project),
            context: ServiceHandle::of(context.clone()),
            workflows: ServiceHandle::of(Arc::new(Flows)),
            agents,
            skills,
            hooks: ServiceHandle::of(Arc::new(Hooks)),
            servers: ServiceHandle::of(servers.clone()),
            github: ServiceHandle::default(),
            hub: Arc::<Hub>::default(),
        });
        let state = SessionState::new();
        state.set_session_handle(Some(session.clone()));
        let noticed = Arc::<Mutex<Vec<String>>>::default();
        let notices = Arc::clone(&noticed);
        state.set_noticer(Arc::new(move |_, text| {
            notices.lock().unwrap().push(text.to_owned())
        }));
        let ctx = state.ctx(&SessionId::from("ses_now"), home.path(), crate::ID);
        let _ = session.ctx.set(ctx);
        Self {
            home,
            notes,
            session,
            reflection,
            context,
            servers,
            state,
            noticed,
        }
    }

    /// The same with other settings, as after a reload.
    pub(crate) fn set(&self, settings: Settings) -> Arc<Reflection> {
        Arc::new(Reflection {
            kept: self.reflection.kept.clone(),
            project: self.reflection.project.clone(),
            settings,
            memories: self.reflection.memories.clone(),
            root: self.reflection.root.clone(),
            context: self.reflection.context.clone(),
            workflows: self.reflection.workflows.clone(),
            agents: self.reflection.agents.clone(),
            skills: self.reflection.skills.clone(),
            hooks: self.reflection.hooks.clone(),
            servers: self.reflection.servers.clone(),
            github: self.reflection.github.clone(),
            hub: Arc::clone(&self.reflection.hub),
        })
    }

    /// The same where `github` can be asked.
    pub(crate) fn with_github(&self, github: ServiceHandle<dyn GitHubReader>) -> Reflection {
        let mut own = Arc::into_inner(self.set(self.reflection.settings.clone())).unwrap();
        own.github = github;
        own
    }

    pub(crate) fn ctx(&self) -> SessionCtx {
        self.session.plugin_ctx(crate::ID).expect("a context")
    }

    /// What the conversation said by itself.
    pub(crate) fn noticed(&self) -> Vec<String> {
        std::mem::take(&mut *self.noticed.lock().unwrap())
    }

    pub(crate) fn leaves(&self) {
        self.state.set_ending(true);
    }

    /// Have the session that is open hold `parts`, as something just happened in it.
    pub(crate) fn has(&self, parts: Vec<PastPart>) {
        self.had("ses_now", 0, parts);
        let mut list = self.session.past.list.lock().unwrap();
        for past in list.iter_mut().filter(|it| it.id.as_str() == "ses_now") {
            past.is_this = true;
        }
    }

    pub(crate) fn end(&self) {
        self.state.set_session_handle(None);
    }

    /// The session is left, and opened again in the same process.
    pub(crate) fn reopened(&self) -> SessionCtx {
        self.state.set_ending(true);
        let state = SessionState::new();
        state.set_session_handle(Some(self.session.clone()));
        state.ctx(&SessionId::from("ses_now"), self.home.path(), crate::ID)
    }

    pub(crate) fn handle(&self) -> Arc<dyn SessionHandle> {
        self.session.clone()
    }

    /// Have a session `id` that was last used `ago` seconds ago and holds `parts`.
    pub(crate) fn had(&self, id: &str, ago: i64, parts: Vec<PastPart>) -> PastSession {
        let dir = self.home.path().join("sessions").join(id);
        std::fs::create_dir_all(dir).expect("a folder");
        let used = Timestamp::from_second(now() - ago).expect("a time");
        let title = Some(format!("Work on {id}"));
        let session = PastSession::new(SessionId::from(id), title, used.to_string())
            .with_model(Some(ModelRef::new("anthropic", "big")));
        let mut list = self.session.past.list.lock().unwrap();
        list.retain(|it| it.id != session.id);
        list.push(session.clone());
        list.sort_by(|one, other| other.updated_at.cmp(&one.updated_at));
        let until = parts.last().map_or(0, |part| part.seq);
        let text = PastText::new(parts, until);
        let mut texts = self.session.past.texts.lock().unwrap();
        texts.insert(id.to_owned(), text);
        session
    }

    /// Have the model give `answer` to one request, which costs 400 millionths.
    pub(crate) fn says(&self, answer: &Value) {
        self.answers(OwnReply::new(answer.to_string(), ReplyEnd::Complete));
    }

    pub(crate) fn answers(&self, reply: OwnReply) {
        let reply = reply.with_cost_micros(Some(400));
        let mut answers = self.session.reader.answers.lock().unwrap();
        answers.push_back(Ok(reply));
    }

    pub(crate) fn asked(&self) -> Vec<OwnRequest> {
        self.session.reader.asked.lock().unwrap().clone()
    }

    pub(crate) fn edits(&self) -> Vec<MemoryEdit> {
        self.notes.edits.lock().unwrap().clone()
    }

    pub(crate) fn note(&self, name: &str, about: &str, by: MemoryBy) {
        let note = KeptMemory::new(name, about, by, "digest");
        self.notes.there.lock().unwrap().notes.push(note);
    }

    pub(crate) async fn round(&self) -> Option<String> {
        self.reflection.round(self.session.as_ref()).await
    }
}

/// What the owner typed by hand.
pub(crate) fn typed(seq: u64, text: &str) -> PastPart {
    let words = PastWords::new(text, std::iter::once(0..text.len()).collect());
    PastPart::new(seq, PastWhat::Owner(words))
}

pub(crate) fn pasted(seq: u64, text: &str) -> PastPart {
    PastPart::new(seq, PastWhat::Owner(PastWords::new(text, Vec::new())))
}

pub(crate) fn ran(seq: u64, line: &str, passed: bool) -> PastPart {
    let command = PastCommand::new(line, Some(passed));
    PastPart::new(seq, PastWhat::Command(command))
}

pub(crate) fn replied(seq: u64, text: &str) -> PastPart {
    PastPart::new(seq, PastWhat::Model(text.to_owned()))
}

/// The model gave an agent something to do, which took `requests`.
pub(crate) fn told(seq: u64, task: &str, requests: u64) -> PastPart {
    let task = PastTask::new(task).with_requests(requests);
    PastPart::new(seq, PastWhat::Agent(task))
}

/// What the owner does on pages, in order.
pub(crate) enum Does {
    Act(&'static str, &'static str),
    /// Choose by the place.
    Picks(usize),
    Types(&'static str),
    Back,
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
    pub(crate) shown: Arc<Shown>,
    /// What was set, and what was unset with no value.
    pub(crate) set: Arc<Set>,
    pub(crate) picks: Mutex<Option<ModelPick>>,
    pub(crate) went: Mutex<Vec<String>>,
    /// Whether it can show no page.
    pub(crate) plain: bool,
    /// The session that is there whatever it is told to go to. Without one it goes to none.
    pub(crate) opens: Option<&'static str>,
}

impl Screen {
    pub(crate) fn doing(does: impl IntoIterator<Item = Does>) -> Self {
        let screen = Self::default();
        *screen.shown.does.lock().unwrap() = does.into_iter().collect();
        screen
    }

    pub(crate) fn told(&self) -> Vec<String> {
        self.shown.told.lock().unwrap().clone()
    }

    /// The last page that was shown.
    pub(crate) fn page(&self) -> String {
        drawn(self.shown.pages.lock().unwrap().last().expect("a page"))
    }
}

/// `parts` as text, a line for each.
pub(crate) fn lines(parts: Vec<PagePart>) -> Vec<String> {
    let line = |part| match part {
        PagePart::Text { text, .. } | PagePart::Note { text } => text,
        PagePart::Heading { text, .. } => format!("# {text}"),
        PagePart::Field { name, value, .. } => format!("{name}: {value}"),
        PagePart::Spans { spans } => spans.into_iter().map(|span| span.text).collect(),
        PagePart::Diff { diff, .. } => {
            let FileDiff::Hunks { hunks } = diff else {
                panic!("it has lines");
            };
            let lines = hunks.into_iter().flat_map(|hunk| hunk.lines);
            let lines = lines.map(|line| match line.side {
                LineSide::Before => format!("-{}", line.text),
                LineSide::After => format!("+{}", line.text),
                _ => format!(" {}", line.text),
            });
            lines.collect::<Vec<_>>().join("\n")
        }
        other => panic!("{other:?}"),
    };
    parts.into_iter().map(line).collect()
}

/// The rows of a page with their last cell, or what it says without any.
pub(crate) fn drawn(page: &Page) -> String {
    let PageContent::Browser { browser, .. } = &page.content else {
        panic!("only rows are shown");
    };
    if browser.rows.is_empty() {
        return lines(browser.empty.clone()).join("\n");
    }
    let rows = browser.rows.iter().map(|row| match row.cells.last() {
        Some(cell) => format!("- {}: {}", row.text, cell.text),
        None => row.text.clone(),
    });
    rows.collect::<Vec<_>>().join("\n")
}

struct Up(Arc<Shown>);

#[async_trait]
impl OpenPage for Up {
    async fn next(&self) -> Option<PageAct> {
        let does = self.0.does.lock().unwrap().pop_front();
        match does? {
            Does::Act(action, row) => Some(PageAct::new(action, vec![row.to_owned()])),
            Does::Back => None,
            _ => panic!("nothing was asked"),
        }
    }

    async fn ask(&self, question: PageQuestion) -> Option<PageAnswer> {
        self.0.questions.lock().unwrap().push(question);
        let does = self.0.does.lock().unwrap().pop_front();
        match does {
            Some(Does::Picks(at)) => Some(PageAnswer::Chosen(at)),
            Some(Does::Types(text)) => Some(PageAnswer::Typed(text.to_owned())),
            Some(Does::Back) => None,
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

#[derive(Default)]
pub(crate) struct Set {
    pub(crate) keys: Mutex<Vec<(String, Option<String>)>>,
    pub(crate) refuses: AtomicBool,
    pub(crate) rules: Mutex<Vec<StricterRule>>,
    pub(crate) hooks: Mutex<Vec<CommandHook>>,
    /// Where the project is, when that matters.
    pub(crate) root: Mutex<Option<PathBuf>>,
}

impl Set {
    fn file(&self) -> PathBuf {
        let root = self.root.lock().unwrap().clone();
        root.unwrap_or_else(|| "/work/shop".into())
            .join(".servo.json")
    }

    fn put(&self, key: &str, value: Option<&str>) -> Result<ConfigChange> {
        if self.refuses.load(Ordering::SeqCst) {
            return Err(Error::Other("the disk is full".to_owned()));
        }
        let value = value.map(str::to_owned);
        self.keys.lock().unwrap().push((key.to_owned(), value));
        Ok(ConfigChange::new(key, ConfigApply::Reload))
    }
}

#[async_trait]
impl ThemeAdmin for Set {
    async fn themes(&self) -> Result<ThemeList> {
        not_here()
    }

    async fn theme(&self, _: &str) -> Result<Theme> {
        not_here()
    }
}

#[async_trait]
impl ConfigAdmin for Set {
    async fn config_list(&self) -> Result<Vec<ConfigEntry>> {
        Ok(Vec::new())
    }

    async fn config_get(&self, _: &str) -> Result<Option<Value>> {
        Ok(None)
    }

    async fn config_set(&self, key: &str, value: &str) -> Result<ConfigChange> {
        self.put(key, Some(value))
    }

    async fn config_unset(&self, key: &str) -> Result<ConfigChange> {
        self.put(key, None)
    }

    async fn config_set_for_session(
        &self,
        _: &Arc<dyn SessionHandle>,
        key: &str,
        value: &str,
    ) -> Result<ConfigChange> {
        self.put(key, Some(value))
    }

    async fn config_unset_for_session(
        &self,
        _: &Arc<dyn SessionHandle>,
        key: &str,
    ) -> Result<ConfigChange> {
        self.put(key, None)
    }

    async fn draft_project_rule(
        &self,
        _: &Arc<dyn SessionHandle>,
        rule: &StricterRule,
    ) -> Result<Option<ConfigDraft>> {
        let file = self.file();
        let is_there = !self.rules.lock().unwrap().is_empty();
        let draft = ConfigDraft::new(file, None, format!("{}\n", rule.pattern));
        Ok((!is_there).then(|| draft.with_is_first(true)))
    }

    async fn add_project_rule(
        &self,
        _: &Arc<dyn SessionHandle>,
        rule: &StricterRule,
        _: &ConfigDraft,
    ) -> Result<bool> {
        if self.refuses.load(Ordering::SeqCst) {
            return Err(Error::Other("the project changed".to_owned()));
        }
        self.rules.lock().unwrap().push(rule.clone());
        Ok(true)
    }

    async fn draft_project_hook(
        &self,
        _: &Arc<dyn SessionHandle>,
        hook: &CommandHook,
    ) -> Result<Option<ConfigDraft>> {
        let is_there = self.hooks.lock().unwrap().contains(hook);
        let line = format!("{} {} {}\n", hook.event, hook.command, hook.args.join(" "));
        Ok((!is_there).then(|| ConfigDraft::new(self.file(), None, line)))
    }

    async fn add_project_hook(
        &self,
        _: &Arc<dyn SessionHandle>,
        hook: &CommandHook,
        _: &ConfigDraft,
    ) -> Result<bool> {
        self.hooks.lock().unwrap().push(hook.clone());
        Ok(true)
    }

    async fn write_project_part(
        &self,
        _: &Arc<dyn SessionHandle>,
        file: &Path,
        old: Option<&str>,
        new: &str,
    ) -> Result<bool> {
        if self.refuses.load(Ordering::SeqCst) {
            return Err(Error::Other("the project changed".to_owned()));
        }
        assert_eq!(fs::read_to_string(file).ok().as_deref(), old);
        fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
        fs::write(file, new).expect("the file");
        Ok(true)
    }
}

#[async_trait]
impl FrontendServices for Screen {
    fn print(&self, markdown: &str) {
        self.said.lock().unwrap().push(markdown.to_owned());
    }

    fn notice(&self, _: NoticeKind, message: &str) {
        self.print(message);
    }

    async fn ask(&self, _: &str) -> Result<String> {
        not_here()
    }

    async fn pick(&self, _: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
        not_here()
    }

    async fn pick_model(&self, _: ModelOffers) -> Result<Option<ModelPick>> {
        Ok(self.picks.lock().unwrap().take())
    }

    async fn open_page(&self, page: Page) -> Result<Box<dyn OpenPage>> {
        if self.plain {
            return not_here();
        }
        self.shown.pages.lock().unwrap().push(page);
        Ok(Box::new(Up(Arc::clone(&self.shown))))
    }

    fn config(&self) -> Option<Arc<dyn ConfigAdmin>> {
        Some(self.set.clone())
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        unreachable!("nothing asks for the sessions")
    }

    async fn switch_to(&self, to: SwitchTo) -> Result<Switched> {
        self.went.lock().unwrap().push(format!("{to:?}"));
        self.opens
            .map_or_else(not_here, |id| Ok(Switched::new(id.into())))
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        Vec::new()
    }

    fn quit(&self) {}
}

/// What `change` comes to, which has nothing to wait for.
pub(crate) fn at_once<T>(change: impl Future<Output = T>) -> T {
    let mut task = std::task::Context::from_waker(std::task::Waker::noop());
    match std::pin::pin!(change).poll(&mut task) {
        std::task::Poll::Ready(done) => done,
        std::task::Poll::Pending => panic!("it waits for something"),
    }
}

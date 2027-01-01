//! A session to run workflows in, whose agents answer from a script and whose commands
//! are real.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::{AgentWorktree, SessionId};
use servo_agent_plugin_sdk::{
    AgentInfo, AgentOutcome, AgentSent, AgentState, Assignment, Attachment, CallId,
    CancellationToken, ChildHandle, ChildSpec, Command as _, CommandIo, Completion, Completions,
    ConfigApplied, Error, EventStream, ExitStatus, HostedJob, HostedWork, Input, Invocation,
    JobNews, JobPost, JobSpent, JobStop, LineOutcome, LineRan, ModelInfo, NetworkPolicy, OwnTurn,
    PluginLine, QuestionReply, QuestionRequest, ReloadReport, Result, SandboxPosture,
    SessionDriver, SessionOps, SessionRef, SessionSnapshot, SharedWorktree, Spawned, SpendLimits,
    StartRequest, StepAgent, TurnId, TurnOutcome, WorkflowHost, WorkflowState, WorkflowSupport,
    WorktreeLeft,
};
use tokio::io::AsyncReadExt as _;
use tokio::sync::Notify;

use crate::command::WorkflowCommand;
use crate::folder::Shelves;
use crate::start::Workflows;

mod desk;
pub(crate) use desk::Desk;

/// An answer that the owner has not given yet.
pub(crate) const LATER: &str = "(later)";

/// What an agent does with its task.
pub(crate) enum Reply {
    /// It hands back results, and ends.
    Gives(&'static str),
    /// It says this, and ends.
    Says(&'static str),
    Fails(&'static str),
    /// It works until it is stopped.
    Works,
}

type Script = Box<dyn Fn(&str, &ChildSpec) -> Reply + Send + Sync>;

pub(crate) struct Stage {
    pub(crate) root: tempfile::TempDir,
    pub(crate) workflows: Arc<Workflows>,
    script: Script,
    me: Weak<Self>,
    pub(crate) heard: Arc<Heard>,
    hosted: Mutex<Option<Arc<dyn HostedWork>>>,
    pub(crate) agents: Mutex<Vec<Arc<Agent>>>,
    pub(crate) asked: Mutex<Vec<StartRequest>>,
    pub(crate) says_no: std::sync::atomic::AtomicBool,
    pub(crate) read_only: std::sync::atomic::AtomicBool,
    pub(crate) trusted: Arc<Mutex<Vec<String>>>,
    pub(crate) assignment: Mutex<Option<Assignment>>,
    /// What the owner says to each question. Without one nobody is there.
    pub(crate) answers: Mutex<VecDeque<&'static str>>,
    pub(crate) questions: Mutex<Vec<QuestionRequest>>,
    pub(crate) turns: Mutex<Vec<OwnTurn>>,
    pub(crate) sandbox: Arc<Sandbox>,
    /// What each worktree was made for.
    pub(crate) trees: Mutex<Vec<String>>,
}

/// The sandbox of the machine, and what the session has taken in of it.
#[derive(Default)]
pub(crate) struct Sandbox {
    pub(crate) is_missing: AtomicBool,
    /// Whether the config has it on.
    pub(crate) is_set: AtomicBool,
    /// Whether the session runs without it.
    pub(crate) is_off: AtomicBool,
    /// Whether a turn runs, after which a config applies.
    pub(crate) is_busy: AtomicBool,
}

/// Everything that the session was told.
#[derive(Default)]
pub(crate) struct Heard {
    pub(crate) news: Mutex<Vec<JobNews>>,
    pub(crate) notes: Mutex<Vec<String>>,
    pub(crate) log: Mutex<Vec<(String, serde_json::Value)>>,
    pub(crate) state: Mutex<Option<WorkflowState>>,
    pub(crate) spent: Mutex<JobSpent>,
    /// What the job may use, and what it had used before this process.
    pub(crate) limits: Mutex<SpendLimits>,
    pub(crate) before: Mutex<JobSpent>,
    changed: Notify,
}

impl JobPost for Heard {
    fn id(&self) -> String {
        "7".to_owned()
    }

    fn spent(&self) -> JobSpent {
        self.spent.lock().expect("a lock").clone()
    }

    fn limit(&self, limits: SpendLimits) {
        *self.limits.lock().expect("a lock") = limits;
    }

    fn stands(&self, state: WorkflowState, _note: Option<String>) {
        *self.state.lock().expect("a lock") = Some(state);
        self.changed.notify_waiters();
    }

    fn tell(&self, news: JobNews, state: WorkflowState, note: Option<String>) {
        self.news.lock().expect("a lock").push(news);
        self.stands(state, note);
    }

    fn note(&self, line: &str) {
        self.notes.lock().expect("a lock").push(line.to_owned());
    }

    fn log(&self, kind: &str, data: serde_json::Value) {
        self.log
            .lock()
            .expect("a lock")
            .push((kind.to_owned(), data));
    }
}

/// What was trusted, the sandbox, and the definition `judge`, which is no part of a workflow.
struct Host(Arc<Mutex<Vec<String>>>, Arc<Sandbox>, PathBuf);

#[async_trait]
impl WorkflowHost for Host {
    async fn agent(&self, step: &StepAgent) -> Result<ChildSpec> {
        match step.definition.as_deref() {
            Some("nobody") => Err(Error::Invalid("no agent is called nobody".to_owned())),
            _ => Ok(ChildSpec::new("").with_read_only(step.read_only)),
        }
    }

    fn files(&self, step: &StepAgent) -> Vec<PathBuf> {
        let judge = step.definition.iter().filter(|name| *name == "judge");
        judge.map(|_| self.2.clone()).collect()
    }

    fn at_once(&self) -> usize {
        4
    }

    fn is_trusted(&self, name: &str) -> bool {
        self.0.lock().expect("a lock").iter().any(|it| it == name)
    }

    fn trust(&self, name: &str) -> Result<()> {
        self.0.lock().expect("a lock").push(name.to_owned());
        Ok(())
    }

    fn sandbox(&self) -> Option<&str> {
        (!self.1.is_missing.load(Relaxed)).then_some("test")
    }

    fn turn_sandbox_on(&self) -> Result<()> {
        self.1.is_set.store(true, Relaxed);
        Ok(())
    }
}

impl Stage {
    /// A project with the workflow `name`, whose steps do what `script` says.
    pub(crate) fn new(
        name: &str,
        text: &str,
        script: impl Fn(&str, &ChildSpec) -> Reply + Send + Sync + 'static,
    ) -> Arc<Self> {
        let root = tempfile::tempdir().expect("a folder");
        let at = fs_root(&root);
        let folder = at.join("project/.servo/workflows").join(name);
        std::fs::create_dir_all(&folder).expect("a folder");
        std::fs::create_dir_all(at.join("session/tmp")).expect("a folder");
        std::fs::write(folder.join("WORKFLOW.md"), text).expect("a file");
        let trusted = Arc::new(Mutex::new(vec![name.to_owned()]));
        let sandbox = Arc::<Sandbox>::default();
        let host = Host(
            Arc::clone(&trusted),
            Arc::clone(&sandbox),
            at.join("home/agents/judge.md"),
        );
        let host = WorkflowSupport::new(Arc::new(host));
        let shelves = Shelves {
            project: Some(at.join("project")),
            home: Some(at.join("home")),
            untrusted: None,
        };
        Arc::new_cyclic(|me| Self {
            root,
            workflows: Arc::new(Workflows::new(shelves, Some(host))),
            script: Box::new(script),
            me: me.clone(),
            heard: Arc::default(),
            hosted: Mutex::default(),
            agents: Mutex::default(),
            asked: Mutex::default(),
            says_no: std::sync::atomic::AtomicBool::new(false),
            read_only: std::sync::atomic::AtomicBool::new(false),
            trusted,
            assignment: Mutex::default(),
            answers: Mutex::default(),
            questions: Mutex::default(),
            turns: Mutex::default(),
            sandbox,
            trees: Mutex::default(),
        })
    }

    pub(crate) fn path(&self, at: &str) -> PathBuf {
        fs_root(&self.root).join(at)
    }

    /// Run `workflow` with these words, as the model does: its exit code and what it printed.
    pub(crate) async fn workflow(&self, words: &[&str]) -> (i32, String) {
        self.line(words, None).await
    }

    pub(crate) async fn line(&self, words: &[&str], stdin: Option<&str>) -> (i32, String) {
        let argv = words.iter().map(|word| (*word).to_owned()).collect();
        let me: Arc<dyn SessionOps> = self.me.upgrade().expect("it is there");
        let mut invocation = Invocation::new(argv, self.path("project")).with_session(me);
        invocation
            .env
            .insert("SERVO_BASH".to_owned(), "1".to_owned());
        invocation.stdin = stdin.map(|text| text.as_bytes().to_vec());
        let (io, mut out) = tokio::io::duplex(1 << 20);
        let (_, writes) = tokio::io::split(io);
        let shared = Arc::new(tokio::sync::Mutex::new(writes));
        let command = WorkflowCommand::new(Arc::clone(&self.workflows));
        let io = CommandIo::new(Both(Arc::clone(&shared)), Both(Arc::clone(&shared)));
        let code = command.invoke(invocation, io).await.expect("it answers");
        drop(shared);
        let mut said = String::new();
        out.read_to_string(&mut said).await.expect("text");
        (code, said)
    }

    /// Wait until the job stands like this.
    pub(crate) async fn stands(&self, wanted: WorkflowState) {
        let wait = async {
            loop {
                let changed = self.heard.changed.notified();
                futures::pin_mut!(changed);
                changed.as_mut().enable();
                if *self.heard.state.lock().expect("a lock") == Some(wanted) {
                    return;
                }
                changed.await;
            }
        };
        let waited = tokio::time::timeout(Duration::from_secs(20), wait).await;
        let state = *self.heard.state.lock().expect("a lock");
        assert!(waited.is_ok(), "it is {state:?} and not {wanted:?}");
    }

    /// Wait until the session was told this many times.
    pub(crate) async fn told(&self, count: usize) {
        let wait = async {
            while self.news().len() < count {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let waited = tokio::time::timeout(Duration::from_secs(20), wait).await;
        assert!(waited.is_ok(), "{} of {count}", self.news().len());
    }

    /// Close the session, and open it again as another process does.
    pub(crate) async fn reopen(&self) {
        let work = self.hosted.lock().expect("a lock").take();
        work.expect("a run").stop(JobStop::Exiting).await;
    }

    /// The tasks that agents were started with, by step.
    pub(crate) fn tasks(&self) -> Vec<(String, String)> {
        let agents = self.agents.lock().expect("a lock");
        let tasks = agents.iter().map(|agent| {
            let step = agent.spec.step.clone().unwrap_or_default();
            (step, agent.spec.task.clone())
        });
        tasks.collect()
    }

    pub(crate) fn news(&self) -> Vec<JobNews> {
        self.heard.news.lock().expect("a lock").clone()
    }

    pub(crate) fn logged(&self) -> Vec<String> {
        let log = self.heard.log.lock().expect("a lock");
        log.iter().map(|(kind, _)| kind.clone()).collect()
    }
}

fn fs_root(root: &tempfile::TempDir) -> PathBuf {
    std::fs::canonicalize(root.path()).expect("a folder")
}

/// One place for both outputs of a command.
struct Both<W>(Arc<tokio::sync::Mutex<W>>);

impl<W: tokio::io::AsyncWrite + Unpin> tokio::io::AsyncWrite for Both<W> {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        text: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        let mut to = self.0.try_lock().expect("one writer at a time");
        std::pin::Pin::new(&mut *to).poll_write(cx, text)
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

pub(crate) struct Agent {
    pub(crate) spec: ChildSpec,
    info: Mutex<AgentInfo>,
    /// Who hears of its end now.
    assignment: Mutex<Option<Assignment>>,
    /// What it was sent.
    pub(crate) told: Mutex<Vec<String>>,
    /// The files that went with its task.
    pub(crate) attached: Mutex<Vec<Attachment>>,
    stage: Weak<Stage>,
}

impl Agent {
    async fn end(&self, state: AgentState, reason: Option<&str>, answer: Option<&str>) {
        let info = {
            let mut info = self.info.lock().expect("a lock");
            if !info.state.is_live() {
                return;
            }
            info.state = state;
            info.reason = reason.map(str::to_owned);
            info.clone()
        };
        let outcome = AgentOutcome::new(info, answer.map(str::to_owned));
        let assignment = self.assignment.lock().expect("a lock").clone();
        if let Some(assignment) = assignment {
            assignment.ended(outcome).await;
        }
    }

    pub(crate) async fn answer(&self, reply: Reply) {
        match reply {
            Reply::Gives(words) => {
                let words: Vec<String> = words.lines().map(str::to_owned).collect();
                let assignment = self.assignment.lock().expect("a lock").clone();
                let stage = self.stage.upgrade().expect("it is there");
                let call = Invocation::new(Vec::new(), stage.path("project")).with_session(stage);
                let refused = assignment
                    .expect("a step")
                    .hand_back(&words, &call)
                    .await
                    .err();
                let said = refused.map(|refused| refused.problems.join("\n"));
                let said = said.unwrap_or_else(|| "done".to_owned());
                self.end(AgentState::Finished, None, Some(&said)).await;
            }
            Reply::Says(text) => self.end(AgentState::Finished, None, Some(text)).await,
            Reply::Fails(why) => self.end(AgentState::Failed, Some(why), None).await,
            Reply::Works => {}
        }
    }
}

#[async_trait]
impl ChildHandle for Agent {
    async fn info(&self) -> AgentInfo {
        self.info.lock().expect("a lock").clone()
    }

    async fn send(&self, message: &str) -> Result<AgentSent> {
        let mut spec = self.spec.clone();
        message.clone_into(&mut spec.task);
        self.info.lock().expect("a lock").state = AgentState::Running;
        self.told.lock().expect("a lock").push(message.to_owned());
        let stage = self.stage.upgrade().expect("it is there");
        let reply = (stage.script)(&spec.step.clone().unwrap_or_default(), &spec);
        let agents = stage.agents.lock().expect("a lock").clone();
        let me = agents
            .into_iter()
            .find(|it| std::ptr::eq(&raw const **it, self));
        let me = me.expect("one of its agents");
        tokio::spawn(async move { me.answer(reply).await });
        Ok(AgentSent::Continued)
    }

    async fn assign(&self, assignment: Assignment, _job: Option<String>) -> Result<()> {
        *self.assignment.lock().expect("a lock") = Some(assignment);
        Ok(())
    }

    async fn stop(&self) -> Result<AgentInfo> {
        self.end(AgentState::Stopped, None, None).await;
        Ok(self.info().await)
    }

    async fn wait(&self) -> Result<AgentOutcome> {
        Err(Error::Invalid("nobody waits here".to_owned()))
    }

    async fn events(&self) -> Result<Vec<servo_agent_plugin_sdk::Event>> {
        Ok(Vec::new())
    }

    async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
        Ok(Box::pin(futures::stream::empty()))
    }
}

impl SessionRef for Stage {
    fn id(&self) -> SessionId {
        SessionId::new("stage")
    }

    fn depth(&self) -> u8 {
        0
    }

    fn cwd(&self) -> Option<PathBuf> {
        Some(self.path("project"))
    }

    fn dir(&self) -> Option<PathBuf> {
        Some(self.path("session"))
    }

    fn plugin_dir(&self, plugin: &str) -> Option<PathBuf> {
        Some(self.path("session").join(plugin))
    }

    fn read_denied(&self) -> Option<Vec<PathBuf>> {
        // As the program does: the folder of the session is among those of all sessions.
        Some(vec![self.path("project/secret"), self.path("session")])
    }

    fn sandbox(&self) -> Option<SandboxPosture> {
        let posture = SandboxPosture::new(
            "test".to_owned(),
            true,
            true,
            String::new(),
            None,
            Vec::new(),
            Vec::new(),
            NetworkPolicy::default(),
            None,
            false,
            0,
        );
        Some(posture.with_keeps_read_only(!self.sandbox.is_off.load(Relaxed)))
    }

    fn assignment(&self) -> Option<Assignment> {
        self.assignment.lock().expect("a lock").clone()
    }

    fn hosted_work(&self, _plugin: &str) -> Option<Arc<dyn HostedWork>> {
        self.hosted.lock().expect("a lock").clone()
    }
}

#[async_trait]
impl SessionOps for Stage {
    fn read_only(&self) -> bool {
        self.read_only.load(std::sync::atomic::Ordering::Relaxed)
    }

    async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
        Err(Error::Invalid("it starts no children".to_owned()))
    }

    async fn start_child(&self, spec: ChildSpec) -> Result<Arc<dyn ChildHandle>> {
        let step = spec.step.clone().unwrap_or_default();
        let reply = (self.script)(&step, &spec);
        let agent = {
            let mut agents = self.agents.lock().expect("a lock");
            let id = (agents.len() + 1).to_string();
            let label = spec.label.clone().unwrap_or_default();
            let session = SessionId::new(format!("agent-{id}"));
            let info = AgentInfo::new(id, label, spec.task.clone(), AgentState::Running)
                .with_session_id(Some(session));
            let assignment = spec.assignment.as_ref();
            let attached = assignment.map_or_else(Vec::new, |it| it.attachments());
            let agent = Arc::new(Agent {
                attached: Mutex::new(attached),
                assignment: Mutex::new(spec.assignment.clone()),
                spec,
                info: Mutex::new(info),
                told: Mutex::default(),
                stage: self.me.clone(),
            });
            agents.push(Arc::clone(&agent));
            agent
        };
        let works = Arc::clone(&agent);
        tokio::spawn(async move { works.answer(reply).await });
        Ok(agent)
    }

    async fn agent(&self, id: &str) -> Result<Option<Arc<dyn ChildHandle>>> {
        let agents = self.agents.lock().expect("a lock");
        let at = id.parse::<usize>().ok().and_then(|id| id.checked_sub(1));
        let agent = at.and_then(|at| agents.get(at)).cloned();
        Ok(agent.map(|agent| agent as Arc<dyn ChildHandle>))
    }

    async fn host_job(&self, job: HostedJob) -> Result<Arc<dyn JobPost>> {
        *self.hosted.lock().expect("a lock") = Some(job.work);
        *self.heard.state.lock().expect("a lock") = None;
        *self.heard.limits.lock().expect("a lock") = job.limits;
        *self.heard.before.lock().expect("a lock") = job.before;
        Ok(Arc::clone(&self.heard) as Arc<dyn JobPost>)
    }

    /// A folder with the files of the project, which stands for a worktree.
    async fn start_worktree(&self, label: &str) -> Result<SharedWorktree> {
        let number = {
            let mut labels = self.trees.lock().expect("a lock");
            labels.push(label.to_owned());
            labels.len()
        };
        if label.ends_with("Barred") {
            return Err(Error::Invalid("this is no repository".to_owned()));
        }
        let dir = self.path(&format!("trees/{number}"));
        std::fs::create_dir_all(&dir).expect("a folder");
        for entry in std::fs::read_dir(self.path("project")).expect("a folder") {
            let entry = entry.expect("an entry");
            if entry.path().is_file() {
                std::fs::copy(entry.path(), dir.join(entry.file_name())).expect("a copy");
            }
        }
        let worktree = AgentWorktree::new("project", number.to_string(), "0", None);
        let notes = vec!["submodules are empty".to_owned()];
        Ok(SharedWorktree::new(worktree.with_shared(true), dir, notes))
    }

    /// `done` in it stands for a commit, and `loose` for a file without one.
    async fn end_worktree(&self, worktree: &AgentWorktree) -> WorktreeLeft {
        let dir = self.path(&format!("trees/{}", worktree.branch));
        let has = |name: &str| dir.join(name).exists();
        let loose = has("loose").then(|| "loose".to_owned());
        let left = WorktreeLeft::new(
            vec!["Its worktree stays.".to_owned()],
            has("done"),
            loose.into_iter().collect(),
        );
        if left.uncommitted.is_empty() {
            let _ = std::fs::remove_dir_all(dir);
        }
        left
    }

    async fn run_line(&self, line: PluginLine, cancel: &CancellationToken) -> Result<LineOutcome> {
        let input = line.own.join(".stdin");
        std::fs::write(&input, line.input.as_deref().unwrap_or_default()).expect("a file");
        let child = tokio::process::Command::new("bash")
            .arg("-c")
            .arg(&line.line)
            .current_dir(line.dir.clone().unwrap_or_else(|| self.path("project")))
            .env("TMPDIR", &line.own)
            .envs(line.env.iter().cloned())
            .stdin(std::fs::File::open(&input).expect("a file"))
            .kill_on_drop(true)
            .output();
        let output = tokio::select! {
            () = cancel.cancelled() => return Ok(LineOutcome::Cancelled),
            output = child => output.expect("bash runs"),
        };
        let status = ExitStatus::new(output.status.code(), None);
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        if let Some(tap) = &line.tap {
            tap(&text(&output.stdout));
        }
        let mut stdout = text(&output.stdout);
        if let Some(file) = &line.file {
            std::fs::write(&file.path, &output.stdout).expect("a new file");
            stdout.clear();
        }
        Ok(LineOutcome::Ran(LineRan::new(
            status,
            stdout,
            text(&output.stderr),
        )))
    }

    async fn allow_start(
        &self,
        request: StartRequest,
        _call: Option<&CallId>,
        _cancel: &CancellationToken,
    ) -> Result<()> {
        self.asked.lock().expect("a lock").push(request);
        match self.says_no.load(std::sync::atomic::Ordering::Relaxed) {
            true => Err(Error::Invalid("the owner said no".to_owned())),
            false => Ok(()),
        }
    }

    async fn ask_owner(&self, question: QuestionRequest) -> Result<Option<QuestionReply>> {
        let question = question.validate()?;
        let answer = self.answers.lock().expect("a lock").pop_front();
        self.questions.lock().expect("a lock").push(question);
        if answer == Some(LATER) {
            return std::future::pending().await;
        }
        Ok(answer.map(|answer| match answer {
            "" => QuestionReply::Declined,
            answer => {
                // What is behind a colon was typed beside the choice.
                let (choice, comment) = match answer.split_once(": ") {
                    Some((choice, comment)) => (choice, Some(comment.to_owned())),
                    None => (answer, None),
                };
                QuestionReply::AnsweredChoices {
                    choices: vec![choice.to_owned()],
                    context: comment,
                }
            }
        }))
    }

    async fn start_turn(&self, turn: OwnTurn) -> Result<TurnId> {
        self.turns.lock().expect("a lock").push(turn);
        Ok(TurnId::from("turn".to_owned()))
    }

    fn apply_config_later(&self) -> Result<()> {
        let is_set = self.sandbox.is_set.load(Relaxed);
        self.sandbox.is_off.store(!is_set, Relaxed);
        Ok(())
    }

    fn log_event(&self, _plugin: &str, kind: &str, data: serde_json::Value) -> Result<()> {
        self.heard.log(kind, data);
        Ok(())
    }

    fn leave_note(&self, line: &str) -> Result<()> {
        self.heard.note(line);
        Ok(())
    }

    /// The files of the project that begin like this, in one folder.
    async fn complete(&self, typed: &str) -> Result<Completions> {
        let entries = std::fs::read_dir(self.path("project")).expect("a folder");
        let names = entries.map(|entry| {
            let entry = entry.expect("an entry");
            let end = if entry.path().is_dir() { "/" } else { "" };
            format!("{}{end}", entry.file_name().display())
        });
        let mut names: Vec<_> = names.filter(|name| name.starts_with(typed)).collect();
        names.sort();
        let rows = names.into_iter().map(|name| Completion::new(name, ""));
        Ok(Completions::new(rows.collect()))
    }
}

#[async_trait]
impl SessionDriver for Stage {
    async fn ask(&self, _task: &str) -> Result<String> {
        Err(Error::Invalid("nobody answers here".to_owned()))
    }

    async fn send(&self, _input: Input) -> Result<TurnId> {
        Err(Error::Invalid("nobody listens here".to_owned()))
    }

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        Err(Error::Invalid("it has no log".to_owned()))
    }

    async fn interrupt(&self) -> Result<()> {
        Ok(())
    }

    async fn apply_config(&self) -> Result<ConfigApplied> {
        if self.sandbox.is_busy.load(Relaxed) {
            return Ok(ConfigApplied::AfterTurn);
        }
        self.apply_config_later()?;
        let hash = servo_agent_plugin_sdk::Sha256Hex::new("0");
        let blob = servo_agent_plugin_sdk::BlobRef::new("0");
        Ok(ConfigApplied::Now(ReloadReport::new(hash, blob)))
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        Err(Error::Invalid("it takes no turns".to_owned()))
    }

    async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
        Err(Error::Invalid("it has no model".to_owned()))
    }

    async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
        Ok(Box::pin(futures::stream::empty()))
    }
}

pub(crate) fn write(at: &Path, text: &str) {
    std::fs::create_dir_all(at.parent().expect("a folder")).expect("a folder");
    std::fs::write(at, text).expect("a file");
}

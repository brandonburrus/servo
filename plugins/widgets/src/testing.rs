//! A host that starts programs without a sandbox, a session that writes down what is said, an
//! owner who answers, and widgets written in `sh`.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use servo_agent_plugin_sdk::host::SessionState;
use servo_agent_plugin_sdk::{
    ChildSpec, Error, EventStream, Executor, ExecutorInfo, FrontendServices, Input, ModelInfo,
    NoticeKind, OpenPage, Page, PageAct, PageAnswer, PageContent, PageQuestion, PickItem,
    ProcessExecutor, QuestionReply, QuestionRequest, Result, SessionCtx, SessionDriver,
    SessionHandle, SessionId, SessionOps, SessionRef, SessionSnapshot, Sessions, SpawnSpec,
    Spawned, Stdin, SwitchTo, Switched, TurnId, TurnOutcome, Warning, WidgetChild, WidgetCosts,
    WidgetHost, WidgetRun,
};

use crate::folder::Folder;
use crate::hub::Hub;
use crate::store::Store;

/// The least that a `widget.json` can have.
pub(crate) const BARE: &str = r#"{"about":"The time","run":["sh","main.sh"],"line":"top"}"#;

/// Put a widget at `at`.
pub(crate) fn folder(at: &Path, manifest: &str, program: &str) {
    fs::create_dir_all(at).unwrap();
    fs::write(at.join("widget.json"), manifest).unwrap();
    fs::write(at.join("main.py"), program).unwrap();
}

/// A program that runs `does` for each line it gets, with the line in `$line`, its method in
/// `$method`, and its id in `$id`. It answers what `does` leaves.
pub(crate) fn script(does: &str) -> String {
    format!(
        r#"show() {{ printf '{{"method":"show","params":%s}}\n' "$1"; }}
while IFS= read -r line; do
  id=$(printf %s "$line" | sed -n 's/^{{"id":\([0-9]*\),.*/\1/p')
  method=$(printf %s "$line" | sed -n 's/.*"method":"\([a-z._]*\)".*/\1/p')
{does}
  if [ -n "$id" ]; then printf '{{"id":%s,"result":{{}}}}\n' "$id"; fi
  if [ "$method" = shutdown ]; then exit 0; fi
done
"#
    )
}

/// A widget with `more` in its `widget.json` whose program does `does`.
pub(crate) fn widget(more: &str, does: &str) -> Folder {
    let temp = tempfile::tempdir().unwrap();
    let at = temp.path().join("w");
    fs::create_dir(&at).unwrap();
    let manifest = format!(r#"{{"about":"The time","run":["sh","main.sh"]{more}}}"#);
    fs::write(at.join("widget.json"), manifest).unwrap();
    fs::write(at.join("main.sh"), script(does)).unwrap();
    Folder::read(&at).unwrap()
}

pub(crate) struct Host {
    home: PathBuf,
    pub(crate) started: Mutex<Vec<WidgetRun>>,
    pub(crate) memory: AtomicUsize,
    /// Why nothing would hold a widget.
    pub(crate) open: Mutex<Option<String>>,
}

#[async_trait]
impl WidgetHost for Host {
    fn servo_home(&self) -> Result<PathBuf> {
        Ok(self.home.clone())
    }

    async fn holds(&self) -> Result<()> {
        match &*self.open.lock().unwrap() {
            Some(why) => Err(Error::Other(why.clone())),
            None => Ok(()),
        }
    }

    async fn start(&self, run: WidgetRun) -> Result<WidgetChild> {
        self.started.lock().unwrap().push(run.clone());
        let info = ExecutorInfo::new(true, "test");
        let executor: Arc<dyn Executor> = Arc::new(ProcessExecutor::new("test", info));
        let path = std::env::var("PATH").unwrap_or_default();
        let spec = SpawnSpec::new(run.program, &run.files)
            .with_args(run.args)
            .with_env(vec![("PATH".to_owned(), path)])
            .with_stdin(Stdin::Piped)
            .with_errors_apart(true);
        Ok(WidgetChild::new(executor.spawn(spec)?, executor))
    }

    async fn costs(&self) -> Result<WidgetCosts> {
        Ok(WidgetCosts::new(Some(1.5), Some(9.2), None))
    }

    async fn memory(&self, pids: &[u32]) -> Vec<(u32, u64)> {
        let bytes = self.memory.load(Ordering::SeqCst) as u64;
        pids.iter().map(|pid| (*pid, bytes)).collect()
    }
}

/// What the owner does with a question.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Owner {
    Chooses(&'static str),
    Declines,
}

#[derive(Default)]
pub(crate) struct Session {
    pub(crate) questions: Mutex<Vec<QuestionRequest>>,
    pub(crate) answers: Mutex<VecDeque<Owner>>,
    pub(crate) warned: Mutex<Vec<Warning>>,
    pub(crate) denied: Mutex<Vec<PathBuf>>,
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

    fn model(&self) -> String {
        "openai/m".to_owned()
    }

    fn read_denied(&self) -> Option<Vec<PathBuf>> {
        Some(self.denied.lock().unwrap().clone())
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

    async fn ask_owner(&self, question: QuestionRequest) -> Result<Option<QuestionReply>> {
        let question = question.validate()?;
        let answer = self.answers.lock().unwrap().pop_front();
        let reply = match answer.expect("nobody expected a question") {
            Owner::Declines => QuestionReply::Declined,
            Owner::Chooses(choice) => {
                assert!(
                    question.choices.iter().any(|it| it == choice),
                    "{question:?}"
                );
                QuestionReply::AnsweredChoices {
                    choices: vec![choice.to_owned()],
                    context: None,
                }
            }
        };
        self.questions.lock().unwrap().push(question);
        Ok(Some(reply))
    }

    async fn log_warning(&self, code: &str, warning: &Warning) -> Result<()> {
        assert_eq!(code, crate::ID);
        self.warned.lock().unwrap().push(warning.clone());
        Ok(())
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
}

pub(crate) fn redact(text: &str) -> String {
    text.replace("sk-secret", "[redacted]")
}

pub(crate) struct World {
    pub(crate) temp: tempfile::TempDir,
    pub(crate) session: Arc<Session>,
    pub(crate) host: Arc<Host>,
    pub(crate) hub: Arc<Hub>,
    pub(crate) noticed: Arc<Mutex<Vec<String>>>,
}

impl World {
    pub(crate) fn new() -> Self {
        Self::at(0)
    }

    pub(crate) fn at(depth: u8) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let project = root.join("project");
        fs::create_dir_all(&project).unwrap();
        let home = root.join("home");
        let dir = home.join("sessions/ses_1");
        fs::create_dir_all(dir.join("tmp")).unwrap();
        let state = SessionState::new();
        state.set_session_dir(Some(dir.clone()));
        state.set_redactor(Some(Arc::new(redact)));
        let noticed = Arc::new(Mutex::new(Vec::new()));
        let told = Arc::clone(&noticed);
        state.set_noticer(Arc::new(move |_, text| {
            told.lock().unwrap().push(text.to_owned());
        }));
        let session = Arc::new(Session {
            depth,
            dir,
            cwd: project.clone(),
            denied: Mutex::new(vec![home.join("sessions")]),
            ..Session::default()
        });
        state.set_session_handle(Some(session.clone()));
        let ctx = state.ctx(&SessionId::from("ses_1"), &project, crate::ID);
        let _ = session.ctx.set(ctx);
        let host = Arc::new(Host {
            home,
            started: Mutex::default(),
            memory: AtomicUsize::new(0),
            open: Mutex::default(),
        });
        Self {
            temp,
            session,
            hub: Arc::new(Hub::new(host.clone())),
            host,
            noticed,
        }
    }

    pub(crate) fn ctx(&self) -> SessionCtx {
        self.session.plugin_ctx(crate::ID).unwrap()
    }

    pub(crate) fn handle(&self) -> Arc<dyn SessionHandle> {
        self.session.clone()
    }

    pub(crate) fn store(&self) -> Store {
        self.hub.store().unwrap()
    }

    pub(crate) fn project(&self) -> PathBuf {
        self.session.cwd.clone()
    }

    /// The folder for temporary files that the session's commands have.
    pub(crate) fn scratch(&self) -> PathBuf {
        self.session.dir.join("tmp")
    }

    pub(crate) fn owner(&self, does: impl IntoIterator<Item = Owner>) {
        self.session.answers.lock().unwrap().extend(does);
    }
}

/// Wait until `done`, looking at it often.
pub(crate) async fn until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..1_000 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("not in 10 seconds: {what}");
}

/// What the owner does on pages, in order.
#[derive(Clone, Debug)]
pub(crate) enum Does {
    Act(&'static str, &'static str),
    Chooses(usize),
    GoesBack,
    /// Look until the page says this.
    WaitsFor(&'static str),
}

#[derive(Default)]
pub(crate) struct Seen {
    pub(crate) pages: Mutex<Vec<String>>,
    pub(crate) questions: Mutex<Vec<PageQuestion>>,
    pub(crate) told: Mutex<Vec<String>>,
    does: Mutex<VecDeque<Does>>,
}

#[derive(Default)]
pub(crate) struct Screen {
    pub(crate) said: Mutex<Vec<String>>,
    pub(crate) sent: Mutex<Vec<(String, String)>>,
    pub(crate) pasted: Mutex<Vec<String>>,
    pub(crate) seen: Arc<Seen>,
    pub(crate) done: AtomicBool,
    /// Whether it can show no page.
    pub(crate) plain: bool,
}

impl Screen {
    pub(crate) fn doing(does: impl IntoIterator<Item = Does>) -> Self {
        let screen = Self::default();
        *screen.seen.does.lock().unwrap() = does.into_iter().collect();
        screen
    }

    pub(crate) fn all(&self) -> String {
        self.said.lock().unwrap().join("\n")
    }

    pub(crate) fn page(&self) -> String {
        self.seen.pages.lock().unwrap().last().cloned().unwrap()
    }
}

/// A page as text: its title, and each row with what is behind it.
pub(crate) fn drawn(page: &Page) -> String {
    let PageContent::Browser { browser, sheets } = &page.content else {
        panic!("only rows are shown");
    };
    let mut text = page.title.clone();
    for fact in &browser.facts {
        text.push_str(&format!(" | {}", fact.text));
    }
    if browser.rows.is_empty() {
        text.push_str(&format!("\n{:?}", browser.empty));
    }
    for (at, row) in browser.rows.iter().enumerate() {
        let cells: Vec<&str> = row.cells.iter().map(|cell| cell.text.as_str()).collect();
        let keys: Vec<&str> = row.actions.iter().map(|act| act.label.as_str()).collect();
        let line = format!("{} {}  {}", row.mark.text, row.text, cells.join(" "));
        text.push_str(&format!("\n{} [{}]", line.trim(), keys.join(", ")));
        for part in sheets.read(at, servo_agent_plugin_sdk::Sheet::Details) {
            match part {
                servo_agent_plugin_sdk::PagePart::Field { name, value, .. } => {
                    text.push_str(&format!("\n  {name}: {value}"));
                }
                servo_agent_plugin_sdk::PagePart::Spans { spans } => {
                    let said: String = spans.into_iter().map(|span| span.text).collect();
                    text.push_str(&format!("\n  {said}"));
                }
                other => text.push_str(&format!("\n  {other:?}")),
            }
        }
    }
    text
}

struct Up(Arc<Seen>);

#[async_trait]
impl OpenPage for Up {
    async fn next(&self) -> Option<PageAct> {
        loop {
            let does = self.0.does.lock().unwrap().front().cloned();
            if let Some(Does::WaitsFor(text)) = &does {
                let has = self
                    .0
                    .pages
                    .lock()
                    .unwrap()
                    .last()
                    .is_some_and(|page| page.contains(text));
                if !has {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    continue;
                }
            }
            self.0.does.lock().unwrap().pop_front();
            return match does? {
                Does::Act(action, row) => Some(PageAct::new(action, vec![row.to_owned()])),
                Does::GoesBack => None,
                Does::WaitsFor(_) => continue,
                Does::Chooses(_) => panic!("nothing was asked"),
            };
        }
    }

    async fn ask(&self, question: PageQuestion) -> Option<PageAnswer> {
        self.0.questions.lock().unwrap().push(question);
        match self.0.does.lock().unwrap().pop_front() {
            Some(Does::Chooses(at)) => Some(PageAnswer::Chosen(at)),
            Some(Does::GoesBack) => None,
            other => panic!("it was asked, and not {other:?}"),
        }
    }

    fn show(&self, page: Page) {
        self.0.pages.lock().unwrap().push(drawn(&page));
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
        self.submit_as(text.clone(), text)
    }

    fn submit_as(&self, text: String, line: String) -> Result<()> {
        self.sent.lock().unwrap().push((text, line));
        Ok(())
    }

    fn paste_prompt(&self, text: &str) -> Result<()> {
        self.pasted.lock().unwrap().push(text.to_owned());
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
        let up = Up(Arc::clone(&self.seen));
        up.show(page);
        Ok(Box::new(up))
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        unreachable!("nothing asks for the sessions")
    }

    async fn switch_to(&self, _: SwitchTo) -> Result<Switched> {
        Err(Error::Invalid("this surface opens no session".to_owned()))
    }

    fn slash_docs(&self) -> Vec<servo_agent_plugin_sdk::CommandDoc> {
        Vec::new()
    }

    fn quit(&self) {}
}

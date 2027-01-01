//! What the tests of the hooks and `/undo` stand on: a real checkout in a
//! temporary directory, a session directory beside it, and the handle and
//! surface a session and a frontend would give the plugin.

use servo_agent_plugin_sdk::{SwitchTo, Switched};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use servo_agent_plugin_sdk::host::SessionState;
use servo_agent_plugin_sdk::{
    Activity, BashArgs, BashCall, BashOutput, BrowserRowKind, CallId, ChildSpec, CommandDoc,
    EndReason, Error, EventStream, FrontendServices, HookPoint, ModelInfo, OpenPage, Page, PageAct,
    PageAnswer, PageContent, PageQuestion, PickItem, RegisteredHook, Result, SessionCtx,
    SessionDriver, SessionEndHook, SessionEndInput, SessionId, SessionInfo, SessionOps, SessionRef,
    SessionSnapshot, Sessions, Sha256Hex, Spawned, ToolAfterAnswer, ToolAfterHook, ToolAfterInput,
    ToolBeforeAnswer, ToolBeforeHook, ToolBeforeInput, TurnEndHook, TurnEndInput, TurnId,
    TurnOutcome, TurnReason, TurnStartHook, TurnStartInput, UserMessageAnswer, UserMessageHook,
    UserMessageInput, Warning,
};

use crate::git::testing::repository;
use crate::hooks::{self, Shared};
use crate::settings::{DEFAULT_MAX_FILE_SIZE, ID, Settings};

/// The credential the test host's redactor scrubs.
pub(crate) const SECRET: &str = "sk-live-123";

/// The session a command runs in, as far as `/undo` can tell: where it is and
/// whether it is busy.
pub(crate) struct Handle {
    dir: Option<PathBuf>,
    cwd: Mutex<PathBuf>,
    pub(crate) busy: AtomicBool,
    /// The plugin whose hooks the session has turned off, if any.
    pub(crate) hooks_off: Mutex<Option<String>>,
    /// The events that were logged, each with its kind.
    pub(crate) logged: Mutex<Vec<(String, serde_json::Value)>>,
}

#[async_trait]
impl SessionRef for Handle {
    fn id(&self) -> SessionId {
        SessionId::from("sess_1")
    }

    fn depth(&self) -> u8 {
        0
    }

    fn cwd(&self) -> Option<PathBuf> {
        Some(self.cwd.lock().unwrap().clone())
    }

    fn dir(&self) -> Option<PathBuf> {
        self.dir.clone()
    }

    fn activity(&self) -> Activity {
        Activity::default().with_busy(self.busy.load(Ordering::SeqCst))
    }

    fn hooks_active(&self, plugin: &str) -> bool {
        self.hooks_off.lock().unwrap().as_deref() != Some(plugin)
    }
}

#[async_trait]
impl SessionOps for Handle {
    fn log_event(&self, _: &str, kind: &str, data: serde_json::Value) -> Result<()> {
        self.logged.lock().unwrap().push((kind.to_owned(), data));
        Ok(())
    }

    async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
        Err(Error::Invalid("not here".to_owned()))
    }
}

#[async_trait]
impl SessionDriver for Handle {
    async fn ask(&self, _task: &str) -> Result<String> {
        Err(Error::Invalid("not here".to_owned()))
    }

    async fn send(&self, _input: servo_agent_plugin_sdk::Input) -> Result<TurnId> {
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
        if self.busy.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        Err(Error::Invalid("no turn".to_owned()))
    }

    async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
        Err(Error::Invalid("not here".to_owned()))
    }
}

/// What the person does on a page, in turn.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Does {
    /// Go to the change at this place, the newest first, and look at its files.
    See(usize),
    /// Go to the row at this place, past the headings, and restore.
    Restore(usize),
    /// Close the page.
    Leave,
}

/// What the page is asked, and what the person did.
#[derive(Default)]
struct Board {
    does: Mutex<VecDeque<Does>>,
    /// What each question is answered with, `None` for Esc, which is also the answer once
    /// they run out.
    answers: Mutex<VecDeque<Option<usize>>>,
    /// Every page that was shown, in order.
    shown: Mutex<Vec<Page>>,
    asked: Mutex<Vec<PageQuestion>>,
    told: Mutex<Vec<String>>,
    /// What goes on while the person thinks about a question.
    meanwhile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

/// The terminal under `/undo`: it does on the page what it was told to, and keeps what was
/// said and shown.
pub(crate) struct Surface {
    /// What `print` and `notice` were given, in order.
    pub(crate) said: Mutex<Vec<String>>,
    board: Arc<Board>,
    /// Whether the command said that it did its work.
    pub(crate) done: AtomicBool,
}

impl Surface {
    /// Restores the change at `index` and goes ahead when asked, or closes the page.
    pub(crate) fn choosing(index: Option<usize>) -> Self {
        Self::doing(index.map(Does::Restore), [Some(1)])
    }

    /// Does each of `does` in turn, and answers the questions with `answers`. It closes
    /// what is up once it has done them all.
    pub(crate) fn doing(
        does: impl IntoIterator<Item = Does>,
        answers: impl IntoIterator<Item = Option<usize>>,
    ) -> Self {
        let board = Board {
            does: Mutex::new(does.into_iter().collect()),
            answers: Mutex::new(answers.into_iter().collect()),
            ..Board::default()
        };
        Self {
            said: Mutex::default(),
            board: Arc::new(board),
            done: AtomicBool::new(false),
        }
    }

    /// Have `goes_on` happen while the person thinks about the first question.
    pub(crate) fn meanwhile(self, goes_on: impl FnOnce() + Send + 'static) -> Self {
        *self.board.meanwhile.lock().unwrap() = Some(Box::new(goes_on));
        self
    }

    /// Everything said so far, one string.
    pub(crate) fn text(&self) -> String {
        self.said.lock().unwrap().join("\n")
    }

    /// Everything said on the pages, one string.
    pub(crate) fn told(&self) -> String {
        self.board.told.lock().unwrap().join("\n")
    }

    /// The questions asked.
    pub(crate) fn asked(&self) -> Vec<PageQuestion> {
        self.board.asked.lock().unwrap().clone()
    }

    /// The pages shown, each with its title and the text of its rows.
    pub(crate) fn pages(&self) -> Vec<(String, Vec<String>)> {
        let shown = self.board.shown.lock().unwrap();
        let rows = |page: &Page| match &page.content {
            PageContent::Browser { browser, .. } => {
                browser.rows.iter().map(|row| row.text.clone()).collect()
            }
            _ => Vec::new(),
        };
        let pages = shown.iter().map(|page| (page.title.clone(), rows(page)));
        pages.collect()
    }

    /// What the last page says in place of its rows.
    pub(crate) fn nothing(&self) -> String {
        let shown = self.board.shown.lock().unwrap();
        let Some(PageContent::Browser { browser, .. }) = shown.last().map(|page| &page.content)
        else {
            return String::new();
        };
        format!("{:?}", browser.empty)
    }
}

/// A page that is up.
struct Up {
    board: Arc<Board>,
    page: Mutex<Page>,
}

#[async_trait]
impl OpenPage for Up {
    async fn next(&self) -> Option<PageAct> {
        let does = self.board.does.lock().unwrap().pop_front()?;
        let (action, place) = match does {
            Does::See(place) => ("see", place),
            Does::Restore(place) => ("restore", place),
            Does::Leave => return None,
        };
        let page = self.page.lock().unwrap();
        let PageContent::Browser { browser, .. } = &page.content else {
            return None;
        };
        let mut rows = browser.rows.iter();
        let row = rows
            .by_ref()
            .filter(|row| row.kind == BrowserRowKind::Item)
            .nth(place)?;
        Some(PageAct::new(action, vec![row.id.clone()]))
    }

    async fn ask(&self, question: PageQuestion) -> Option<PageAnswer> {
        self.board.asked.lock().unwrap().push(question);
        if let Some(goes_on) = self.board.meanwhile.lock().unwrap().take() {
            goes_on();
        }
        let answer = self.board.answers.lock().unwrap().pop_front().flatten();
        answer.map(PageAnswer::Chosen)
    }

    fn show(&self, page: Page) {
        self.board.shown.lock().unwrap().push(page.clone());
        *self.page.lock().unwrap() = page;
    }

    fn say(&self, text: &str) {
        self.board.told.lock().unwrap().push(text.to_owned());
    }
}

#[async_trait]
impl FrontendServices for Surface {
    fn print(&self, markdown: &str) {
        self.said.lock().unwrap().push(markdown.to_owned());
    }

    fn done(&self) {
        self.done.store(true, Ordering::SeqCst);
    }

    async fn ask(&self, _: &str) -> Result<String> {
        Ok(String::new())
    }

    async fn pick(&self, _: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
        unreachable!("/undo shows a page")
    }

    async fn open_page(&self, page: Page) -> Result<Box<dyn OpenPage>> {
        self.board.shown.lock().unwrap().push(page.clone());
        Ok(Box::new(Up {
            board: self.board.clone(),
            page: Mutex::new(page),
        }))
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        unreachable!("/undo never asks for the sessions")
    }

    async fn switch_to(&self, _: SwitchTo) -> Result<Switched> {
        Err(Error::Invalid("this surface opens no session".to_owned()))
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        Vec::new()
    }

    fn quit(&self) {}
}

/// How the session around the plugin is shaped.
#[derive(Clone, Copy)]
pub(crate) struct Shape {
    /// Whether the working directory is a git checkout.
    pub(crate) checkout: bool,
    /// Whether the hooks are given a handle on their session, which a top-level
    /// session has and a child does not.
    pub(crate) handle: bool,
    /// Whether the host knows the session's directory.
    pub(crate) dir: bool,
    pub(crate) max_history: usize,
    pub(crate) max_file_size: u64,
    pub(crate) exclude: &'static [&'static str],
}

impl Default for Shape {
    fn default() -> Self {
        Self {
            checkout: true,
            handle: true,
            dir: true,
            max_history: 50,
            max_file_size: DEFAULT_MAX_FILE_SIZE,
            exclude: &[],
        }
    }
}

/// A session over a real checkout, driven by calling its hooks the way the loop
/// does.
pub(crate) struct Project {
    _temp: tempfile::TempDir,
    pub(crate) root: PathBuf,
    pub(crate) session_dir: PathBuf,
    pub(crate) handle: Arc<Handle>,
    pub(crate) warnings: Arc<Mutex<Vec<Warning>>>,
    state: SessionState,
    hooks: Vec<RegisteredHook>,
    pub(crate) calls: Mutex<u32>,
}

impl Project {
    pub(crate) fn new() -> Self {
        Self::shaped(Shape::default())
    }

    pub(crate) fn shaped(shape: Shape) -> Self {
        let temp = tempfile::tempdir().expect("temp");
        let base = std::fs::canonicalize(temp.path()).expect("canonical");
        let root = base.join("proj");
        if shape.checkout {
            repository(&root, false);
        } else {
            std::fs::create_dir_all(&root).expect("root");
            std::fs::write(root.join("README"), "hello\n").expect("file");
        }
        let session_dir = base.join("session");
        std::fs::create_dir_all(&session_dir).expect("session dir");
        let handle = Arc::new(Handle {
            dir: shape.dir.then(|| session_dir.clone()),
            cwd: Mutex::new(root.clone()),
            busy: AtomicBool::new(false),
            hooks_off: Mutex::new(None),
            logged: Mutex::default(),
        });
        let state = SessionState::new();
        if shape.dir {
            state.set_session_dir(Some(session_dir.clone()));
        }
        if shape.handle {
            state.set_session_handle(Some(handle.clone()));
        }
        // What the host's secrets plugin does to text it records: here, one key.
        state.set_redactor(Some(Arc::new(|text: &str| {
            text.replace(SECRET, "[redacted]")
        })));
        let warnings = Arc::new(Mutex::new(Vec::new()));
        let heard = warnings.clone();
        state.set_warner(Arc::new(move |plugin: &str, warning: Warning| {
            heard.lock().unwrap().push(Warning::new(
                format!("{plugin}: {}", warning.message),
                warning.hint,
            ));
        }));
        let shared = Arc::new(Shared::new(Settings {
            max_history: shape.max_history,
            max_file_size: shape.max_file_size,
            exclude: shape.exclude.iter().map(|&p| p.to_owned()).collect(),
        }));
        let hooks = hooks::all(&shared);
        Self {
            _temp: temp,
            root,
            session_dir,
            handle,
            warnings,
            state,
            hooks,
            calls: Mutex::new(0),
        }
    }

    /// Where the plugin keeps this session's state.
    pub(crate) fn plugin_dir(&self) -> PathBuf {
        self.session_dir.join("plugins").join(ID)
    }

    pub(crate) fn ctx(&self) -> SessionCtx {
        self.state.ctx(&SessionId::from("sess_1"), &self.root, ID)
    }

    /// The session moves into `sub`, a directory under the checkout, as one does
    /// after a `cd` the surface follows or a resume from a nested directory.
    pub(crate) fn enter(&self, sub: &str) {
        let dir = self.root.join(sub);
        std::fs::create_dir_all(&dir).expect("a subdirectory");
        *self.handle.cwd.lock().unwrap() = dir;
    }

    /// The plugin is registered again with `settings`, as a `/reload` does: new
    /// hooks, over the session state the old ones left.
    pub(crate) fn reload(&mut self, settings: Settings) {
        self.hooks = hooks::all(&Arc::new(Shared::new(settings)));
    }

    /// A call the turn was interrupted in: the hooks before it, and `change` as
    /// whatever it did before it stopped, but no hook after it.
    pub(crate) async fn interrupted_call(&self, description: &str, change: impl FnOnce(&Project)) {
        let ctx = self.ctx();
        let mut call = BashCall::new(
            BashArgs::new("x".to_owned(), description.to_owned(), None, None),
            CallId::from("interrupted"),
        );
        for hook in self.at(HookPoint::ToolBefore) {
            let Some(hook) = hook.tool_before_hook() else {
                continue;
            };
            let answer =
                ToolBeforeHook::call(hook.as_ref(), ToolBeforeInput::new(call.clone()), &ctx)
                    .await
                    .expect("hook");
            if let ToolBeforeAnswer::Continue { patch: Some(patch) }
            | ToolBeforeAnswer::Deny {
                patch: Some(patch), ..
            } = answer
            {
                call.args = patch.args;
            }
        }
        change(self);
    }

    /// The host answers `room` from here on when the plugin asks what it may store.
    pub(crate) fn rooms(
        &self,
        room: impl Fn() -> servo_agent_plugin_sdk::StorageRoom + Send + Sync + 'static,
    ) {
        self.state.set_storage(Arc::new(move |plugin| {
            assert_eq!(plugin, ID);
            room()
        }));
    }

    /// Write a file under the checkout.
    pub(crate) fn write(&self, file: &str, text: &str) {
        let path = self.root.join(file);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("dirs");
        std::fs::write(path, text).expect("write");
    }

    pub(crate) fn read(&self, file: &str) -> Option<String> {
        std::fs::read_to_string(self.root.join(file)).ok()
    }

    /// Every hook of `point`, in the order the loop would call them.
    fn at(&self, point: HookPoint) -> Vec<RegisteredHook> {
        let mut found: Vec<_> = self
            .hooks
            .iter()
            .filter(|hook| hook.point() == point)
            .cloned()
            .collect();
        found.sort_by_key(servo_agent_plugin_sdk::RegisteredHook::phase);
        found
    }

    /// Start a turn the way the loop does, and return what the model is sent for
    /// `opening`.
    pub(crate) async fn turn(&self, opening: &str) -> String {
        self.turn_of("turn_1", opening).await
    }

    /// [`turn`](Self::turn) for the turn `id`.
    pub(crate) async fn turn_of(&self, id: &str, opening: &str) -> String {
        let ctx = self.ctx();
        let id = TurnId::from(id);
        // The message comes first, and the turn starts once the hooks let it.
        let said = self.say(opening).await;
        for hook in self.at(HookPoint::TurnStart) {
            let Some(hook) = hook.turn_start_hook() else {
                continue;
            };
            let _ = TurnStartHook::call(
                hook.as_ref(),
                TurnStartInput::new(id.clone(), Vec::new()),
                &ctx,
            )
            .await
            .expect("hook");
        }
        said
    }

    /// Wait until the files are kept as they were when the turn started, or the last call
    /// ended.
    pub(crate) async fn settled(&self) {
        hooks::started(&self.ctx()).await;
    }

    /// End the turn the way the loop does, and wait until its end is kept.
    pub(crate) async fn end_turn(&self) {
        let ctx = self.ctx();
        for hook in self.at(HookPoint::TurnEnd) {
            let Some(hook) = hook.turn_end_hook() else {
                continue;
            };
            let ended = TurnEndInput::new(TurnId::from("turn_1"), TurnReason::Completed);
            TurnEndHook::call(hook.as_ref(), ended, &ctx)
                .await
                .expect("hook");
        }
        self.settled().await;
    }

    /// A user message the loop commits: the opening one, or one steered in.
    pub(crate) async fn say(&self, text: &str) -> String {
        self.say_from(None, text).await
    }

    /// [`say`](Self::say) for text that came `from` somewhere else.
    pub(crate) async fn say_from(&self, from: Option<&str>, text: &str) -> String {
        let ctx = self.ctx();
        let mut input = text.to_owned();
        let mut notes = Vec::new();
        for hook in self.at(HookPoint::UserMessage) {
            let Some(hook) = hook.user_message_hook() else {
                continue;
            };
            let said = UserMessageInput::new(input.clone()).with_from(from.map(str::to_owned));
            let answer = UserMessageHook::call(hook.as_ref(), said, &ctx)
                .await
                .expect("hook");
            if let UserMessageAnswer::Continue { patch: Some(patch) }
            | UserMessageAnswer::Stop {
                patch: Some(patch), ..
            } = answer
            {
                patch.was_told();
                input = patch.input;
                notes.extend(patch.note);
            }
        }
        notes.insert(0, input);
        notes.join("\n\n")
    }

    /// The hooks before a call, and nothing after them.
    pub(crate) async fn before(&self, description: &str) {
        self.interrupted_call(description, |_| {}).await;
    }

    /// One bash call: the hooks before it, `change` as the command's effect on
    /// the checkout, and the hooks after it. Returns the call's id.
    pub(crate) async fn call(
        &self,
        description: &str,
        command: &str,
        change: impl FnOnce(&Project),
    ) -> String {
        let ctx = self.ctx();
        let id = {
            let mut calls = self.calls.lock().unwrap();
            *calls += 1;
            format!("call_{calls}")
        };
        let mut call = BashCall::new(
            BashArgs::new(command.to_owned(), description.to_owned(), None, None),
            CallId::from(id.as_str()),
        );
        for hook in self.at(HookPoint::ToolBefore) {
            let Some(hook) = hook.tool_before_hook() else {
                continue;
            };
            let answer =
                ToolBeforeHook::call(hook.as_ref(), ToolBeforeInput::new(call.clone()), &ctx)
                    .await
                    .expect("hook");
            if let ToolBeforeAnswer::Continue { patch: Some(patch) }
            | ToolBeforeAnswer::Deny {
                patch: Some(patch), ..
            } = answer
            {
                call.args = patch.args;
            }
        }
        change(self);
        let mut output = BashOutput::new(
            CallId::from(id.as_str()),
            Some(0),
            None,
            false,
            false,
            1,
            String::new(),
            false,
            None,
            0,
            0,
            false,
        );
        for hook in self.at(HookPoint::ToolAfter) {
            let Some(hook) = hook.tool_after_hook() else {
                continue;
            };
            let answer =
                ToolAfterHook::call(hook.as_ref(), ToolAfterInput::new(output.clone()), &ctx)
                    .await
                    .expect("hook");
            if let ToolAfterAnswer::Continue { patch: Some(patch) } = answer {
                output.set_text(patch.text);
            }
        }
        self.settled().await;
        id
    }

    /// End the session.
    pub(crate) async fn end(&self) {
        let ctx = self.ctx();
        let info = SessionInfo::new(
            SessionId::from("sess_1"),
            self.root.display().to_string(),
            "test".to_owned(),
            "test".to_owned(),
            "chat_completions".to_owned(),
            "none".to_owned(),
            "0.0.0".to_owned(),
            Sha256Hex::new("0"),
            None,
        );
        for hook in self.at(HookPoint::SessionEnd) {
            let Some(hook) = hook.session_end_hook() else {
                continue;
            };
            let answer = SessionEndHook::call(
                hook.as_ref(),
                SessionEndInput::new(info.clone(), EndReason::Completed),
                &ctx,
            )
            .await
            .expect("hook");
            let _ = answer;
        }
    }

    /// The shadow repository, opened the way the plugin opens it.
    pub(crate) fn shadow(&self) -> crate::shadow::Shadow {
        crate::shadow::Shadow::open(&self.plugin_dir(), &self.root, None)
            .expect("opens")
            .expect("a checkout")
    }

    /// The restore points kept so far, newest first.
    pub(crate) fn rows(&self) -> Vec<crate::shadow::Row> {
        self.shadow().rows().expect("rows")
    }

    pub(crate) fn warnings(&self) -> Vec<Warning> {
        self.warnings.lock().unwrap().clone()
    }
}

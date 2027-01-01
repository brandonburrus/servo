use async_trait::async_trait;
use servo_agent_plugin_sdk::HookPoint;
use servo_agent_plugin_sdk::{
    ConfigAdmin, ConfigApply, ConfigChange, ConfigEntry, HookOutcome, SessionControl,
    SessionDriver, SessionOps, SessionRef, Sessions, Theme, ThemeAdmin, ThemeList, WorktreeAdmin,
};
use servo_agent_plugin_sdk::{
    Page, PageAct, PageContent, Sheet, SwitchTo, Switched, TurnReason, TurnRecord,
};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use servo_agent_plugin_sdk::{
    ChildSpec, CommandDoc, EndReason, EventStream, Listing, ModelInfo, Opened, ResumeOpts,
    SessionId, SessionMeta, SessionSnapshot, SessionStatus, Spawned, TurnId, TurnOutcome, Warning,
    WorktreeChoice, WorktreeRemoved,
};

use super::*;
use crate::git::testing::{commit, repository, run};
use servo_agent_plugin_sdk::CreateOpts;

/// A session that answers for its id and directory, is busy when told to
/// be, and answers hook firings with the outcome it was given.
pub(super) struct Session {
    id: SessionId,
    cwd: Option<PathBuf>,
    busy: bool,
    hook: HookOutcome,
    fired: Arc<Mutex<Vec<HookPayload>>>,
    /// A file a hook of this session writes when it fires.
    writes: Option<PathBuf>,
    /// Whether a turn is running once a hook has fired, as when a background
    /// job wakes the session while the person decides.
    wakes: bool,
    /// How the last turn in its log ended.
    ended: Option<TurnReason>,
}

impl Session {
    pub(super) fn at(id: &str, cwd: &Path) -> Arc<dyn SessionHandle> {
        Arc::new(Self {
            id: SessionId::new(id),
            cwd: Some(cwd.to_path_buf()),
            busy: false,
            hook: HookOutcome::Continue,
            fired: Arc::new(Mutex::new(Vec::new())),
            writes: None,
            wakes: false,
            ended: None,
        })
    }

    pub(super) fn hooking(id: &str, cwd: &Path, outcome: HookOutcome) -> Arc<Self> {
        Arc::new(Self {
            id: SessionId::new(id),
            cwd: Some(cwd.to_path_buf()),
            busy: false,
            hook: outcome,
            fired: Arc::new(Mutex::new(Vec::new())),
            writes: None,
            wakes: false,
            ended: None,
        })
    }

    fn fired(&self) -> Vec<HookPayload> {
        self.fired.lock().unwrap().clone()
    }
}

#[async_trait]
impl SessionRef for Session {
    fn id(&self) -> SessionId {
        self.id.clone()
    }
    fn depth(&self) -> u8 {
        0
    }
    fn cwd(&self) -> Option<PathBuf> {
        self.cwd.clone()
    }
}

#[async_trait]
impl SessionOps for Session {
    async fn fire_hook(&self, payload: HookPayload) -> HookOutcome {
        self.fired.lock().unwrap().push(payload);
        if let Some(path) = &self.writes {
            fs::write(path, "written by a hook").expect("a hook's file");
        }
        self.hook.clone()
    }
    async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
        Err(Error::Invalid("not here".to_owned()))
    }
}

#[async_trait]
impl SessionDriver for Session {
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
        let mut snapshot = SessionSnapshot::default();
        if let Some(reason) = self.ended {
            let turn = TurnRecord::new(TurnId::from("t1".to_owned()), Some(reason));
            snapshot.turns.push(turn);
        }
        Ok(snapshot)
    }
    async fn interrupt(&self) -> Result<()> {
        Ok(())
    }
    async fn wait_idle(&self) -> Result<TurnOutcome> {
        if self.busy || (self.wakes && !self.fired.lock().unwrap().is_empty()) {
            std::future::pending::<()>().await;
        }
        Err(Error::Invalid("no turn".to_owned()))
    }
    async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
        Err(Error::Invalid("not here".to_owned()))
    }
}

/// A manager over real git: it creates and removes worktrees under `root`,
/// lists the sessions it was told about, and names the holders it was given.
pub(super) struct Manager {
    root: PathBuf,
    pub(super) created: Mutex<Vec<CreateOpts>>,
    sessions: Vec<(String, PathBuf)>,
    /// The same for sessions of runs that are not saved.
    unsaved: Vec<(String, PathBuf)>,
    held: HashMap<String, u32>,
    /// The sessions that run a turn.
    at_work: Vec<String>,
    /// What the sessions with one are called.
    titles: HashMap<String, String>,
    pub(super) removed: Mutex<Vec<PathBuf>>,
    pub(super) forced: Mutex<Vec<bool>>,
    /// The order sessions were opened and closed and worktrees removed in.
    steps: Mutex<Vec<String>>,
    cannot_open: bool,
    cannot_close: bool,
    /// Each user config key written through a session, and its value.
    pub(super) written: Mutex<Vec<(String, String)>>,
    pub(super) cannot_write: bool,
}

impl Manager {
    pub(super) fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            created: Mutex::new(Vec::new()),
            sessions: Vec::new(),
            unsaved: Vec::new(),
            held: HashMap::new(),
            at_work: Vec::new(),
            titles: HashMap::new(),
            removed: Mutex::new(Vec::new()),
            forced: Mutex::new(Vec::new()),
            steps: Mutex::new(Vec::new()),
            cannot_open: false,
            cannot_close: false,
            written: Mutex::new(Vec::new()),
            cannot_write: false,
        }
    }

    fn step(&self, step: impl Into<String>) {
        self.steps.lock().unwrap().push(step.into());
    }

    pub(super) fn holding(mut self, id: &str, cwd: &Path, pid: u32) -> Self {
        self.sessions.push((id.to_owned(), cwd.to_path_buf()));
        self.held.insert(id.to_owned(), pid);
        self
    }

    fn at_work(mut self, id: &str) -> Self {
        self.at_work.push(id.to_owned());
        self
    }

    pub(super) fn called(mut self, id: &str, title: &str) -> Self {
        self.titles.insert(id.to_owned(), title.to_owned());
        self
    }

    pub(super) fn holding_unsaved(mut self, id: &str, cwd: &Path, pid: u32) -> Self {
        self.unsaved.push((id.to_owned(), cwd.to_path_buf()));
        self.held.insert(id.to_owned(), pid);
        self
    }
}

fn meta(id: &str, cwd: &Path) -> SessionMeta {
    SessionMeta::new(
        SessionId::new(id),
        cwd.display().to_string(),
        None,
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        None,
        0,
        None,
        SessionStatus::Idle,
        String::new(),
    )
}

#[async_trait]
impl Sessions for Manager {
    async fn create(&self, opts: CreateOpts) -> Result<Opened> {
        if self.cannot_open {
            return Err(Error::Invalid("no room for a session".to_owned()));
        }
        self.step("open");
        self.created.lock().unwrap().push(opts.clone());
        let cwd = opts.cwd.clone().expect("a directory");
        let cwd = match &opts.worktree {
            WorktreeChoice::New(name) => {
                git::add(&cwd, &self.root, name.as_deref(), "agents")
                    .map_err(|refusal| Error::Invalid(refusal.problem))?
                    .path
            }
            _ => cwd,
        };
        Ok(Opened::new(Session::at("new", &cwd))
            .with_warnings(vec![Warning::new("heads up", "try again")]))
    }
    async fn resume(&self, _opts: ResumeOpts) -> Result<Opened> {
        Err(Error::Invalid("not here".to_owned()))
    }
    async fn list(&self, filter: ListFilter) -> Result<Listing> {
        let listed = |sessions: &[(String, PathBuf)]| {
            sessions
                .iter()
                .filter(|(_, cwd)| filter.cwd.as_deref().is_none_or(|dir| *cwd == dir))
                .map(|(id, cwd)| {
                    let mut meta = meta(id, cwd);
                    meta.title = self.titles.get(id).cloned();
                    meta
                })
                .collect()
        };
        Ok(Listing::default()
            .with_entries(listed(&self.sessions))
            .with_unsaved(listed(&self.unsaved)))
    }
    async fn close(&self, session: Arc<dyn SessionHandle>, reason: EndReason) -> Result<()> {
        self.step(format!("close {} {}", session.id(), reason.as_str()));
        if self.cannot_close {
            return Err(Error::Other("a background job did not stop".to_owned()));
        }
        Ok(())
    }
    async fn fork(
        &self,
        _opts: servo_agent_plugin_sdk::ForkOpts,
    ) -> Result<servo_agent_plugin_sdk::Forked> {
        Err(Error::Invalid("this manager cannot fork".to_owned()))
    }
}

#[async_trait]
impl SessionControl for Manager {
    async fn hold_turns(&self, id: &SessionId) -> Result<Option<TurnHold>> {
        let idle = !self.at_work.iter().any(|at_work| at_work == id.as_str());
        Ok(idle.then(|| Box::new(()) as TurnHold))
    }

    async fn holder(&self, id: &SessionId) -> Result<Option<u32>> {
        Ok(self.held.get(id.as_str()).copied())
    }
}

#[async_trait]
impl WorktreeAdmin for Manager {
    async fn remove_worktree(&self, path: &Path, force: bool) -> Result<WorktreeRemoved> {
        self.step("remove");
        self.removed.lock().unwrap().push(path.to_path_buf());
        self.forced.lock().unwrap().push(force);
        let checkout = Checkout::detect(path).expect("a worktree");
        let main = checkout.main().expect("a main checkout");
        let branch = checkout.branch().map(str::to_owned);
        git::remove(&main, path, force).map_err(|refusal| Error::Invalid(refusal.problem))?;
        let kept_because = match &branch {
            Some(branch) => git::delete_branch(&main, branch)
                .map_err(|refusal| Error::Invalid(refusal.problem))?,
            None => None,
        };
        Ok(WorktreeRemoved::new(path.to_path_buf())
            .with_branch_deleted(branch.is_some() && kept_because.is_none())
            .with_branch(branch)
            .with_kept_because(kept_because))
    }
}

#[async_trait]
impl ThemeAdmin for Manager {
    async fn themes(&self) -> Result<ThemeList> {
        Err(Error::Invalid("no themes here".to_owned()))
    }
    async fn theme(&self, name: &str) -> Result<Theme> {
        Err(Error::Invalid(format!("no theme {name} here")))
    }
}

#[async_trait]
impl ConfigAdmin for Manager {
    async fn config_list(&self) -> Result<Vec<ConfigEntry>> {
        Ok(Vec::new())
    }
    async fn config_get(&self, key: &str) -> Result<Option<serde_json::Value>> {
        let written = self.written.lock().unwrap();
        let last = written.iter().rev().find(|(written, _)| written == key);
        Ok(last.map(|(_, value)| serde_json::from_str(value).expect("JSON")))
    }
    async fn config_set(&self, key: &str, _value: &str) -> Result<ConfigChange> {
        Err(Error::Invalid(format!("{key} was written for no session")))
    }
    async fn config_unset(&self, key: &str) -> Result<ConfigChange> {
        Err(Error::Invalid(format!("{key} was unset for no session")))
    }
    async fn config_set_for_session(
        &self,
        _session: &Arc<dyn SessionHandle>,
        key: &str,
        value: &str,
    ) -> Result<ConfigChange> {
        if self.cannot_write {
            return Err(Error::Invalid("the config is read only".to_owned()));
        }
        let mut written = self.written.lock().unwrap();
        written.push((key.to_owned(), value.to_owned()));
        Ok(ConfigChange::new(key, ConfigApply::NextSession))
    }
    async fn config_unset_for_session(
        &self,
        _session: &Arc<dyn SessionHandle>,
        key: &str,
    ) -> Result<ConfigChange> {
        Err(Error::Invalid(format!("{key} was not to be unset")))
    }
}

/// Something that happens beside the person.
type Meanwhile = Box<dyn FnOnce() + Send>;

/// A page, and who looks at it.
#[derive(Default)]
pub(super) struct Board {
    /// The action and the text of the row it is done to. The page is closed once they run
    /// out.
    pub(super) does: Mutex<VecDeque<(&'static str, &'static str)>>,
    /// What each question is answered with. It is `None`, which is Esc, once they run out.
    pub(super) answers: Mutex<VecDeque<PageAnswer>>,
    pub(super) shown: Mutex<Vec<Page>>,
    pub(super) asked: Mutex<Vec<PageQuestion>>,
    pub(super) told: Mutex<Vec<String>>,
    /// What goes on while the person thinks about a question.
    pub(super) meanwhile: Mutex<Option<Meanwhile>>,
}

struct Up(Arc<Board>);

#[async_trait]
impl OpenPage for Up {
    async fn next(&self) -> Option<PageAct> {
        let (action, text) = self.0.does.lock().unwrap().pop_front()?;
        let shown = self.0.shown.lock().unwrap();
        let PageContent::Browser { browser, .. } = &shown.last()?.content else {
            return None;
        };
        let row = browser.rows.iter().find(|row| row.text == text);
        let rows = row.map(|row| row.id.clone()).into_iter().collect();
        Some(PageAct::new(action, rows))
    }
    async fn ask(&self, question: PageQuestion) -> Option<PageAnswer> {
        self.0.asked.lock().unwrap().push(question);
        if let Some(goes_on) = self.0.meanwhile.lock().unwrap().take() {
            goes_on();
        }
        self.0.answers.lock().unwrap().pop_front()
    }
    fn show(&self, page: Page) {
        self.0.shown.lock().unwrap().push(page);
    }
    fn say(&self, text: &str) {
        self.0.told.lock().unwrap().push(text.to_owned());
    }
}

/// A surface that keeps what it was told and the lists it was shown, and picks
/// rows from a script. A list the script has no row for is dismissed.
pub(super) struct Said {
    pub(super) manager: Arc<Manager>,
    printed: Mutex<Vec<String>>,
    picks: Mutex<VecDeque<usize>>,
    picked: Mutex<Vec<(String, Vec<PickItem>)>>,
    pub(super) switched: Mutex<Vec<SessionId>>,
    /// The page that `/worktree` has up, and what the person does on it.
    pub(super) board: Arc<Board>,
    paged: Mutex<Vec<String>>,
    /// Whether the command said that it did its work.
    pub(super) done: AtomicBool,
}

impl Said {
    pub(super) fn new(manager: Manager) -> Self {
        Self {
            manager: Arc::new(manager),
            printed: Mutex::new(Vec::new()),
            picks: Mutex::new(VecDeque::new()),
            picked: Mutex::new(Vec::new()),
            switched: Mutex::new(Vec::new()),
            board: Arc::default(),
            paged: Mutex::new(Vec::new()),
            done: AtomicBool::new(false),
        }
    }

    fn picking(self, row: usize) -> Self {
        self.picks.lock().unwrap().push_back(row);
        self
    }

    /// Picks the row that goes ahead, which is never the first.
    fn confirming(self) -> Self {
        self.picking(1)
    }

    fn titles(&self) -> Vec<String> {
        let picked = self.picked.lock().unwrap();
        picked.iter().map(|(title, _)| title.clone()).collect()
    }

    /// Each row of the last list shown, as its label and detail.
    fn rows(&self) -> Vec<(String, String)> {
        let picked = self.picked.lock().unwrap();
        let (_, items) = picked.last().expect("a list was shown");
        items
            .iter()
            .map(|item| (item.label.clone(), item.detail.clone().unwrap_or_default()))
            .collect()
    }

    pub(super) fn text(&self) -> String {
        self.printed.lock().unwrap().join("\n---\n")
    }
}

#[async_trait]
impl FrontendServices for Said {
    fn print(&self, markdown: &str) {
        self.printed.lock().unwrap().push(markdown.to_owned());
    }
    fn done(&self) {
        self.done.store(true, Ordering::SeqCst);
    }
    async fn open_page(&self, page: Page) -> Result<Box<dyn OpenPage>> {
        self.board.shown.lock().unwrap().push(page);
        Ok(Box::new(Up(self.board.clone())))
    }
    async fn page(&self, page: Page) -> Result<()> {
        self.paged.lock().unwrap().push(page.title);
        Ok(())
    }
    async fn ask(&self, _question: &str) -> Result<String> {
        Err(Error::Invalid(
            "nothing here is confirmed by typing an answer".to_owned(),
        ))
    }
    async fn pick(&self, title: &str, items: Vec<PickItem>) -> Result<Option<usize>> {
        let count = items.len();
        self.picked.lock().unwrap().push((title.to_owned(), items));
        let row = self.picks.lock().unwrap().pop_front();
        Ok(row.filter(|index| *index < count))
    }
    fn sessions(&self) -> Arc<dyn Sessions> {
        Arc::clone(&self.manager) as Arc<dyn Sessions>
    }
    fn control(&self) -> Option<Arc<dyn SessionControl>> {
        Some(Arc::clone(&self.manager) as Arc<dyn SessionControl>)
    }
    fn worktrees(&self) -> Option<Arc<dyn WorktreeAdmin>> {
        Some(Arc::clone(&self.manager) as Arc<dyn WorktreeAdmin>)
    }
    fn config(&self) -> Option<Arc<dyn ConfigAdmin>> {
        Some(Arc::clone(&self.manager) as Arc<dyn ConfigAdmin>)
    }
    async fn switch_to(&self, to: SwitchTo) -> Result<Switched> {
        let new = match to {
            SwitchTo::New(new) => new,
            SwitchTo::Stored(stored) => {
                let id = SessionId::new(&stored.id);
                self.switched.lock().unwrap().push(id.clone());
                return Ok(Switched::new(id));
            }
            _ => return Err(Error::Invalid("not here".to_owned())),
        };
        let mut opts = CreateOpts::none();
        opts.cwd = new.cwd;
        opts.worktree = new.worktree;
        let session = self.manager.create(opts).await?.session;
        self.switched.lock().unwrap().push(session.id());
        Ok(Switched::new(session.id()).with_cwd(session.cwd()))
    }
    fn slash_docs(&self) -> Vec<CommandDoc> {
        Vec::new()
    }
    fn quit(&self) {}
}

/// A repository `proj` with one commit, and where worktrees go.
pub(super) fn tree() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let temp = tempfile::tempdir().expect("temp");
    let base = fs::canonicalize(temp.path()).expect("canonical");
    let repo = base.join("proj");
    repository(&repo, false);
    (temp, repo, base.join("trees"))
}

pub(super) fn worktree(root: &Path) -> WorktreeCommand {
    WorktreeCommand {
        root: Some(root.to_path_buf()),
        prefix: "agents".to_owned(),
        home: None,
        cwd: None,
    }
}

#[tokio::test]
async fn worktree_alone_outside_a_repository_says_so() {
    let temp = tempfile::tempdir().unwrap();
    let said = Said::new(Manager::new(temp.path()));
    worktree(temp.path())
        .run("", &said, Session::at("me", temp.path()))
        .await
        .unwrap();
    assert!(
        said.text().contains("is not in a git checkout"),
        "{}",
        said.text()
    );
}

#[tokio::test]
async fn worktree_new_opens_a_session_in_a_named_worktree_and_switches_to_it() {
    let (_temp, repo, root) = tree();
    let said = Said::new(Manager::new(&root));
    worktree(&root)
        .run("new fix", &said, Session::at("me", &repo))
        .await
        .unwrap();
    let created = said.manager.created.lock().unwrap().clone();
    let asked: Vec<_> = created
        .iter()
        .map(|opts| (opts.cwd.clone(), opts.model.clone(), opts.worktree.clone()))
        .collect();
    assert_eq!(
        asked,
        vec![(
            Some(repo.clone()),
            None,
            WorktreeChoice::New(Some("fix".to_owned()))
        )]
    );
    let text = said.text();
    assert!(
        !text.contains("heads up"),
        "the surface says what the session was opened with: {text}"
    );
    assert!(text.contains("proj/agents/fix on agents/fix"), "{text}");
    assert_eq!(*said.switched.lock().unwrap(), vec![SessionId::new("new")]);
}

#[tokio::test]
async fn worktree_new_refuses_a_bad_name_before_building_anything() {
    let (_temp, repo, root) = tree();
    let said = Said::new(Manager::new(&root));
    worktree(&root)
        .run("new Bad/Name", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert!(said.manager.created.lock().unwrap().is_empty());
    assert!(
        said.text().contains("is not a worktree name"),
        "{}",
        said.text()
    );
    assert!(said.text().contains("Hint:"), "{}", said.text());
}

#[tokio::test]
async fn worktree_new_without_a_name_draws_one() {
    let (_temp, repo, root) = tree();
    let said = Said::new(Manager::new(&root));
    worktree(&root)
        .run("new", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert_eq!(
        said.manager.created.lock().unwrap()[0].worktree,
        WorktreeChoice::New(None)
    );
    assert!(said.text().contains("on agents/"), "{}", said.text());
}

#[tokio::test]
async fn worktree_new_blocked_by_a_hook_creates_nothing_and_prints_the_reason() {
    let (_temp, repo, root) = tree();
    let said = Said::new(Manager::new(&root));
    let session = Session::hooking(
        "me",
        &repo,
        HookOutcome::Block {
            reason: "no worktrees today".to_owned(),
        },
    );
    worktree(&root)
        .run("new fix", &said, session.clone())
        .await
        .unwrap();
    assert!(said.manager.created.lock().unwrap().is_empty());
    assert!(said.switched.lock().unwrap().is_empty());
    assert!(
        said.text().contains("no worktrees today"),
        "{}",
        said.text()
    );
    let fired = session.fired();
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].point, HookPoint::WorktreeCreate);
    assert_eq!(fired[0].source.as_deref(), Some("manual"));
    assert_eq!(fired[0].name.as_deref(), Some("fix"));
    assert_eq!(fired[0].cwd, Some(repo.display().to_string()));
    assert_eq!(fired[0].root, Some(root.display().to_string()));
    assert_eq!(fired[0].branch.as_deref(), Some("agents/fix"));
}

#[tokio::test]
async fn worktree_new_fires_the_create_hook_before_creating_and_continues_when_allowed() {
    let (_temp, repo, root) = tree();
    let said = Said::new(Manager::new(&root));
    let session = Session::hooking("me", &repo, HookOutcome::Continue);
    worktree(&root)
        .run("new fix", &said, session.clone())
        .await
        .unwrap();
    let fired = session.fired();
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].point, HookPoint::WorktreeCreate);
    assert_eq!(fired[0].source.as_deref(), Some("manual"));
    assert_eq!(fired[0].name.as_deref(), Some("fix"));
    assert_eq!(fired[0].cwd, Some(repo.display().to_string()));
    assert_eq!(fired[0].root, Some(root.display().to_string()));
    assert_eq!(fired[0].branch.as_deref(), Some("agents/fix"));
    let created = said.manager.created.lock().unwrap().clone();
    let asked: Vec<_> = created
        .iter()
        .map(|opts| (opts.cwd.clone(), opts.worktree.clone()))
        .collect();
    assert_eq!(
        asked,
        vec![(
            Some(repo.clone()),
            WorktreeChoice::New(Some("fix".to_owned()))
        )]
    );
    assert_eq!(*said.switched.lock().unwrap(), vec![SessionId::new("new")]);
}

#[tokio::test]
async fn worktree_new_without_a_name_sends_no_name_or_branch_and_blocks_on_a_deny() {
    let (_temp, repo, root) = tree();
    let said = Said::new(Manager::new(&root));
    let session = Session::hooking(
        "me",
        &repo,
        HookOutcome::Deny {
            reason: "not this either".to_owned(),
        },
    );
    worktree(&root)
        .run("new", &said, session.clone())
        .await
        .unwrap();
    assert!(said.manager.created.lock().unwrap().is_empty());
    assert!(said.text().contains("not this either"), "{}", said.text());
    let fired = session.fired();
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].name, None);
    assert_eq!(fired[0].branch, None);
    assert_eq!(fired[0].source.as_deref(), Some("manual"));
}

#[tokio::test]
async fn worktree_new_refuses_a_bad_name_before_firing_a_hook() {
    let (_temp, repo, root) = tree();
    let said = Said::new(Manager::new(&root));
    let session = Session::hooking("me", &repo, HookOutcome::Continue);
    worktree(&root)
        .run("new Bad/Name", &said, session.clone())
        .await
        .unwrap();
    assert!(session.fired().is_empty());
}

#[tokio::test]
async fn worktree_ls_lists_every_checkout_with_its_holder_and_counts() {
    let (_temp, repo, root) = tree();
    commit(&repo, ".gitignore", "ignored.log\n", "ignore logs");
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    commit(&created.path, "a.txt", "a\n", "ahead");
    fs::write(created.path.join("scratch"), "x").unwrap();
    fs::write(created.path.join("ignored.log"), "noise\n").unwrap();
    let said = Said::new(Manager::new(&root).holding("held", &created.path, 77));
    worktree(&root)
        .run("list", &said, Session::at("me", &repo))
        .await
        .unwrap();
    let text = said.text();
    let rows: Vec<&str> = text.lines().collect();
    assert_eq!(rows.len(), 4, "{text}");
    assert!(
        rows[2].contains("(main)") && rows[2].contains("| no |"),
        "{text}"
    );
    assert!(rows[3].contains("agents/fix"), "{text}");
    assert!(rows[3].contains("| yes |"), "{text}");
    assert!(rows[3].contains("held (process 77)"), "{text}");
    assert!(rows[3].ends_with("| 1 | 1 |"), "{text}");
}

#[tokio::test]
async fn worktree_ls_names_a_live_run_that_is_not_saved_and_no_other() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    let mut manager = Manager::new(&root).holding_unsaved("run", &created.path, 77);
    // One that ended and is about to be deleted: nobody holds it.
    manager
        .unsaved
        .push(("ended".to_owned(), created.path.clone()));
    let said = Said::new(manager);
    let session = Session::at("me", &created.path);
    worktree(&root).run("ls", &said, session).await.unwrap();
    let text = said.text();
    assert!(text.contains("run (process 77)"), "{text}");
    assert!(!text.contains("ended"), "{text}");
}

#[tokio::test]
async fn worktree_ls_outside_a_repository_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let said = Said::new(Manager::new(temp.path()));
    worktree(temp.path())
        .run("ls", &said, Session::at("me", temp.path()))
        .await
        .unwrap();
    assert!(said.text().contains("failed"), "{}", said.text());
}

#[tokio::test]
async fn worktree_remove_takes_a_clean_worktree_and_its_merged_branch_once_confirmed() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    let said = Said::new(Manager::new(&root)).confirming();
    worktree(&root)
        .run("rm fix", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert_eq!(said.titles(), ["Remove worktree agents/fix?"]);
    assert_eq!(
        said.rows(),
        [
            ("Keep".to_owned(), "nothing is removed".to_owned()),
            ("Remove".to_owned(), "deletes the checkout".to_owned()),
        ]
    );
    assert_eq!(
        *said.manager.removed.lock().unwrap(),
        vec![created.path.clone()]
    );
    assert_eq!(*said.manager.forced.lock().unwrap(), [false]);
    assert!(!created.path.exists());
    let text = said.text();
    assert!(text.contains("and deleted branch agents/fix"), "{text}");
}

#[tokio::test]
async fn worktree_remove_names_unmerged_commits_and_keeps_their_branch() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    commit(&created.path, "a.txt", "a\n", "the only change");
    let said = Said::new(Manager::new(&root)).confirming();
    worktree(&root)
        .run("remove fix", &said, Session::at("me", &repo))
        .await
        .unwrap();
    let text = said.text();
    assert!(
        text.contains("Branch agents/fix has 1 commit nothing else reaches, and it is kept"),
        "{text}"
    );
    assert!(text.contains("the only change"), "{text}");
    assert!(text.contains("branch agents/fix is kept"), "{text}");
    assert_eq!(*said.manager.forced.lock().unwrap(), [false]);
    run(&repo, &["rev-parse", "--verify", "agents/fix"]);
}

#[tokio::test]
async fn worktree_remove_blocked_by_a_hook_keeps_the_worktree_and_branch_and_prints_the_reason() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    let said = Said::new(Manager::new(&root)).confirming();
    let session = Session::hooking(
        "me",
        &repo,
        HookOutcome::Block {
            reason: "still need that tree".to_owned(),
        },
    );
    worktree(&root)
        .run("rm fix", &said, session.clone())
        .await
        .unwrap();
    assert_eq!(said.titles().len(), 1, "confirmed first");
    assert!(said.manager.removed.lock().unwrap().is_empty());
    assert!(created.path.exists());
    run(&repo, &["rev-parse", "--verify", "agents/fix"]);
    assert!(
        said.text().contains("still need that tree"),
        "{}",
        said.text()
    );
    let fired = session.fired();
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].point, HookPoint::WorktreeRemove);
    assert_eq!(fired[0].path, Some(created.path.display().to_string()));
    assert_eq!(fired[0].root, Some(root.display().to_string()));
    assert_eq!(fired[0].branch.as_deref(), Some("agents/fix"));
    assert_eq!(fired[0].cwd, Some(repo.display().to_string()));
}

#[tokio::test]
async fn worktree_remove_fires_the_remove_hook_after_confirmation_and_removes_when_allowed() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    let said = Said::new(Manager::new(&root)).confirming();
    let session = Session::hooking("me", &repo, HookOutcome::Continue);
    worktree(&root)
        .run("rm fix", &said, session.clone())
        .await
        .unwrap();
    assert_eq!(said.titles().len(), 1, "confirmed first");
    let fired = session.fired();
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].point, HookPoint::WorktreeRemove);
    assert_eq!(fired[0].path, Some(created.path.display().to_string()));
    assert_eq!(fired[0].root, Some(root.display().to_string()));
    assert_eq!(fired[0].branch.as_deref(), Some("agents/fix"));
    assert_eq!(fired[0].cwd, Some(repo.display().to_string()));
    assert_eq!(
        *said.manager.removed.lock().unwrap(),
        vec![created.path.clone()]
    );
    assert!(!created.path.exists());
}

#[tokio::test]
async fn worktree_remove_sends_no_branch_for_a_detached_worktree() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    run(&created.path, &["switch", "--quiet", "--detach"]);
    let said = Said::new(Manager::new(&root)).confirming();
    let session = Session::hooking("me", &repo, HookOutcome::Continue);
    worktree(&root)
        .run("rm fix", &said, session.clone())
        .await
        .unwrap();
    assert_eq!(said.titles(), ["Remove worktree fix?"]);
    let fired = session.fired();
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].point, HookPoint::WorktreeRemove);
    assert_eq!(fired[0].branch, None);
    assert!(!created.path.exists());
}

#[tokio::test]
async fn worktree_remove_refusals_and_declines_never_fire_a_hook() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    for said in [
        // Kept.
        Said::new(Manager::new(&root)).picking(0),
        // Dismissed.
        Said::new(Manager::new(&root)),
        // Held, so never asked.
        Said::new(Manager::new(&root).holding("other", &created.path, 9)).confirming(),
    ] {
        let session = Session::hooking("me", &repo, HookOutcome::Continue);
        worktree(&root)
            .run("rm fix", &said, session.clone())
            .await
            .unwrap();
        assert!(session.fired().is_empty(), "{}", said.text());
        assert!(said.manager.removed.lock().unwrap().is_empty());
        assert!(created.path.exists());
    }
}

#[tokio::test]
async fn worktree_remove_matches_a_drawn_name_by_its_prefixed_relative_path() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, None, "agents").unwrap();
    let leaf = created
        .path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let said = Said::new(Manager::new(&root)).confirming();
    worktree(&root)
        .run(
            &format!("rm agents/{leaf}"),
            &said,
            Session::at("me", &repo),
        )
        .await
        .unwrap();
    assert_eq!(
        *said.manager.removed.lock().unwrap(),
        vec![created.path.clone()]
    );
    assert!(!created.path.exists());
}

#[tokio::test]
async fn worktree_remove_says_a_detached_worktree_loses_its_commits_before_asking() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    run(&created.path, &["switch", "--quiet", "--detach"]);
    commit(&created.path, "a.txt", "a\n", "lost without a branch");

    let said = Said::new(Manager::new(&root)).picking(0);
    worktree(&root)
        .run("rm fix", &said, Session::at("me", &repo))
        .await
        .unwrap();
    let text = said.text();
    assert!(text.contains("removing it loses 1 commit"), "{text}");
    assert!(text.contains("lost without a branch"), "{text}");
    assert_eq!(said.rows()[1].1, "deletes 1 commit");
    assert!(created.path.exists());

    let said = Said::new(Manager::new(&root)).confirming();
    worktree(&root)
        .run("rm fix", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert!(!created.path.exists());
}

#[tokio::test]
async fn worktree_remove_does_nothing_unless_the_row_that_removes_is_picked() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    for said in [
        Said::new(Manager::new(&root)).picking(0),
        Said::new(Manager::new(&root)),
    ] {
        worktree(&root)
            .run("delete fix", &said, Session::at("me", &repo))
            .await
            .unwrap();
        assert!(created.path.exists());
        assert!(said.manager.removed.lock().unwrap().is_empty());
        assert!(said.text().contains("Nothing was removed"));
    }
}

#[tokio::test]
async fn worktree_remove_names_uncommitted_files_and_forces_once_confirmed() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    fs::write(created.path.join("scratch"), "x").unwrap();

    let said = Said::new(Manager::new(&root)).picking(0);
    worktree(&root)
        .run("rm fix", &said, Session::at("me", &repo))
        .await
        .unwrap();
    let text = said.text();
    assert!(text.contains("not committed"), "{text}");
    assert!(text.contains("?? scratch"), "{text}");
    assert_eq!(said.rows()[1].1, "deletes 1 uncommitted file");
    assert!(created.path.join("scratch").exists());

    let said = Said::new(Manager::new(&root)).confirming();
    worktree(&root)
        .run("rm fix", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert_eq!(*said.manager.forced.lock().unwrap(), [true]);
    assert!(!created.path.exists());
    run(&repo, &["worktree", "list"]);
}

#[tokio::test]
async fn worktree_remove_counts_ignored_files_without_naming_them() {
    let (_temp, repo, root) = tree();
    commit(&repo, ".gitignore", "ignored.log\nbig/\n", "ignore logs");
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    fs::write(created.path.join("ignored.log"), "noise\n").unwrap();
    fs::create_dir_all(created.path.join("big")).unwrap();
    fs::write(created.path.join("big/one"), "x").unwrap();
    fs::write(created.path.join("big/two"), "y").unwrap();
    let said = Said::new(Manager::new(&root)).confirming();
    worktree(&root)
        .run("rm fix", &said, Session::at("me", &repo))
        .await
        .unwrap();
    let text = said.text();
    assert!(text.contains("2 ignored entries"), "{text}");
    assert!(text.contains("git removes with the worktree"), "{text}");
    assert!(!text.contains("ignored.log"), "{text}");
    assert_eq!(*said.manager.forced.lock().unwrap(), [false]);
    assert!(!created.path.exists());
}

#[tokio::test]
async fn worktree_remove_refuses_a_worktree_held_by_a_session_in_a_subdirectory_of_it() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    fs::create_dir_all(created.path.join("src")).unwrap();
    let said = Said::new(Manager::new(&root).holding("other", &created.path.join("src"), 9));
    worktree(&root)
        .run("rm fix", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert!(
        said.text().contains("Session other (process 9) is open"),
        "{}",
        said.text()
    );
    assert!(said.titles().is_empty());
    assert!(created.path.exists());
}

/// The removal would be refused later all the same, but only after this session had
/// been left for one in the main checkout.
#[tokio::test]
async fn worktree_remove_of_this_sessions_own_worktree_stays_while_an_unsaved_run_is_in_it() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    let manager = Manager::new(&root)
        .holding("me", &created.path, 1)
        .holding_unsaved("run", &created.path, 9);
    let said = Said::new(manager).confirming();
    worktree(&root)
        .run("rm fix", &said, Session::at("me", &created.path))
        .await
        .unwrap();
    let text = said.text();
    assert!(text.contains("Session run (process 9) is open"), "{text}");
    assert!(said.titles().is_empty(), "nothing was asked");
    assert!(said.manager.steps.lock().unwrap().is_empty());
    assert!(created.path.exists());
}

#[tokio::test]
async fn worktree_remove_of_this_sessions_own_worktree_leaves_it_for_the_main_checkout_first() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    fs::create_dir_all(created.path.join("src")).unwrap();
    let inside = created.path.join("src");
    let said = Said::new(Manager::new(&root).holding("me", &inside, 1)).confirming();
    worktree(&root)
        .run("rm fix", &said, Session::at("me", &inside))
        .await
        .unwrap();
    assert_eq!(
        said.rows()[1].1,
        "deletes the checkout, then opens a session in the main checkout"
    );
    assert_eq!(
        *said.manager.steps.lock().unwrap(),
        ["open", "close me completed", "remove"]
    );
    let opened = said.manager.created.lock().unwrap();
    assert_eq!(opened[0].cwd.as_deref(), Some(repo.as_path()));
    assert_eq!(said.switched.lock().unwrap().len(), 1);
    assert!(!created.path.exists());
}

#[tokio::test]
async fn worktree_remove_of_this_sessions_own_worktree_changes_nothing_when_it_cannot_leave() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();

    // Kept: the session stays where it is.
    let said = Said::new(Manager::new(&root)).picking(0);
    worktree(&root)
        .run("rm fix", &said, Session::at("me", &created.path))
        .await
        .unwrap();
    assert!(said.manager.steps.lock().unwrap().is_empty());

    // No session can be opened in the main checkout.
    let mut manager = Manager::new(&root);
    manager.cannot_open = true;
    let said = Said::new(manager).confirming();
    let error = worktree(&root)
        .run("rm fix", &said, Session::at("me", &created.path))
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("no room for a session"),
        "{error}"
    );
    assert!(said.manager.steps.lock().unwrap().is_empty());

    // A turn is running, which leaving would interrupt.
    let said = Said::new(Manager::new(&root)).confirming();
    let busy = Arc::new(Session {
        id: SessionId::new("me"),
        cwd: Some(created.path.clone()),
        busy: true,
        hook: HookOutcome::Continue,
        fired: Arc::new(Mutex::new(Vec::new())),
        writes: None,
        wakes: false,
        ended: None,
    });
    worktree(&root).run("rm fix", &said, busy).await.unwrap();
    assert!(said.text().contains("A turn is running"), "{}", said.text());
    assert!(said.titles().is_empty());
    assert!(created.path.exists());
}

/// A session in the worktree it removes, with the fields a test needs.
fn inside(cwd: &Path, set: impl FnOnce(&mut Session)) -> Arc<Session> {
    let mut session = Session {
        id: SessionId::new("me"),
        cwd: Some(cwd.to_path_buf()),
        busy: false,
        hook: HookOutcome::Continue,
        fired: Arc::new(Mutex::new(Vec::new())),
        writes: None,
        wakes: false,
        ended: None,
    };
    set(&mut session);
    Arc::new(session)
}

#[tokio::test]
async fn worktree_remove_keeps_what_was_written_after_the_person_was_shown() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    fs::write(created.path.join("scratch"), "x").unwrap();
    let late = created.path.join("late");
    let said = Said::new(Manager::new(&root)).confirming();
    let session = inside(&repo, |session| session.writes = Some(late.clone()));
    worktree(&root).run("rm fix", &said, session).await.unwrap();
    assert!(
        said.text().contains("changed after you confirmed"),
        "{}",
        said.text()
    );
    assert!(said.manager.removed.lock().unwrap().is_empty());
    assert!(late.exists());
}

#[tokio::test]
async fn worktree_remove_of_this_sessions_own_worktree_stops_for_a_turn_that_started() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    let said = Said::new(Manager::new(&root)).confirming();
    let session = inside(&created.path, |session| session.wakes = true);
    worktree(&root).run("rm fix", &said, session).await.unwrap();
    assert!(said.text().contains("A turn started"), "{}", said.text());
    assert!(said.manager.steps.lock().unwrap().is_empty());
    assert!(created.path.exists());
}

#[tokio::test]
async fn worktree_remove_keeps_the_worktree_when_the_session_left_does_not_close() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    let mut manager = Manager::new(&root);
    manager.cannot_close = true;
    let said = Said::new(manager).confirming();
    let session = inside(&created.path, |session| {
        session.ended = Some(TurnReason::Error);
    });
    worktree(&root).run("rm fix", &said, session).await.unwrap();
    assert!(
        said.text().contains("the worktree is kept"),
        "{}",
        said.text()
    );
    assert_eq!(
        *said.manager.steps.lock().unwrap(),
        ["open", "close me error"],
        "closed as its last turn ended, and nothing removed"
    );
    assert!(created.path.exists());
}

#[tokio::test]
async fn worktree_remove_refuses_a_locked_worktree_before_asking_or_leaving() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    run(
        &repo,
        &[
            "worktree",
            "lock",
            "--reason",
            "on a drive",
            &created.path.to_string_lossy(),
        ],
    );
    let said = Said::new(Manager::new(&root)).confirming();
    worktree(&root)
        .run("rm fix", &said, Session::at("me", &created.path))
        .await
        .unwrap();
    let text = said.text();
    assert!(text.contains("is locked (on a drive)"), "{text}");
    assert!(said.titles().is_empty());
    assert!(said.manager.steps.lock().unwrap().is_empty());
    assert!(created.path.exists());
}

#[tokio::test]
async fn worktree_remove_opens_a_long_report_on_a_page_before_asking() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    let said = Said::new(Manager::new(&root)).picking(0);
    fs::write(created.path.join("one"), "x").unwrap();
    worktree(&root)
        .run("rm fix", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert!(said.paged.lock().unwrap().is_empty(), "a short one fits");

    for name in ["a", "b", "c", "d", "e", "f", "g", "h", "i"] {
        fs::write(created.path.join(name), "x").unwrap();
    }
    let said = Said::new(Manager::new(&root)).picking(0);
    worktree(&root)
        .run("rm fix", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert_eq!(
        *said.paged.lock().unwrap(),
        ["What removing this worktree takes"]
    );
    assert_eq!(said.titles(), ["Remove worktree agents/fix?"]);
}

#[tokio::test]
async fn worktree_remove_never_offers_a_worktree_servo_did_not_create() {
    let (_temp, repo, root) = tree();
    let elsewhere = repo.parent().unwrap().join("mine");
    run(
        &repo,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "mine",
            &elsewhere.to_string_lossy(),
        ],
    );
    let said = Said::new(Manager::new(&root));
    worktree(&root)
        .run("rm mine", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert!(
        said.text().contains("No worktree named mine"),
        "{}",
        said.text()
    );
    assert!(elsewhere.exists());

    let said = Said::new(Manager::new(&root));
    worktree(&root)
        .run("rm", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert!(said.text().contains("free to remove"), "{}", said.text());
}

#[tokio::test]
async fn worktree_remove_without_a_name_offers_a_pick_and_a_cancel_removes_nothing() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    let said = Said::new(Manager::new(&root));
    worktree(&root)
        .run("rm", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert_eq!(said.titles(), ["Remove which worktree?"]);
    assert_eq!(said.rows()[0].1, "agents/fix");
    assert!(created.path.exists());

    // This session's own worktree is offered too, and marked.
    let said = Said::new(Manager::new(&root));
    worktree(&root)
        .run("rm", &said, Session::at("me", &created.path))
        .await
        .unwrap();
    assert_eq!(said.rows()[0].1, "agents/fix, this session");

    let said = Said::new(Manager::new(&root)).picking(0).confirming();
    worktree(&root)
        .run("rm", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert!(!created.path.exists());
}

#[tokio::test]
async fn worktree_auto_writes_the_setting_and_bare_turns_it_on() {
    let (_temp, repo, root) = tree();
    let said = Said::new(Manager::new(&root));
    for line in ["auto", "auto off", "auto on"] {
        worktree(&root)
            .run(line, &said, Session::at("me", &repo))
            .await
            .unwrap();
    }
    let written = said.manager.written.lock().unwrap().clone();
    let values: Vec<&str> = written.iter().map(|(_, value)| value.as_str()).collect();
    assert_eq!(values, ["true", "false", "true"]);
    assert!(written.iter().all(|(key, _)| key == "worktree.auto"));
    let text = said.text();
    assert!(text.contains("Automatic worktrees are on"), "{text}");
    assert!(text.contains("Automatic worktrees are off"), "{text}");
}

#[tokio::test]
async fn worktree_auto_refuses_another_word_and_reports_a_write_that_failed() {
    let (_temp, repo, root) = tree();
    let said = Said::new(Manager::new(&root));
    worktree(&root)
        .run("auto maybe", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert!(said.text().contains("takes on or off"), "{}", said.text());
    assert!(said.manager.written.lock().unwrap().is_empty());

    let mut manager = Manager::new(&root);
    manager.cannot_write = true;
    let said = Said::new(manager);
    let error = worktree(&root)
        .run("auto off", &said, Session::at("me", &repo))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("read only"), "{error}");
    assert!(
        !said.text().contains("Automatic worktrees"),
        "{}",
        said.text()
    );
}

#[tokio::test]
async fn worktree_with_an_unknown_verb_names_its_usage() {
    let (_temp, repo, root) = tree();
    let said = Said::new(Manager::new(&root));
    worktree(&root)
        .run("prune", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert!(
        said.text()
            .contains("[new [name] | ls | rm [name] | auto [on|off]]"),
        "{}",
        said.text()
    );
}

#[tokio::test]
async fn branch_alone_names_the_branch_checkout_and_upstream() {
    let (_temp, repo, root) = tree();
    let said = Said::new(Manager::new(&root));
    BranchCommand::default()
        .run("", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert!(
        said.text().contains("On branch main, with no upstream in"),
        "{}",
        said.text()
    );

    let temp = tempfile::tempdir().unwrap();
    let said = Said::new(Manager::new(&root));
    BranchCommand::default()
        .run("", &said, Session::at("me", temp.path()))
        .await
        .unwrap();
    assert!(said.text().contains("is not in a git checkout"));
}

#[tokio::test]
async fn branch_switches_or_creates_in_place() {
    let (_temp, repo, root) = tree();
    let said = Said::new(Manager::new(&root));
    BranchCommand::default()
        .run("feature", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert!(
        said.text().contains("Switched to new branch feature"),
        "{}",
        said.text()
    );
    assert_eq!(git::branch_at(&repo).as_deref(), Some("feature"));

    let said = Said::new(Manager::new(&root));
    BranchCommand::default()
        .run("main", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert!(said.text().contains("Switched to main"), "{}", said.text());
}

#[tokio::test]
async fn branch_refuses_while_a_turn_runs() {
    let (_temp, repo, root) = tree();
    let said = Said::new(Manager::new(&root));
    let busy = Arc::new(Session {
        id: SessionId::new("me"),
        cwd: Some(repo.clone()),
        busy: true,
        hook: HookOutcome::Continue,
        fired: Arc::new(Mutex::new(Vec::new())),
        writes: None,
        wakes: false,
        ended: None,
    });
    BranchCommand::default()
        .run("feature", &said, busy)
        .await
        .unwrap();
    assert!(said.text().contains("A turn is running"), "{}", said.text());
    assert_eq!(git::branch_at(&repo).as_deref(), Some("main"));
}

#[tokio::test]
async fn branch_refuses_while_another_session_works_in_the_checkout() {
    let (_temp, repo, root) = tree();
    let manager = Manager::new(&root)
        .holding("other", &repo, 7)
        .called("other", "Rate limiter")
        .at_work("other");
    let said = Said::new(manager);
    BranchCommand::default()
        .run("feature", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert!(
        said.text()
            .contains("“Rate limiter” is at work in this checkout"),
        "{}",
        said.text()
    );
    assert_eq!(git::branch_at(&repo).as_deref(), Some("main"));
}

#[tokio::test]
async fn branch_refuses_a_branch_another_worktree_holds_naming_its_session() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    let said = Said::new(Manager::new(&root).holding("main-session", &repo, 5));
    BranchCommand::default()
        .run("main", &said, Session::at("me", &created.path))
        .await
        .unwrap();
    let text = said.text();
    assert!(text.contains("is checked out in"), "{text}");
    assert!(text.contains("session main-session (process 5)"), "{text}");
    assert_eq!(git::branch_at(&created.path).as_deref(), Some("agents/fix"));
}

#[tokio::test]
async fn branch_refuses_to_strand_uncommitted_work() {
    let (_temp, repo, root) = tree();
    fs::write(repo.join("README"), "edited\n").unwrap();
    let said = Said::new(Manager::new(&root));
    BranchCommand::default()
        .run("other", &said, Session::at("me", &repo))
        .await
        .unwrap();
    let text = said.text();
    assert!(
        text.starts_with("Uncommitted changes would be stranded"),
        "{text}"
    );
    assert!(text.contains("Hint: commit or stash"), "{text}");
}

/// Whether `command <args>` says that it did its work, in a line that is all there is to
/// see of it.
async fn did_its_work(
    command: &dyn SlashCommand,
    args: &str,
    said: &Said,
    session: Arc<dyn SessionHandle>,
) -> bool {
    command.run(args, said, session).await.unwrap();
    said.done.load(Ordering::SeqCst)
}

#[tokio::test]
async fn a_branch_that_was_named_or_switched_to_is_work_done() {
    let (_temp, repo, root) = tree();
    // Made, switched to, on it already, and only asked about.
    for args in ["feature", "main", "main", ""] {
        let said = Said::new(Manager::new(&root));
        let branch = BranchCommand::default();
        assert!(
            did_its_work(&branch, args, &said, Session::at("me", &repo)).await,
            "/branch {args}: {}",
            said.text()
        );
    }
}

#[tokio::test]
async fn a_branch_that_was_not_switched_to_is_not_work_done() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    fs::write(repo.join("README"), "edited\n").unwrap();
    let busy: Arc<dyn SessionHandle> = inside(&created.path, |session| session.busy = true);
    for (args, session) in [
        ("other", busy),
        // Checked out in the main checkout.
        ("main", Session::at("me", &created.path)),
        // It would strand what is not committed.
        ("other", Session::at("me", &repo)),
    ] {
        let said = Said::new(Manager::new(&root));
        assert!(
            !did_its_work(&BranchCommand::default(), args, &said, session).await,
            "/branch {args}: {}",
            said.text()
        );
    }
}

/// That a folder has no checkout is the answer to what was asked about it.
#[tokio::test]
async fn saying_that_there_is_no_checkout_is_work_done() {
    let temp = tempfile::tempdir().unwrap();
    let commands: [&dyn SlashCommand; 2] = [&worktree(temp.path()), &BranchCommand::default()];
    for command in commands {
        let said = Said::new(Manager::new(temp.path()));
        assert!(
            did_its_work(command, "", &said, Session::at("me", temp.path())).await,
            "/{}: {}",
            command.name(),
            said.text()
        );
    }
}

#[tokio::test]
async fn automatic_worktrees_that_were_set_are_work_done() {
    let (_temp, repo, root) = tree();
    for args in ["auto", "auto on", "auto off"] {
        let said = Said::new(Manager::new(&root));
        assert!(
            did_its_work(&worktree(&root), args, &said, Session::at("me", &repo)).await,
            "/worktree {args}: {}",
            said.text()
        );
    }
}

#[tokio::test]
async fn automatic_worktrees_that_were_not_set_are_not_work_done() {
    let (_temp, repo, root) = tree();
    let said = Said::new(Manager::new(&root));
    let session = Session::at("me", &repo);
    assert!(!did_its_work(&worktree(&root), "auto maybe", &said, session).await);

    let mut manager = Manager::new(&root);
    manager.cannot_write = true;
    let said = Said::new(manager);
    worktree(&root)
        .run("auto off", &said, Session::at("me", &repo))
        .await
        .unwrap_err();
    assert!(!said.done.load(Ordering::SeqCst));
}

#[tokio::test]
async fn a_worktree_that_was_removed_is_work_done() {
    let (_temp, repo, root) = tree();
    git::add(&repo, &root, Some("fix"), "agents").unwrap();
    let said = Said::new(Manager::new(&root)).confirming();
    let session = Session::at("me", &repo);
    assert!(
        did_its_work(&worktree(&root), "rm fix", &said, session).await,
        "{}",
        said.text()
    );
}

/// What it says before it asks is what would go, so neither that nor an answer that keeps
/// the worktree is work done.
#[tokio::test]
async fn a_worktree_that_was_kept_is_not_work_done() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    fs::write(created.path.join("scratch"), "x").unwrap();
    let fresh = || Said::new(Manager::new(&root));
    let held = Said::new(Manager::new(&root).holding("other", &created.path, 9));
    let late = created.path.join("late");
    let blocked = HookOutcome::Block {
        reason: "still need that tree".to_owned(),
    };
    let plain = || Session::at("me", &repo);
    let cases: [(&str, Said, Arc<dyn SessionHandle>); 7] = [
        ("rm fix", fresh().picking(0), plain()),
        ("rm fix", fresh(), plain()),
        ("rm", fresh(), plain()),
        ("rm nothing", fresh().confirming(), plain()),
        ("rm fix", held.confirming(), plain()),
        (
            "rm fix",
            fresh().confirming(),
            Session::hooking("me", &repo, blocked),
        ),
        (
            "rm fix",
            fresh().confirming(),
            inside(&repo, |session| session.writes = Some(late)),
        ),
    ];
    for (args, said, session) in cases {
        assert!(
            !did_its_work(&worktree(&root), args, &said, session).await,
            "/worktree {args}: {}",
            said.text()
        );
        assert!(created.path.exists(), "{}", said.text());
    }
}

#[tokio::test]
async fn a_session_that_cannot_name_its_directory_uses_the_host_directory() {
    let session = Session {
        id: SessionId::new("me"),
        cwd: None,
        busy: false,
        hook: HookOutcome::Continue,
        fired: Arc::new(Mutex::new(Vec::new())),
        writes: None,
        wakes: false,
        ended: None,
    };
    let host = tempfile::tempdir().unwrap();
    let fallback = fs::canonicalize(host.path()).unwrap();
    assert_eq!(
        directory(&session, Some(&fallback)).await.unwrap(),
        fallback
    );
    assert!(directory(&session, None).await.is_err());
}

#[tokio::test]
async fn commands_use_the_host_working_directory_for_an_unstarted_session() {
    let (_temp, repo, root) = tree();
    let said = Said::new(Manager::new(&root));
    let session = Arc::new(Session {
        id: SessionId::new("me"),
        cwd: None,
        busy: false,
        hook: HookOutcome::Continue,
        fired: Arc::new(Mutex::new(Vec::new())),
        writes: None,
        wakes: false,
        ended: None,
    });
    WorktreeCommand {
        root: Some(root),
        prefix: "agents".to_owned(),
        home: None,
        cwd: Some(repo.clone()),
    }
    .run("", &said, session)
    .await
    .unwrap();
    let shown = said.board.shown.lock().unwrap();
    let PageContent::Browser { browser, .. } = &shown[0].content else {
        panic!("not a list");
    };
    assert_eq!(browser.rows[1].id, repo.display().to_string());
}

#[tokio::test]
async fn commands_show_paths_under_the_host_home() {
    let (temp, repo, root) = tree();
    let home = fs::canonicalize(temp.path()).unwrap();
    let host = HostContext::new()
        .with_home(home.clone())
        .with_cwd(repo.clone());
    let said = Said::new(Manager::new(&root));
    WorktreeCommand::from_host(Some(root.clone()), "agents".to_owned(), &host)
        .run("", &said, Session::at("me", &repo))
        .await
        .unwrap();
    let details = {
        let shown = said.board.shown.lock().unwrap();
        let PageContent::Browser { sheets, .. } = &shown[0].content else {
            panic!("not a list");
        };
        format!("{:?}", sheets.read(1, Sheet::Details))
    };
    assert!(details.contains("~/proj"), "{details}");

    let said = Said::new(Manager::new(&root));
    BranchCommand::from_host(&host)
        .run("", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert!(said.text().contains("~/proj"), "{}", said.text());
}

#[test]
fn the_command_documents_each_form_as_a_subcommand() {
    let forms: Vec<String> = WorktreeCommand {
        root: None,
        prefix: String::new(),
        home: None,
        cwd: None,
    }
    .subcommands()
    .iter()
    .map(|doc| doc.spelled())
    .collect();
    assert_eq!(
        forms,
        ["/new [name]", "/ls", "/rm [name]", "/auto [on|off]"],
        "the forms it takes are documented"
    );
}

#[test]
fn long_lists_say_how_many_more() {
    let lines: Vec<String> = (0..25).map(|n| format!("line {n}")).collect();
    let text = listed(&lines);
    assert_eq!(text.lines().count(), 21);
    assert!(text.ends_with("- and 5 more"));
    assert_eq!(capitalised("git said"), "Git said");
    assert_eq!(capitalised(""), "");
}

#[test]
fn truncated_counts_and_ignored_notes_say_they_are_lower_bounds() {
    let lines: Vec<String> = (0..25).map(|n| format!("line {n}")).collect();
    let text = listed_total(&lines, 5_000, true);
    assert!(text.ends_with("- and at least 4980 more"), "{text}");
    assert_eq!(count_cell(5_000, true), "5000+");
    assert_eq!(count_cell(3, false), "3");
    assert!(ignored_note(&git::Changes::default()).is_empty());

    let one = ignored_note(&git::Changes {
        ignored_count: 1,
        ..git::Changes::default()
    });
    assert_eq!(
        one,
        "It also has 1 ignored entry, which git removes with the worktree."
    );
    let cut = ignored_note(&git::Changes {
        ignored_count: 12,
        truncated: true,
        ..git::Changes::default()
    });
    assert!(cut.contains("at least 12 ignored entries"), "{cut}");
}

#[test]
fn a_removal_says_what_it_takes_and_forces_only_for_what_is_not_committed() {
    let none: [String; 0] = [];
    let clean = plan_removal(
        "/tmp/tree",
        Some("agents/fix"),
        &git::Changes::default(),
        &none,
    );
    assert!(!clean.force);
    assert!(clean.notes.is_empty());
    assert_eq!(clean.effect, "deletes the checkout");

    // Cut off status output cannot prove the tree clean.
    let cut = plan_removal(
        "/tmp/tree",
        Some("agents/fix"),
        &git::Changes {
            truncated: true,
            ..git::Changes::default()
        },
        &none,
    );
    assert!(cut.force);
    assert!(cut.notes[0].contains("may be changes this does not list"));

    let detached = plan_removal(
        "/tmp/tree",
        None,
        &git::Changes {
            dirty: vec!["?? a".to_owned()],
            dirty_count: 5_000,
            truncated: true,
            ..git::Changes::default()
        },
        &["one".to_owned(), "two".to_owned()],
    );
    assert_eq!(
        detached.effect,
        "deletes at least 5000 uncommitted files and 2 commits"
    );
}

#[tokio::test]
async fn a_session_left_mid_turn_closes_as_interrupted_without_waiting_for_it() {
    let here = Path::new("/");
    let busy = inside(here, |session| session.busy = true);
    assert_eq!(ended_as(&*busy).await, EndReason::Interrupted);
    let failed = inside(here, |session| session.ended = Some(TurnReason::Error));
    assert_eq!(ended_as(&*failed).await, EndReason::Error);
    let fresh = inside(here, |_| {});
    assert_eq!(ended_as(&*fresh).await, EndReason::Completed);
}

#[tokio::test]
async fn branch_offers_the_branches_that_have_what_is_typed() {
    let (temp, repo, root) = tree();
    for name in ["fix/login", "login-page", "docs"] {
        git::testing::run(&repo, &["branch", name]);
    }
    let said = Said::new(Manager::new(&root));
    let offered = async |typed: &str| -> Vec<String> {
        BranchCommand::default()
            .completions(typed, &said, Session::at("me", &repo))
            .await
            .into_iter()
            .map(|row| row.value)
            .collect()
    };
    assert_eq!(offered("").await.len(), 3);
    assert_eq!(offered("LOGIN").await, ["login-page", "fix/login"]);
    assert!(offered("new-name").await.is_empty());

    let outside = BranchCommand::default()
        .completions("", &said, Session::at("me", temp.path()))
        .await;
    assert!(outside.is_empty(), "{outside:?}");
}

#[test]
fn a_branch_only_origin_has_says_so() {
    let branch = |remote| git::Branch {
        name: "fix".to_owned(),
        remote,
        age: "2 days ago".to_owned(),
    };
    let rows = offered(vec![branch(false), branch(true)], "");
    let details: Vec<_> = rows.iter().map(|row| row.detail.as_str()).collect();
    assert_eq!(details, ["2 days ago", "on origin, 2 days ago"]);
}

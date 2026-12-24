use async_trait::async_trait;
use servo_agent_sdk::{
    SessionControl, SessionDriver, SessionOps, SessionRef, Sessions, WorktreeAdmin,
};
use servo_agent_sdk::{SwitchTo, Switched};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::sync::Mutex;

use servo_agent_sdk::{
    ChildSpec, CommandDoc, EndReason, EventStream, Listing, ModelInfo, Opened, ResumeOpts,
    SessionId, SessionMeta, SessionSnapshot, SessionStatus, Spawned, TurnId, TurnOutcome, Warning,
    WorktreeChoice, WorktreeRemoved,
};

use super::*;
use crate::git::testing::{commit, repository, run};
use servo_agent_sdk::CreateOpts;

/// A session that answers for its id and directory, is busy when told to
/// be, and answers hook firings with the outcome it was given.
struct Session {
    id: SessionId,
    cwd: Option<PathBuf>,
    busy: bool,
    hook: HookOutcome,
    fired: Arc<Mutex<Vec<HookPayload>>>,
}

impl Session {
    fn at(id: &str, cwd: &Path) -> Arc<dyn SessionHandle> {
        Arc::new(Self {
            id: SessionId::new(id),
            cwd: Some(cwd.to_path_buf()),
            busy: false,
            hook: HookOutcome::Continue,
            fired: Arc::new(Mutex::new(Vec::new())),
        })
    }

    fn hooking(id: &str, cwd: &Path, outcome: HookOutcome) -> Arc<Self> {
        Arc::new(Self {
            id: SessionId::new(id),
            cwd: Some(cwd.to_path_buf()),
            busy: false,
            hook: outcome,
            fired: Arc::new(Mutex::new(Vec::new())),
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

    async fn send(&self, _input: servo_agent_sdk::Input) -> Result<TurnId> {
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
        if self.busy {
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
struct Manager {
    root: PathBuf,
    created: Mutex<Vec<CreateOpts>>,
    sessions: Vec<(String, PathBuf)>,
    held: HashMap<String, u32>,
    removed: Mutex<Vec<PathBuf>>,
}

impl Manager {
    fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            created: Mutex::new(Vec::new()),
            sessions: Vec::new(),
            held: HashMap::new(),
            removed: Mutex::new(Vec::new()),
        }
    }

    fn holding(mut self, id: &str, cwd: &Path, pid: u32) -> Self {
        self.sessions.push((id.to_owned(), cwd.to_path_buf()));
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
        Ok(Listing::default().with_entries(
            self.sessions
                .iter()
                .filter(|(_, cwd)| filter.cwd.as_deref().is_none_or(|dir| *cwd == dir))
                .map(|(id, cwd)| meta(id, cwd))
                .collect(),
        ))
    }
    fn models(&self) -> Vec<String> {
        Vec::new()
    }
    async fn close(&self, _session: Arc<dyn SessionHandle>, _reason: EndReason) -> Result<()> {
        Ok(())
    }
    async fn fork(&self, _opts: servo_agent_sdk::ForkOpts) -> Result<servo_agent_sdk::Forked> {
        Err(Error::Invalid("this manager cannot fork".to_owned()))
    }
}

#[async_trait]
impl SessionControl for Manager {
    async fn holder(&self, id: &SessionId) -> Result<Option<u32>> {
        Ok(self.held.get(id.as_str()).copied())
    }
}

#[async_trait]
impl WorktreeAdmin for Manager {
    async fn remove_worktree(&self, path: &Path) -> Result<WorktreeRemoved> {
        self.removed.lock().unwrap().push(path.to_path_buf());
        let checkout = Checkout::detect(path).expect("a worktree");
        let main = checkout.main().expect("a main checkout");
        let branch = checkout.branch().map(str::to_owned);
        git::remove(&main, path).map_err(|refusal| Error::Invalid(refusal.problem))?;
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

/// A surface that keeps what it was told, answers asks from a script, and
/// picks the row it was told to.
struct Said {
    manager: Arc<Manager>,
    printed: Mutex<Vec<String>>,
    answers: Mutex<VecDeque<String>>,
    asked: Mutex<Vec<String>>,
    pick: Option<usize>,
    switched: Mutex<Vec<SessionId>>,
}

impl Said {
    fn new(manager: Manager) -> Self {
        Self {
            manager: Arc::new(manager),
            printed: Mutex::new(Vec::new()),
            answers: Mutex::new(VecDeque::new()),
            asked: Mutex::new(Vec::new()),
            pick: None,
            switched: Mutex::new(Vec::new()),
        }
    }

    fn answering(self, answer: &str) -> Self {
        self.answers.lock().unwrap().push_back(answer.to_owned());
        self
    }

    fn text(&self) -> String {
        self.printed.lock().unwrap().join("\n---\n")
    }
}

#[async_trait]
impl FrontendServices for Said {
    fn print(&self, markdown: &str) {
        self.printed.lock().unwrap().push(markdown.to_owned());
    }
    async fn ask(&self, question: &str) -> Result<String> {
        self.asked.lock().unwrap().push(question.to_owned());
        Ok(self.answers.lock().unwrap().pop_front().unwrap_or_default())
    }
    async fn pick(&self, _title: &str, items: Vec<PickItem>) -> Result<Option<usize>> {
        Ok(self.pick.filter(|index| *index < items.len()))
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
    async fn switch_to(&self, to: SwitchTo) -> Result<Switched> {
        let SwitchTo::New(new) = to else {
            return Err(Error::Invalid("only new sessions here".to_owned()));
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
fn tree() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let temp = tempfile::tempdir().expect("temp");
    let base = fs::canonicalize(temp.path()).expect("canonical");
    let repo = base.join("proj");
    repository(&repo, false);
    (temp, repo, base.join("trees"))
}

fn worktree(root: &Path) -> WorktreeCommand {
    WorktreeCommand {
        root: Some(root.to_path_buf()),
        prefix: "agents".to_owned(),
        home: None,
        cwd: None,
    }
}

#[tokio::test]
async fn worktree_alone_reports_a_main_checkout_with_nobody_else_in_it() {
    let (_temp, repo, root) = tree();
    let said = Said::new(Manager::new(&root).holding("me", &repo, 1));
    worktree(&root)
        .run("", &said, Session::at("me", &repo))
        .await
        .unwrap();
    let text = said.text();
    assert!(text.contains("the main checkout"), "{text}");
    assert!(text.contains("On branch main, with no upstream"), "{text}");
    assert!(text.contains("No other session is open"), "{text}");
}

#[tokio::test]
async fn worktree_alone_names_the_main_checkout_of_a_worktree_and_who_else_is_in_it() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    let said = Said::new(Manager::new(&root).holding("me", &created.path, 1).holding(
        "other",
        &created.path,
        4242,
    ));
    worktree(&root)
        .run("", &said, Session::at("me", &created.path))
        .await
        .unwrap();
    let text = said.text();
    assert!(
        text.contains(&format!("a worktree of {}", repo.display())),
        "{text}"
    );
    assert!(text.contains("On branch agents/fix"), "{text}");
    assert!(text.contains("session other (process 4242)"), "{text}");
    assert!(!text.contains("session me"), "{text}");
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
    let said = Said::new(Manager::new(&root)).answering("yes");
    worktree(&root)
        .run("rm fix", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert_eq!(
        *said.manager.removed.lock().unwrap(),
        vec![created.path.clone()]
    );
    assert!(!created.path.exists());
    let text = said.text();
    assert!(text.contains("and deleted branch agents/fix"), "{text}");
    assert!(said.asked.lock().unwrap()[0].contains("Type yes"));
}

#[tokio::test]
async fn worktree_remove_names_unmerged_commits_and_keeps_their_branch() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    commit(&created.path, "a.txt", "a\n", "the only change");
    let said = Said::new(Manager::new(&root)).answering("y");
    worktree(&root)
        .run("remove fix", &said, Session::at("me", &repo))
        .await
        .unwrap();
    let asked = said.asked.lock().unwrap()[0].clone();
    assert!(
        asked.contains("has 1 commits nothing else reaches"),
        "{asked}"
    );
    assert!(asked.contains("the only change"), "{asked}");
    assert!(
        said.text().contains("branch agents/fix is kept"),
        "{}",
        said.text()
    );
    run(&repo, &["rev-parse", "--verify", "agents/fix"]);
}

#[tokio::test]
async fn worktree_remove_blocked_by_a_hook_keeps_the_worktree_and_branch_and_prints_the_reason() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    let said = Said::new(Manager::new(&root)).answering("yes");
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
    assert!(said.asked.lock().unwrap().len() == 1, "confirmed first");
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
    let said = Said::new(Manager::new(&root)).answering("yes");
    let session = Session::hooking("me", &repo, HookOutcome::Continue);
    worktree(&root)
        .run("rm fix", &said, session.clone())
        .await
        .unwrap();
    assert!(said.asked.lock().unwrap().len() == 1, "confirmed first");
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
    let said = Said::new(Manager::new(&root)).answering("yes");
    let session = Session::hooking("me", &repo, HookOutcome::Continue);
    worktree(&root)
        .run("rm fix", &said, session.clone())
        .await
        .unwrap();
    let fired = session.fired();
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].point, HookPoint::WorktreeRemove);
    assert_eq!(fired[0].branch, None);
    assert!(!created.path.exists());
}

#[tokio::test]
async fn worktree_remove_safety_refusals_and_declines_never_fire_a_hook() {
    {
        let (_temp, repo, root) = tree();
        let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
        fs::write(created.path.join("scratch"), "x").unwrap();
        let said = Said::new(Manager::new(&root));
        let session = Session::hooking("me", &repo, HookOutcome::Continue);
        worktree(&root)
            .run("rm fix", &said, session.clone())
            .await
            .unwrap();
        assert!(session.fired().is_empty(), "dirty");
        assert!(said.asked.lock().unwrap().is_empty());
    }
    {
        let (_temp, repo, root) = tree();
        let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
        let said = Said::new(Manager::new(&root).holding("other", &created.path, 9));
        let session = Session::hooking("me", &repo, HookOutcome::Continue);
        worktree(&root)
            .run("rm fix", &said, session.clone())
            .await
            .unwrap();
        assert!(session.fired().is_empty(), "held");
        assert!(created.path.exists());
    }
    {
        let (_temp, repo, root) = tree();
        let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
        let said = Said::new(Manager::new(&root));
        let session = Session::hooking("me", &created.path, HookOutcome::Continue);
        worktree(&root)
            .run("rm fix", &said, session.clone())
            .await
            .unwrap();
        assert!(session.fired().is_empty(), "current directory");
        assert!(created.path.exists());
    }
    {
        let (_temp, repo, root) = tree();
        let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
        run(&created.path, &["switch", "--quiet", "--detach"]);
        commit(&created.path, "a.txt", "a\n", "lost without a branch");
        let said = Said::new(Manager::new(&root));
        let session = Session::hooking("me", &repo, HookOutcome::Continue);
        worktree(&root)
            .run("rm fix", &said, session.clone())
            .await
            .unwrap();
        assert!(session.fired().is_empty(), "unreachable commits");
        assert!(said.asked.lock().unwrap().is_empty());
    }
    {
        let (_temp, repo, root) = tree();
        let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
        let said = Said::new(Manager::new(&root)).answering("no");
        let session = Session::hooking("me", &repo, HookOutcome::Continue);
        worktree(&root)
            .run("rm fix", &said, session.clone())
            .await
            .unwrap();
        assert!(session.fired().is_empty(), "declined");
        assert!(created.path.exists());
        assert_eq!(said.asked.lock().unwrap().len(), 1);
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
    let said = Said::new(Manager::new(&root)).answering("yes");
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
async fn worktree_remove_refuses_a_detached_worktree_with_commits_nothing_else_reaches() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    run(&created.path, &["switch", "--quiet", "--detach"]);
    commit(&created.path, "a.txt", "a\n", "lost without a branch");
    let said = Said::new(Manager::new(&root));
    worktree(&root)
        .run("rm fix", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert!(said.asked.lock().unwrap().is_empty(), "refused, not asked");
    let text = said.text();
    assert!(text.contains("nothing else reaches"), "{text}");
    assert!(text.contains("lost without a branch"), "{text}");
    assert!(created.path.exists());
}

#[tokio::test]
async fn worktree_remove_does_nothing_without_a_yes() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    let said = Said::new(Manager::new(&root)).answering("no");
    worktree(&root)
        .run("delete fix", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert!(created.path.exists());
    assert!(said.manager.removed.lock().unwrap().is_empty());
    assert!(said.text().contains("Nothing was removed"));
}

#[tokio::test]
async fn worktree_remove_refuses_a_dirty_worktree_without_asking() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    fs::write(created.path.join("scratch"), "x").unwrap();
    let said = Said::new(Manager::new(&root));
    worktree(&root)
        .run("rm fix", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert!(said.asked.lock().unwrap().is_empty());
    let text = said.text();
    assert!(text.contains("not committed"), "{text}");
    assert!(text.contains("?? scratch"), "{text}");
    assert!(created.path.exists());
}

#[tokio::test]
async fn worktree_remove_names_ignored_files_and_still_refuses_real_changes() {
    let (_temp, repo, root) = tree();
    commit(&repo, ".gitignore", "ignored.log\nbig/\n", "ignore logs");
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    fs::write(created.path.join("ignored.log"), "noise\n").unwrap();
    fs::write(created.path.join("scratch"), "x").unwrap();
    let said = Said::new(Manager::new(&root)).answering("yes");
    worktree(&root)
        .run("rm fix", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert!(said.asked.lock().unwrap().is_empty());
    let text = said.text();
    assert!(text.contains("?? scratch"), "{text}");
    assert!(!text.contains("ignored.log"), "{text}");
    assert!(created.path.exists());
    assert!(said.manager.removed.lock().unwrap().is_empty());
}

#[tokio::test]
async fn worktree_remove_allows_ignored_files_and_names_their_count() {
    let (_temp, repo, root) = tree();
    commit(&repo, ".gitignore", "ignored.log\nbig/\n", "ignore logs");
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    fs::write(created.path.join("ignored.log"), "noise\n").unwrap();
    fs::create_dir_all(created.path.join("big")).unwrap();
    fs::write(created.path.join("big/one"), "x").unwrap();
    fs::write(created.path.join("big/two"), "y").unwrap();
    let said = Said::new(Manager::new(&root)).answering("yes");
    worktree(&root)
        .run("rm fix", &said, Session::at("me", &repo))
        .await
        .unwrap();
    let asked = said.asked.lock().unwrap()[0].clone();
    assert!(asked.contains("2 ignored entries"), "{asked}");
    assert!(asked.contains("git removes with the worktree"), "{asked}");
    assert_eq!(
        *said.manager.removed.lock().unwrap(),
        vec![created.path.clone()]
    );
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
    assert!(created.path.exists());
}

#[tokio::test]
async fn worktree_remove_refuses_a_held_worktree_and_this_sessions_own() {
    let (_temp, repo, root) = tree();
    let created = git::add(&repo, &root, Some("fix"), "agents").unwrap();
    let said = Said::new(Manager::new(&root).holding("other", &created.path, 9));
    worktree(&root)
        .run("rm fix", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert!(
        said.text().contains("Session other (process 9) is open"),
        "{}",
        said.text()
    );

    let said = Said::new(Manager::new(&root));
    worktree(&root)
        .run("rm fix", &said, Session::at("me", &created.path))
        .await
        .unwrap();
    assert!(
        said.text().contains("This session works in"),
        "{}",
        said.text()
    );
    assert!(said.text().contains("/worktree new"), "{}", said.text());
    assert!(created.path.exists());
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
    assert!(created.path.exists());
    assert!(said.asked.lock().unwrap().is_empty());

    let mut said = Said::new(Manager::new(&root)).answering("yes");
    said.pick = Some(0);
    worktree(&root)
        .run("rm", &said, Session::at("me", &repo))
        .await
        .unwrap();
    assert!(!created.path.exists());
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
        said.text().contains("[new [name] | ls | rm [name]]"),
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
    });
    BranchCommand::default()
        .run("feature", &said, busy)
        .await
        .unwrap();
    assert!(said.text().contains("A turn is running"), "{}", said.text());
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

#[tokio::test]
async fn a_session_that_cannot_name_its_directory_uses_the_host_directory() {
    let session = Session {
        id: SessionId::new("me"),
        cwd: None,
        busy: false,
        hook: HookOutcome::Continue,
        fired: Arc::new(Mutex::new(Vec::new())),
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
    assert!(
        said.text()
            .contains(&format!("Working in {}", repo.display())),
        "{}",
        said.text()
    );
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
    assert!(said.text().contains("~/proj"), "{}", said.text());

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
        ["/new [name]", "/ls", "/rm [name]"],
        "the forms it takes are documented"
    );
}

#[test]
fn long_lists_say_how_many_more_and_paths_under_home_fold() {
    let lines: Vec<String> = (0..25).map(|n| format!("line {n}")).collect();
    let text = listed(&lines);
    assert_eq!(text.lines().count(), 21);
    assert!(text.ends_with("- and 5 more"));
    assert_eq!(capitalised("git said"), "Git said");
    assert_eq!(capitalised(""), "");
    let home = Path::new("/host-home");
    assert_eq!(shown(home, Some(home)), "~");
    assert_eq!(shown(&home.join("a/b"), Some(home)), "~/a/b");
    assert_eq!(shown(Path::new("/elsewhere"), Some(home)), "/elsewhere");
    assert_eq!(shown(&home.join("a/b"), None), "/host-home/a/b");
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
        "\n\nIt also has 1 ignored entry, which git removes with the worktree."
    );
    let cut = ignored_note(&git::Changes {
        ignored_count: 12,
        truncated: true,
        ..git::Changes::default()
    });
    assert!(cut.contains("at least 12 ignored entries"), "{cut}");

    let blocked = removal_blocker(
        "/tmp/tree",
        &git::Changes {
            truncated: true,
            ..git::Changes::default()
        },
    )
    .expect("truncated status cannot prove the tree is clean");
    assert!(blocked.contains("too many entries"), "{blocked}");
    assert!(removal_blocker("/tmp/tree", &git::Changes::default()).is_none());
}

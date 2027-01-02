use std::process::Command;

use servo_agent_plugin_sdk::host::SessionState;
use servo_agent_plugin_sdk::{
    BashArgs, BashCall, BashOutput, GitHubProblem, GitHubRepository, SessionId,
};

use super::*;

/// A repository with a remote, and the sessions that work in it.
struct World {
    _temp: tempfile::TempDir,
    root: PathBuf,
    project: PathBuf,
}

fn git(cwd: &Path, args: &[&str]) {
    let mut git = Command::new("git");
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            git.env_remove(name);
        }
    }
    let said = git
        .current_dir(cwd)
        .args(["-c", "user.name=You", "-c", "user.email=you@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .expect("git runs");
    let problem = String::from_utf8_lossy(&said.stderr);
    assert!(said.status.success(), "{args:?}: {problem}");
}

fn commit(cwd: &Path) {
    git(cwd, &["commit", "--quiet", "--allow-empty", "-m", "More"]);
}

impl World {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("a folder");
        let root = temp.path().canonicalize().expect("a folder");
        let project = root.join("project");
        git(&root, &["init", "--quiet", "--bare", "remote"]);
        git(&root, &["init", "--quiet", "-b", "main", "project"]);
        git(&project, &["remote", "add", "origin", "../remote"]);
        commit(&project);
        git(&project, &["push", "--quiet", "origin", "main"]);
        Self {
            _temp: temp,
            root,
            project,
        }
    }

    fn session(&self, name: &str) -> Session {
        let state = SessionState::new();
        state.set_session_dir(Some(self.root.join(name)));
        Session {
            worked: Arc::default(),
            ctx: self.ctx(name, &state, &self.project),
        }
    }

    fn ctx(&self, name: &str, state: &SessionState, cwd: &Path) -> SessionCtx {
        state.ctx(&SessionId::from(name), cwd, crate::ID)
    }
}

struct Session {
    worked: Arc<Worked>,
    ctx: SessionCtx,
}

impl Session {
    /// A command of the session that does what `does` does.
    async fn runs(&self, command: &str, does: impl FnOnce()) {
        let own = Own(Arc::clone(&self.worked));
        self.calls(&own, &own, &self.ctx, (command, ""), does).await;
    }

    /// A command that prints `text`.
    async fn prints(&self, command: &str, text: &str) {
        let own = Own(Arc::clone(&self.worked));
        self.calls(&own, &own, &self.ctx, (command, text), || {})
            .await;
    }

    async fn calls(
        &self,
        before: &dyn ToolBeforeHook,
        after: &dyn ToolAfterHook,
        ctx: &SessionCtx,
        (command, text): (&str, &str),
        does: impl FnOnce(),
    ) {
        let args = BashArgs::new(command.to_owned(), "Work".to_owned(), None, None);
        let id = CallId::from("call");
        let call = ToolBeforeInput::new(BashCall::new(args, id.clone()));
        before.call(call, ctx).await.expect("runs");
        does();
        let text = text.to_owned();
        let output = BashOutput::new(
            id,
            Some(0),
            None,
            false,
            false,
            1,
            text,
            false,
            None,
            0,
            0,
            false,
        );
        let answer = after.call(ToolAfterInput::new(output), ctx).await;
        answer.expect("ran");
    }

    fn worked(&self) -> Vec<String> {
        worked_on(&self.ctx.plugin_dir().expect("a folder")).expect("read")
    }
}

/// Git has whole seconds, so what was done before has to be a second ago.
fn later() {
    std::thread::sleep(Duration::from_millis(1100));
}

#[tokio::test]
async fn a_branch_is_of_the_session_that_committed_and_not_of_one_that_only_read_there() {
    let world = World::new();
    let (makes, reads) = (world.session("makes"), world.session("reads"));
    makes
        .runs("git switch -c limits && git commit -am Limit", || {
            git(&world.project, &["switch", "--quiet", "-c", "limits"]);
            commit(&world.project);
        })
        .await;
    later();
    reads.runs("git log && cat README.md", || {}).await;
    assert_eq!(makes.worked(), ["limits"]);
    assert_eq!(reads.worked(), [""; 0]);

    // It stays the session's when the checkout goes on elsewhere, and does not become that
    // of who fetched it.
    git(&world.project, &["switch", "--quiet", "main"]);
    let merges = || git(&world.project, &["merge", "--quiet", "--ff-only", "limits"]);
    reads.runs("git merge --ff-only limits", merges).await;
    assert_eq!(makes.worked(), ["limits"]);
    assert_eq!(reads.worked(), [""; 0]);
}

#[tokio::test]
async fn a_commit_counts_when_the_second_ends_before_the_hooks_run() {
    let world = World::new();
    let one = world.session("one");
    // The command says that it took a millisecond, so its commit is of the second before.
    let does = || {
        commit(&world.project);
        std::thread::sleep(Duration::from_millis(900));
    };
    one.runs("git commit -am More", does).await;
    assert_eq!(one.worked(), ["main"]);
}

#[tokio::test]
async fn a_push_and_a_new_pull_request_make_a_branch_the_sessions() {
    let world = World::new();
    for branch in ["pushed", "opened", "named"] {
        git(&world.project, &["switch", "--quiet", "-c", branch]);
        commit(&world.project);
    }
    later();
    let one = world.session("one");
    git(&world.project, &["switch", "--quiet", "pushed"]);
    let push = || git(&world.project, &["push", "--quiet", "origin", "pushed"]);
    one.runs("git push origin pushed", push).await;
    git(&world.project, &["switch", "--quiet", "opened"]);
    one.runs("gh pr create --fill", || {}).await;
    one.runs("gh pr create --head named --title 'A name'", || {})
        .await;
    assert_eq!(one.worked(), ["pushed", "opened", "named"]);
}

#[tokio::test]
async fn a_worktree_counts_when_the_command_names_it_or_an_agent_works_there() {
    let world = World::new();
    let tree = world.root.join("tree");
    let there = tree.to_str().expect("UTF-8");
    git(
        &world.project,
        &["worktree", "add", "--quiet", "-b", "sheds", there],
    );
    later();
    let (one, other) = (world.session("one"), world.session("other"));
    // Somebody commits there while a command of another session runs.
    one.runs("cargo test", || commit(&tree)).await;
    assert_eq!(one.worked(), [""; 0]);
    one.runs("cd ../tree && git commit -am More", || commit(&tree))
        .await;
    assert_eq!(one.worked(), ["sheds"]);

    other.runs("ls", || {}).await;
    let below = Below(Arc::clone(&other.worked));
    let state = SessionState::new();
    let agent = world.ctx("agent", &state, &tree);
    other
        .calls(&below, &below, &agent, ("git commit -am More", ""), || {
            commit(&tree)
        })
        .await;
    assert_eq!(
        other.worked(),
        ["sheds"],
        "an agent's work is the session's"
    );
}

#[test]
fn what_git_brings_is_no_work() {
    let made = [
        "commit: Limit",
        "commit (amend): Limit",
        "commit (initial): Begin",
        "cherry-pick: Limit",
        "merge main: Merge made by the 'ort' strategy.",
        "rebase (finish): refs/heads/limits onto 12",
        "rebase finished: refs/heads/limits onto 12",
    ];
    for how in made {
        assert!(is_made(how), "{how}");
    }
    let brought = [
        "branch: Created from HEAD",
        "merge limits: Fast-forward",
        "pull: Fast-forward",
        "reset: moving to HEAD~1",
        "fetch origin: fast-forward",
    ];
    for how in brought {
        assert!(!is_made(how), "{how}");
    }
    for name in ["../../HEAD", "/etc/passwd", "-x", "a b", "", "a/../b", "."] {
        assert!(!is_branch(name), "{name}");
    }
}

/// GitHub, which has these pull requests.
#[derive(Default)]
struct Pulls(Mutex<HashMap<u64, Value>>, std::sync::atomic::AtomicUsize);

#[async_trait]
impl GitHubReader for Pulls {
    async fn repository(&self) -> Option<GitHubRepository> {
        GitHubRepository::new("github.com", "you", "shop")
    }

    async fn get(&self, path: &str) -> std::result::Result<Value, GitHubProblem> {
        self.1.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let number = path.strip_prefix("pulls/").and_then(|it| it.parse().ok());
        let pulls = lock(&self.0);
        let found = number.and_then(|number: u64| pulls.get(&number));
        found.cloned().ok_or(GitHubProblem::NoSuch)
    }

    async fn query(&self, _: &str, _: Option<u64>) -> std::result::Result<Value, GitHubProblem> {
        Err(GitHubProblem::NoSuch)
    }

    async fn job_log(&self, _: u64, _: usize) -> std::result::Result<String, GitHubProblem> {
        Err(GitHubProblem::NoSuch)
    }
}

impl Pulls {
    fn has(&self, number: u64, branch: &str, home: &str, age: u64) {
        let at = jiff::Timestamp::now().as_second() - i64::try_from(age).expect("small");
        let at = jiff::Timestamp::from_second(at)
            .expect("a time")
            .to_string();
        let head = serde_json::json!({ "ref": branch, "repo": { "full_name": home } });
        let pull = serde_json::json!({ "created_at": at, "head": head });
        lock(&self.0).insert(number, pull);
    }
}

fn address(number: u64) -> String {
    format!(r#"{{"html_url":"https://github.com/You/shop/pull/{number}","id":"1"}}"#)
}

#[tokio::test]
async fn a_pull_request_that_a_tool_opened_is_the_sessions_without_a_trace_in_git() {
    let world = World::new();
    later();
    let pulls = Arc::new(Pulls::default());
    let mut one = world.session("one");
    one.worked = Arc::new(Worked {
        reader: Some(pulls.clone()),
        ..Worked::default()
    });
    pulls.has(644, "app-icon", "you/shop", 0);
    let text = address(644);
    one.prints("mcp-github create_pull_request --head app-icon", &text)
        .await;
    let waits = async {
        while one.worked().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_secs(10), waits).await;
    waited.expect("its branch is kept");
    assert_eq!(one.worked(), ["app-icon"]);
}

#[tokio::test]
async fn only_a_pull_request_that_was_opened_while_the_command_ran_counts() {
    let world = World::new();
    let pulls = Arc::new(Pulls::default());
    let worked = Worked {
        reader: Some(pulls.clone()),
        dir: Mutex::new(Some(world.root.join("kept"))),
        ..Worked::default()
    };
    let now = SystemTime::now();
    let asked = || pulls.1.load(std::sync::atomic::Ordering::Relaxed);
    pulls.has(1, "old", "you/shop", 3600);
    pulls.has(2, "forked", "sam/shop", 0);
    pulls.has(3, "../../HEAD", "you/shop", 0);
    for number in 1..=3 {
        worked.opened(&address(number), (now, now)).await;
    }
    for number in 4..=7 {
        pulls.has(number, "listed", "you/shop", 0);
    }
    let all: String = (4..=7).map(address).collect();
    worked.opened(&all, (now, now)).await;
    let elsewhere = "https://github.com/me/shop/pull/4";
    worked.opened(elsewhere, (now, now)).await;
    let kept = || worked_on(&world.root.join("kept")).expect("read");
    assert_eq!(kept(), [""; 0]);
    assert_eq!(asked(), 3, "a list is not asked about");

    // One that GitHub doesn't show yet is asked for again, and a known one is not.
    worked.opened(&address(8), (now, now)).await;
    pulls.has(8, "late", "you/shop", 0);
    let later = now + Duration::from_secs(600);
    for _ in 0..2 {
        worked.opened(&address(8), (later, later)).await;
    }
    assert_eq!(kept(), ["late"]);
    assert_eq!(asked(), 5);
}

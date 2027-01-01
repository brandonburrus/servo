use std::process::Command;

use servo_agent_plugin_sdk::host::SessionState;
use servo_agent_plugin_sdk::{BashArgs, BashCall, BashOutput, SessionId};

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
        self.calls(&own, &own, &self.ctx, command, does).await;
    }

    async fn calls(
        &self,
        before: &dyn ToolBeforeHook,
        after: &dyn ToolAfterHook,
        ctx: &SessionCtx,
        command: &str,
        does: impl FnOnce(),
    ) {
        let args = BashArgs::new(command.to_owned(), "Work".to_owned(), None, None);
        let id = CallId::from("call");
        let call = ToolBeforeInput::new(BashCall::new(args, id.clone()));
        before.call(call, ctx).await.expect("runs");
        does();
        let text = String::new();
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
        .calls(&below, &below, &agent, "git commit -am More", || {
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

use std::process::Command;

use servo_agent_sdk::{ProcessExecutor, ProjectHold};
use tempfile::TempDir;

use super::*;

/// Says it is a sandbox that lets commands write to `writable`, and keeps who spawned.
struct Sandbox {
    name: &'static str,
    writable: Vec<PathBuf>,
    spawned: Arc<Mutex<Vec<&'static str>>>,
}

impl Executor for Sandbox {
    fn id(&self) -> &str {
        self.name
    }

    fn info(&self) -> ExecutorInfo {
        ExecutorInfo::new(true, "test")
    }

    fn posture(&self) -> SandboxPosture {
        let mut posture =
            SandboxPosture::from_executor(&ProcessExecutor::new("test", self.info()), true);
        posture.sandboxed = true;
        posture.writable_paths.clone_from(&self.writable);
        posture
    }

    fn spawn(&self, spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        self.spawned.lock().expect("spawned").push(self.name);
        ProcessExecutor::new("test", ExecutorInfo::new(false, "test")).spawn(spec)
    }
}

type Spawned = Arc<Mutex<Vec<&'static str>>>;

/// A hold whose executors open every folder but one named `closed`.
fn hold(enforced: bool) -> (Arc<Hold>, Spawned) {
    let (hold, spawned) = (Arc::new(Hold::default()), Spawned::default());
    let kept = Arc::clone(&spawned);
    let make = move |folders: Vec<PathBuf>| {
        let open = folders.into_iter().filter(|it| !it.ends_with("closed"));
        Ok(Arc::new(Sandbox {
            name: "held",
            writable: open.collect(),
            spawned: Arc::clone(&kept),
        }) as Arc<dyn Executor>)
    };
    hold.install(HeldExecutors::new(Box::new(make), enforced));
    (hold, spawned)
}

fn request() -> HoldRequest {
    let places = vec!["$SESSION/plan/1".to_owned(), "$SESSION/scratch".to_owned()];
    HoldRequest::new("plan", "Plan mode is on.", places)
}

fn git(dir: &Path, args: &[&str]) {
    let ran = Command::new("git").args(args).current_dir(dir).output();
    let ran = ran.expect("git runs");
    assert!(ran.status.success(), "{args:?}: {ran:?}");
}

/// A repository with folders of each kind that git can be asked about.
fn project() -> TempDir {
    let dir = tempfile::tempdir().expect("a folder");
    let root = dir.path();
    git(root, &["init", "-q"]);
    let ignore = "target/\nclosed/\n.env\n*.log\n.servo/\nkept/\nnested/\n";
    std::fs::write(root.join(".gitignore"), ignore).expect("written");
    for file in [
        "src/main.rs",
        "src/target/a",
        "target/debug/a",
        "closed/a",
        "logs/a.log",
        ".servo/config.json",
        "kept/deep/er/a",
        ".venv/.gitignore",
        ".venv/lib/a",
        "nested/one/a",
    ] {
        let file = root.join(file);
        std::fs::create_dir_all(file.parent().expect("a parent")).expect("made");
        std::fs::write(&file, "*\n").expect("written");
    }
    std::fs::write(root.join(".env"), "A=1").expect("written");
    git(&root.join("nested/one"), &["init", "-q"]);
    dir
}

fn env() -> Vec<(String, String)> {
    let kept = |name: &str| Some((name.to_owned(), std::env::var(name).ok()?));
    ["PATH", "HOME"].into_iter().filter_map(kept).collect()
}

async fn held_in(cwd: &Path, enforced: bool) -> (ProjectHold, String) {
    let (hold, _) = hold(enforced);
    hold.start(request()).expect("held");
    assert!(hold.has_to_look());
    hold.look(cwd, env()).await;
    assert!(!hold.has_to_look());
    let standing = hold.standing(cwd).expect("it is on");
    (standing, hold.note(cwd).expect("a note"))
}

#[tokio::test]
async fn only_folders_that_git_ignores_as_a_whole_stay_open() {
    let project = project();
    let (mut standing, note) = held_in(project.path(), true).await;
    standing.folders.sort();
    assert!(standing.enforced && standing.git);
    // Not `logs/`, where only the files are ignored, `.servo/`, `nested/` with its
    // repository, or `closed/`, which the sandbox does not open.
    assert_eq!(
        standing.folders,
        [".venv/lib/", "kept/", "src/target/", "target/"]
    );
    assert!(
        note.starts_with("Plan mode is on. Write to $SESSION/plan/1, $SESSION/scratch, "),
        "{note}"
    );

    let (below, _) = held_in(&project.path().join("src"), true).await;
    assert_eq!(below.folders, ["target/"], "the rest stays closed");
}

#[tokio::test]
async fn nothing_is_open_outside_git_or_where_nothing_enforces_it() {
    let project = project();
    let (standing, _) = held_in(project.path(), false).await;
    assert!(!standing.enforced && standing.folders.is_empty());

    let plain = tempfile::tempdir().expect("a folder");
    std::fs::create_dir(plain.path().join("target")).expect("made");
    let (standing, note) = held_in(plain.path(), true).await;
    assert!(!standing.git && standing.folders.is_empty());
    assert_eq!(
        note,
        "Plan mode is on. Write to $SESSION/plan/1 or $SESSION/scratch."
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_folder_behind_a_link_stays_closed() {
    let project = project();
    let elsewhere = tempfile::tempdir().expect("a folder");
    let target = project.path().join("target");
    std::fs::remove_dir_all(&target).expect("removed");
    std::os::unix::fs::symlink(elsewhere.path(), &target).expect("linked");
    let (standing, _) = held_in(project.path(), true).await;
    assert!(!standing.folders.contains(&"target/".to_owned()));
}

#[tokio::test]
async fn only_what_the_owner_starts_is_not_held() {
    let (hold, spawned) = hold(true);
    let ordinary = Sandbox {
        name: "ordinary",
        writable: Vec::new(),
        spawned: Arc::clone(&spawned),
    };
    let executor = Holding::new(Arc::new(ordinary), Arc::clone(&hold));
    let models = || SpawnSpec::new("true", "/").with_env(env());
    let spawn = |spec| drop(executor.spawn(spec).expect("it starts"));

    spawn(models());
    hold.start(request()).expect("held");
    spawn(models());
    spawn(models().with_files(FileAccess::Unrestricted));
    assert!(!hold.end("other"), "only the plugin that holds it lets go");
    assert!(hold.is_on());
    assert!(hold.end("plan"));
    spawn(models());
    assert_eq!(
        *spawned.lock().expect("spawned"),
        ["ordinary", "held", "ordinary", "ordinary"]
    );
}

#[test]
fn a_hold_that_cannot_be_kept_starts_nothing() {
    let hold = Arc::new(Hold::default());
    assert!(hold.start(request()).is_err(), "nothing makes an executor");
    assert!(!hold.is_on());

    let ordinary = ProcessExecutor::new("test", ExecutorInfo::new(false, "test"));
    let executor = Holding::new(Arc::new(ordinary), Arc::clone(&hold));
    hold.restore(request());
    assert!(executor.spawn(SpawnSpec::new("true", "/")).is_err());

    let (held, _) = self::hold(true);
    held.start(request()).expect("held");
    let other = HoldRequest::new("other", "Another.", Vec::new());
    assert!(held.start(other).is_err(), "one plugin at a time");
    held.start(request()).expect("the same one can ask again");
}

/// An executor of a held project is replaced with the ones it is made by.
#[tokio::test]
async fn a_held_project_goes_by_the_executors_that_are_there_now() {
    let project = project();
    let (hold, _) = hold(true);
    hold.start(request()).expect("held");
    hold.look(project.path(), env()).await;
    let folders = || hold.standing(project.path()).expect("it is on").folders;
    assert!(!folders().is_empty());

    let closes_all = |_| {
        Ok(Arc::new(Sandbox {
            name: "closes all",
            writable: Vec::new(),
            spawned: Spawned::default(),
        }) as Arc<dyn Executor>)
    };
    hold.install(HeldExecutors::new(Box::new(closes_all), true));
    assert!(folders().is_empty());
}

/// Where the folders that git ignores cannot be opened, the project stays held without them.
#[tokio::test]
async fn folders_that_cannot_be_opened_stay_closed() {
    let project = project();
    let hold = Hold::default();
    let only_closed = |folders: Vec<PathBuf>| {
        if !folders.is_empty() {
            return Err(Error::Invalid("no folder can be opened".to_owned()));
        }
        let held = ProcessExecutor::new("held", ExecutorInfo::new(true, "test"));
        Ok(Arc::new(held) as Arc<dyn Executor>)
    };
    hold.install(HeldExecutors::new(Box::new(only_closed), true));
    hold.start(request()).expect("held");
    hold.look(project.path(), env()).await;
    assert!(hold.is_on() && !hold.has_to_look());
    let standing = hold.standing(project.path()).expect("it is on");
    assert!(standing.git && standing.folders.is_empty());
}

#[tokio::test]
async fn a_note_names_a_few_folders_and_counts_the_rest() {
    let project = tempfile::tempdir().expect("a folder");
    git(project.path(), &["init", "-q"]);
    std::fs::write(project.path().join(".gitignore"), "out*/\n").expect("written");
    for number in 1..=8 {
        let folder = project.path().join(format!("out{number}"));
        std::fs::create_dir(&folder).expect("made");
        std::fs::write(folder.join("a"), "a").expect("written");
    }
    let (standing, note) = held_in(project.path(), true).await;
    assert_eq!(standing.folders.len(), 8);
    assert!(
        note.ends_with(", or 2 other folders that git ignores."),
        "{note}"
    );
}

/// Answers each question with what nothing else would.
struct Inner;

impl Executor for Inner {
    fn id(&self) -> &str {
        "inner"
    }

    fn info(&self) -> ExecutorInfo {
        ExecutorInfo::new(true, "test")
    }

    fn spawn(&self, _: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        Err(Error::Invalid("a test".to_owned()))
    }

    fn reap(&self, _: &Path) -> Result<Reaped> {
        Ok(Reaped::Stopped { pid: 7 })
    }

    fn listening(&self, _: &[u16]) -> Result<Vec<Listener>> {
        Err(Error::Invalid("the inner one was asked".to_owned()))
    }

    fn grant_for(&self, _: &[Denial]) -> Option<Capabilities> {
        Some(Capabilities::default())
    }
}

/// What runs already is asked about where it was started, and what a command may be given is
/// for the one that holds it.
#[test]
fn a_held_executor_is_asked_only_what_the_hold_changes() {
    let (hold, _) = hold(true);
    let executor = Holding::new(Arc::new(Inner), Arc::clone(&hold));
    assert!(!executor.is_held());
    assert!(executor.grant_for(&[]).is_some());

    hold.start(request()).expect("held");
    assert!(executor.is_held());
    assert!(executor.grant_for(&[]).is_none(), "the held one gives none");
    assert_eq!(executor.id(), "inner");
    let reaped = executor.reap(Path::new("/guard")).expect("reaped");
    assert!(matches!(reaped, Reaped::Stopped { pid: 7 }));
    assert!(executor.listening(&[80]).is_err());

    // It is still seen through the one that takes the network away.
    let offline = crate::exec::offline::Offline::new(Arc::new(executor), Arc::default());
    assert!(offline.is_held());
}

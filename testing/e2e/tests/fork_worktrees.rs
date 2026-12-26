//! Where a fork works, across real processes and a real git: a worktree and branch of its
//! own, what its files start as, what its model is told, and when it shares its source's
//! folder instead.

#![cfg(unix)]

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{
    Workspace, git, messages, never, printed, runs, says, stderr, text, to, wait_until,
};
use servo_agent_e2e::common::mock::Mock;

/// What a fork's model is told on its first message.
const TOLD: &str = "This session is a fork";

/// What `servo session fork <args>` in `work` said, which has to work.
fn fork(work: &Workspace, mock: &Mock, args: &[&str]) -> Forked {
    let mut line = vec!["session", "fork"];
    line.extend(args);
    let output = work.succeeds(mock, &line);
    Forked(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// What a fork printed.
#[derive(Debug)]
struct Forked(String);

impl Forked {
    fn after(&self, label: &str) -> Option<&str> {
        self.0.lines().find_map(|line| line.strip_prefix(label))
    }

    fn id(&self) -> &str {
        self.after("Resume with: servo session resume ")
            .unwrap_or_else(|| panic!("no id: {self:?}"))
    }

    fn worktree(&self) -> PathBuf {
        PathBuf::from(self.after("Worktree: ").expect("a worktree"))
    }

    fn branch(&self) -> &str {
        self.after("Branch: ").expect("a branch")
    }
}

/// The first record of the session `id`, which says where it came from.
fn workspace_of(work: &Workspace, id: &str) -> Value {
    let logs = work.logs();
    let log = logs.iter().find(|log| log[0]["session_id"] == id);
    log.expect("a session")[0]["forked_from"]["workspace"].clone()
}

/// What git says a checkout holds that is not committed.
fn status(checkout: &Path) -> String {
    git(checkout, &["status", "--porcelain"])
}

/// The files a fork starts with are those of its source now, whatever git knows of them,
/// and making it changes nothing about the source.
#[test]
fn a_fork_gets_a_worktree_with_the_files_as_they_are_now() {
    let work = Workspace::repo();
    work.write("staged", "one\n");
    work.write(".gitignore", "secret\n");
    work.git(&["add", "staged", ".gitignore"]);
    work.git(&["commit", "--quiet", "-m", "second"]);
    let mock = Mock::start(vec![
        to("start", says("done")),
        to("another way", runs("pwd; cat README staged new; ls")),
        to("another way", says("tried")),
        to("and again", says("still here")),
    ]);
    work.succeeds(&mock, &["run", "start"]);
    let source = work.session_of("start");
    work.write("README", "unstaged\n");
    work.write("staged", "two\n");
    work.git(&["add", "staged"]);
    work.write("new", "untracked\n");
    work.write("secret", "ignored\n");
    let before = (status(&work.project), work.git(&["rev-parse", "HEAD"]));

    let forked = fork(&work, &mock, &[&source]);

    let worktree = forked.worktree();
    assert_ne!(worktree, work.project);
    let read = |name: &str| std::fs::read_to_string(worktree.join(name)).expect("a file");
    assert_eq!(read("README"), "unstaged\n");
    assert_eq!(read("staged"), "two\n");
    assert_eq!(read("new"), "untracked\n");
    assert!(!worktree.join("secret").exists(), "ignored files stay");
    assert_eq!(status(&worktree), "", "they are a commit on its branch");
    let on = git(&worktree, &["branch", "--show-current"]);
    assert_eq!(on.trim(), forked.branch());
    assert_eq!(
        (status(&work.project), work.git(&["rev-parse", "HEAD"])),
        before
    );
    assert_eq!(work.git(&["stash", "list"]), "");

    let start = git(&worktree, &["rev-parse", "HEAD"]).trim().to_owned();
    assert_eq!(
        workspace_of(&work, forked.id()),
        json!({
            "source": work.project,
            "worktree": worktree,
            "branch": forked.branch(),
            "start": start,
            "files": "now",
        })
    );
    let kept = format!("refs/servo/forks/{}/start", forked.id());
    assert_eq!(work.git(&["rev-parse", &kept]).trim(), start);

    // From the source's folder, the fork still works in its own, and is told so once.
    let resume = format!("-r={}", forked.id());
    work.succeeds(&mock, &["run", &resume, "another way"]);
    let result = printed(&mock, "another way");
    assert!(result.contains(&worktree.display().to_string()), "{result}");
    assert!(result.contains("unstaged\ntwo\nuntracked\n"), "{result}");
    work.succeeds(&mock, &["run", &resume, "and again"]);
    let requests = mock.requests_to("and again");
    let told: Vec<String> = messages(&requests[0])
        .iter()
        .map(text)
        .filter(|said| said.contains(TOLD))
        .collect();
    let [told] = told.as_slice() else {
        panic!("told {} times", told.len());
    };
    for part in [
        work.project.to_str().expect("utf8"),
        worktree.to_str().expect("utf8"),
        forked.branch(),
    ] {
        assert!(told.contains(part), "{part} is not in {told}");
    }
}

/// A session in a subfolder forks into the same subfolder, a fork can be forked, and
/// `-r --fork` does what `session fork` does.
#[test]
fn a_fork_opens_in_the_subfolder_its_source_was_in() {
    let work = Workspace::repo();
    work.write("app/main", "code\n");
    work.git(&["add", "."]);
    work.git(&["commit", "--quiet", "-m", "app"]);
    let mock = Mock::start(vec![
        to("start", says("done")),
        to("beside", runs("pwd")),
        to("beside", says("there")),
    ]);
    let mut started = work.command(&mock);
    started.current_dir(work.project.join("app"));
    let started = started.args(["run", "start"]).output().expect("servo runs");
    assert!(started.status.success(), "{started:?}");
    let first = fork(&work, &mock, &[&work.session_of("start")]);

    let resumed = format!("-r={}", first.id());
    let output = work.succeeds(&mock, &["run", &resumed, "--fork", "beside"]);

    let said = stderr(&output);
    let result = printed(&mock, "beside");
    let id = said
        .lines()
        .find_map(|line| line.split_once(" into "))
        .expect("the copy is named")
        .1;
    let second = workspace_of(&work, id);
    let place = Path::new(second["worktree"].as_str().expect("a worktree"));
    assert_ne!(place, first.worktree());
    assert!(
        result.contains(&place.join("app").display().to_string()),
        "{result}"
    );
    assert!(said.contains(&place.display().to_string()), "{said}");
    assert_eq!(second["source"], json!(first.worktree().join("app")));
    let requests = mock.requests_to("beside");
    let told = requests[0].to_string();
    assert_eq!(told.matches(TOLD).count(), 1, "{told}");
}

/// The source's folder is used when it is asked for and when there is no worktree to make,
/// and the reason is given for the second.
#[test]
fn a_fork_works_in_place_when_asked_or_when_there_is_no_worktree() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![to("start", says("done")), to("held", never())]);
    work.succeeds(&mock, &["run", "start"]);
    let source = work.session_of("start");
    let in_place = |args: &[&str]| {
        let forked = fork(&work, &mock, args);
        assert!(forked.after("Worktree: ").is_none(), "{forked:?}");
        assert_eq!(
            workspace_of(&work, forked.id()),
            json!({"source": work.project, "files": "here"})
        );
        forked.0
    };

    let said = in_place(&[&source, "--here"]);
    assert!(!said.contains("same folder"), "it was asked for: {said}");

    let writer = work.spawn(&mock, &["run", "-r", &source, "held"]);
    wait_until("the writer", || mock.received() == 2);
    let merging = work.project.join(".git/MERGE_HEAD");
    std::fs::write(&merging, work.git(&["rev-parse", "HEAD"])).expect("a merge");
    let said = in_place(&[&source]);
    assert!(said.contains("merge"), "{said}");
    assert!(said.contains("both now edit the same files"), "{said}");
    writer.kill();
    std::fs::remove_file(merging).expect("the merge is over");

    work.configure(&json!({"worktree": {"disabled": true}}));
    let said = in_place(&[&source]);
    assert!(said.contains("the worktree plugin is off"), "{said}");
    assert!(!said.contains("both now edit"), "{said}");
    work.configure(&json!({}));

    std::fs::remove_dir_all(work.project.join(".git")).expect("no repository any more");
    let said = in_place(&[&source]);
    assert!(said.contains("Git"), "{said}");
}

/// Git's own refusal makes no fork, names `--here`, and leaves nothing behind.
#[test]
fn a_worktree_git_cannot_make_is_no_fork() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![to("start", says("done"))]);
    work.succeeds(&mock, &["run", "start"]);
    std::fs::write(work.home.join("worktrees"), "a file in the way\n").expect("a file");

    let output = work.servo(&mock, &["session", "fork", &work.session_of("start")]);

    assert_ne!(output.status.code(), Some(0), "{output:?}");
    assert!(stderr(&output).contains("--here"), "{output:?}");
    assert_eq!(work.logs().len(), 1);
    assert_eq!(work.git(&["branch"]).lines().count(), 1);
    assert_eq!(work.git(&["for-each-ref", "refs/servo"]), "");
}

/// A command the model runs cannot make one, which writes outside its sandbox.
#[test]
fn a_model_cannot_fork_a_session() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![to("start", says("done"))]);
    work.succeeds(&mock, &["run", "start"]);
    let source = work.session_of("start");
    for args in [
        &["session", "fork", &source][..],
        &["run", "-r", &source, "--fork", "x"][..],
        &["run", "--detach", "-r", &source, "--fork", "x"][..],
    ] {
        let mut inside = work.command(&mock);
        let output = inside.env("SERVO_BASH", "1").args(args).output();
        let output = output.expect("servo runs");
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(
            stderr(&output).contains("not available from a bash tool call"),
            "{output:?}"
        );
    }
    assert_eq!(work.logs().len(), 1);
}

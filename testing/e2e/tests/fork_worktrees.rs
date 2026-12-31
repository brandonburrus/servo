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
    let said = String::from_utf8_lossy(&output.stdout).into_owned();
    Forked {
        said,
        home: work.home.clone(),
    }
}

/// What a fork printed.
#[derive(Debug)]
struct Forked {
    said: String,
    home: PathBuf,
}

impl Forked {
    fn after(&self, label: &str) -> Option<&str> {
        self.said.lines().find_map(|line| line.strip_prefix(label))
    }

    fn id(&self) -> &str {
        self.after("Resume with: servo session resume ")
            .unwrap_or_else(|| panic!("no id: {self:?}"))
    }

    fn worktree(&self) -> PathBuf {
        let shown = self.after("Worktree: ").expect("a worktree");
        let below = shown.strip_prefix("~/").expect("one below the home");
        self.home.join(below)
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
            "base": before.1.trim(),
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
    // What its source sent comes first and unchanged, so the provider has it cached.
    let (sources, forks) = (mock.requests_to("start"), mock.requests_to("another way"));
    let (first, next) = (&sources[0], &forks[0]);
    assert_eq!(first["tools"], next["tools"]);
    assert_eq!(first["prompt_cache_key"], next["prompt_cache_key"]);
    assert!(messages(next).starts_with(messages(first)), "{next}");
    let moved = format!("You now work in {}.", worktree.display());
    let after: Vec<String> = messages(next)[messages(first).len()..]
        .iter()
        .map(text)
        .collect();
    assert!(after.iter().any(|said| said.contains(&moved)), "{after:?}");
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
    assert!(said.contains(&work.shown(place)), "{said}");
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
        forked.said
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

/// A repository whose ignore rules name a file and a folder, and a session in it.
fn forkable(mock: &Mock) -> (Workspace, String) {
    let work = Workspace::repo();
    work.write(".gitignore", "secret\ntarget/\n");
    work.git(&["add", ".gitignore"]);
    work.git(&["commit", "--quiet", "-m", "ignore"]);
    work.succeeds(mock, &["run", "start"]);
    let source = work.session_of("start");
    (work, source)
}

/// Whether the repository of `work` has a branch of that name.
fn has_branch(work: &Workspace, name: &str) -> bool {
    !work.git(&["branch", "--list", name]).is_empty()
}

/// Closing a fork nothing was done in takes its worktree and branch, and a resume makes both
/// again with the files it started with. Build output does not keep it.
#[test]
fn a_worktree_nothing_was_done_in_goes_and_comes_back() {
    let mock = Mock::start(vec![
        to("start", says("done")),
        to("only look", runs("mkdir target && touch target/built; pwd")),
        to("only look", says("looked")),
        to("look again", runs("pwd; cat README; ls")),
        to("look again", says("looked")),
    ]);
    let (work, source) = forkable(&mock);
    work.write("README", "uncommitted\n");
    let forked = fork(&work, &mock, &[&source]);
    let worktree = forked.worktree();
    let resume = format!("-r={}", forked.id());

    work.succeeds(&mock, &["run", &resume, "only look"]);
    assert!(!worktree.exists(), "nothing was done in it");
    assert!(!has_branch(&work, forked.branch()));
    let kept = format!("refs/servo/forks/{}/start", forked.id());
    work.git(&["rev-parse", "--verify", &kept]);

    work.write("README", "changed since\n");
    work.succeeds(&mock, &["run", &resume, "look again"]);
    let result = printed(&mock, "look again");
    assert!(result.contains(&worktree.display().to_string()), "{result}");
    assert!(result.contains("uncommitted"), "{result}");
    assert!(!result.contains("target"), "{result}");
    assert!(!worktree.exists(), "nor was anything this time");
    assert_eq!(work.git(&["worktree", "list"]).lines().count(), 1);
}

/// Anything the owner could miss keeps the worktree.
#[test]
fn a_worktree_with_something_in_it_stays() {
    for (what, command) in [
        ("a new file", "echo x > new"),
        ("a changed file", "echo x > README"),
        ("a staged file", "echo x > new && git add new"),
        ("an ignored file", "echo x > secret"),
        (
            "a change git is told to pass over",
            "git update-index --assume-unchanged README && echo x > README",
        ),
        (
            "a commit",
            "echo x > new && git add new && git -c user.name=a -c user.email=a@b commit -qm new",
        ),
    ] {
        let mock = Mock::start(vec![
            to("start", says("done")),
            to("work", runs(command)),
            to("work", says("worked")),
        ]);
        let (work, source) = forkable(&mock);
        let forked = fork(&work, &mock, &[&source]);
        let resume = format!("-r={}", forked.id());
        work.succeeds(&mock, &["run", &resume, "work"]);
        assert!(forked.worktree().exists(), "{what}");
        assert!(has_branch(&work, forked.branch()), "{what}");
    }
}

/// A worktree stays while another session works in it, or was forked from there.
#[test]
fn a_worktree_another_session_needs_stays() {
    let mock = Mock::start(vec![
        to("start", says("done")),
        to("look", says("looked")),
        to("look too", says("looked")),
    ]);
    let (work, source) = forkable(&mock);
    let first = fork(&work, &mock, &[&source]);
    let second = fork(&work, &mock, &[first.id()]);
    let resume = |forked: &Forked, task: &str| {
        let resume = format!("-r={}", forked.id());
        work.succeeds(&mock, &["run", &resume, task]);
    };
    resume(&first, "look");
    assert!(first.worktree().exists(), "the second was forked from it");
    resume(&second, "look too");
    assert!(!second.worktree().exists());
    assert!(first.worktree().exists());
}

/// Removed by the owner, a worktree is made again from its branch, or from what the fork
/// started with. It is not when the branch is in use somewhere else, which is named.
#[test]
fn a_removed_worktree_is_made_again_on_a_resume() {
    let mock = Mock::start(vec![
        to("start", says("done")),
        to(
            "work",
            runs(
                "echo x > new && git add new && git -c user.name=a -c user.email=a@b commit -qm n",
            ),
        ),
        to("work", says("worked")),
        to("go on", runs("ls")),
        to("go on", says("went on")),
        to("from the start", runs("ls")),
        to("from the start", says("started")),
    ]);
    let (work, source) = forkable(&mock);
    let forked = fork(&work, &mock, &[&source]);
    let (worktree, branch) = (forked.worktree(), forked.branch());
    let resume = format!("-r={}", forked.id());
    work.succeeds(&mock, &["run", &resume, "work"]);
    let place = worktree.to_str().expect("utf8");

    work.git(&["worktree", "remove", "--force", place]);
    let elsewhere = work.home.join("elsewhere");
    let there = elsewhere.to_str().expect("utf8");
    work.git(&["worktree", "add", "--quiet", there, branch]);
    let refused = work.servo(&mock, &["run", &resume, "go on"]);
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
    assert!(
        stderr(&refused).contains(&work.shown(&elsewhere)),
        "{refused:?}"
    );
    work.git(&["worktree", "remove", "--force", there]);

    work.succeeds(&mock, &["run", &resume, "go on"]);
    assert!(printed(&mock, "go on").contains("new"));
    assert!(worktree.join("new").is_file(), "it has work, so it stays");

    work.git(&["worktree", "remove", "--force", place]);
    work.git(&["branch", "-D", branch]);
    work.succeeds(&mock, &["run", &resume, "from the start"]);
    assert!(!printed(&mock, "from the start").contains("new"));
}

/// In a terminal, `/fork` goes to the copy, and leaving it unused takes its worktree. One
/// whose Servo was killed goes the next time the fork is closed.
#[test]
fn an_unused_worktree_goes_when_its_host_ends_and_after_a_crash() {
    let mock = Mock::start(vec![
        to("start", says("done")),
        to("held", never()),
        to("look", says("looked")),
    ]);
    let (work, source) = forkable(&mock);
    work.succeeds(&mock, &["trust", "grant"]);
    let made = work.home.join("worktrees/project/agents");
    let count = || std::fs::read_dir(&made).map_or(0, Iterator::count);

    let mut terminal = work.terminal(&mock, &["-r", &source]);
    terminal.enter("/fork");
    terminal.wait_for("on branch agents/");
    assert_eq!(count(), 1);
    terminal.enter("/quit");
    terminal.wait_to_end();
    wait_until("the worktree to go", || count() == 0);

    let forked = fork(&work, &mock, &[&source]);
    let resume = format!("-r={}", forked.id());
    let killed = work.spawn(&mock, &["run", &resume, "held"]);
    wait_until("the fork to work", || mock.received() == 2);
    killed.kill();
    assert!(forked.worktree().exists());
    work.succeeds(&mock, &["run", &resume, "look"]);
    assert!(!forked.worktree().exists());
}

/// What the session `id` keeps of its turns.
fn kept_by(work: &Workspace, id: &str) -> PathBuf {
    work.home.join("sessions").join(id).join("plugins/worktree")
}

/// What `servo session fork <args>` says when it makes none.
fn refused(work: &Workspace, mock: &Mock, args: &[&str]) -> String {
    let before = work.logs().len();
    let mut line = vec!["session", "fork"];
    line.extend(args);
    let output = work.servo(mock, &line);
    assert_ne!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(work.logs().len(), before);
    stderr(&output)
}

/// Every object and ref of the repository of `work`.
fn repository(work: &Workspace) -> String {
    let objects = ["cat-file", "--batch-check", "--batch-all-objects"];
    work.git(&objects) + &work.git(&["for-each-ref"])
}

/// A fork of an earlier turn has that turn's files on top of the commit that was checked out
/// then, whatever was committed, edited and collected since, and a fork of the fork has them
/// too. Until it is made, the repository has nothing of them.
#[test]
fn a_fork_can_start_from_the_files_of_an_earlier_turn() {
    let mock = Mock::start(vec![
        to("start", runs("echo first > made; echo first > README")),
        to("start", says("done")),
        to("go on", runs("echo second > made")),
        to("go on", says("done")),
        to("another way", runs("cat made README")),
        to("another way", says("tried")),
    ]);
    let work = Workspace::repo();
    let untouched = repository(&work);
    work.succeeds(&mock, &["run", "start"]);
    let source = work.session_of("start");
    assert_eq!(repository(&work), untouched);
    let then = work.git(&["rev-parse", "HEAD"]);

    work.git(&["add", "."]);
    work.git(&["commit", "--quiet", "-m", "by hand"]);
    work.succeeds(&mock, &["run", &format!("-r={source}"), "go on"]);
    work.write("README", "by hand\n");
    work.write("later", "by hand\n");
    let before = (status(&work.project), repository(&work));

    let said = refused(&work, &mock, &[&source, "--at", "1"]);
    assert!(said.contains("3 files have changed since turn 1"), "{said}");
    assert!(said.contains("--files turn"), "{said}");
    assert!(said.contains("--files now"), "{said}");
    assert_eq!((status(&work.project), repository(&work)), before);

    let now = fork(&work, &mock, &[&source, "--at", "1", "--files", "now"]);
    let read = |forked: &Forked, name: &str| {
        std::fs::read_to_string(forked.worktree().join(name)).unwrap_or_default()
    };
    assert_eq!(read(&now, "made"), "second\n");
    assert_eq!(now.after("Files: "), Some("as they are now"));

    work.git(&["gc", "--quiet", "--prune=now"]);
    let forked = fork(&work, &mock, &[&source, "--at", "1", "--files", "turn"]);
    assert_eq!(
        forked.after("Files: "),
        Some("as they were at the end of turn 1")
    );
    let of_it = fork(&work, &mock, &[forked.id(), "--files", "turn"]);
    for forked in [&forked, &of_it] {
        assert_eq!(read(forked, "made"), "first\n");
        assert_eq!(read(forked, "README"), "first\n");
        assert!(!forked.worktree().join("later").exists());
        assert_eq!(status(&forked.worktree()), "");
        assert_eq!(git(&forked.worktree(), &["rev-parse", "HEAD^"]), then);
        assert_eq!(workspace_of(&work, forked.id())["files"], "turn");
    }
    assert_eq!(status(&work.project), before.0);

    let resume = format!("-r={}", forked.id());
    work.succeeds(&mock, &["run", &resume, "another way"]);
    let result = printed(&mock, "another way");
    assert!(result.contains("first\nfirst\n"), "{result}");
    let told = mock.requests_to("another way")[0].to_string();
    assert!(
        told.contains("they were at the end of the conversation above"),
        "{told}"
    );
}

/// There is nothing to choose while the files are those of the turn, also when the session
/// went on, or when they were changed and put back.
#[test]
fn a_fork_of_an_earlier_turn_goes_ahead_when_nothing_changed_since() {
    let mock = Mock::start(vec![
        to("start", runs("echo first > made")),
        to("start", says("done")),
        to("go on", runs("echo second > made; git add made")),
        to("go on", says("done")),
    ]);
    let work = Workspace::repo();
    work.succeeds(&mock, &["run", "start"]);
    let source = work.session_of("start");
    work.succeeds(&mock, &["run", &format!("-r={source}"), "go on"]);
    let said = refused(&work, &mock, &[&source, "--at", "1"]);
    assert!(said.contains("1 file has changed since turn 1"), "{said}");

    work.write("made", "first\n");
    let forked = fork(&work, &mock, &[&source, "--at", "1"]);
    assert_eq!(forked.after("Files: "), Some("as they are now"));
    // Its own later turn is no question, since a person sees those files.
    work.write("made", "by hand\n");
    let forked = fork(&work, &mock, &[&source]);
    assert_eq!(forked.after("Files: "), Some("as they are now"));
}

/// A source that is in the middle of a turn is forked at the one before it, whose files it
/// may have changed already.
#[test]
fn a_fork_of_a_running_source_asks_when_its_turn_changed_files() {
    let mock = Mock::start(vec![
        to("start", runs("echo first > made")),
        to("start", says("done")),
        to("go on", runs("echo second > made")),
        to("go on", never()),
    ]);
    let work = Workspace::repo();
    work.succeeds(&mock, &["run", "start"]);
    let source = work.session_of("start");
    let writer = work.spawn(&mock, &["run", "-r", &source, "go on"]);
    wait_until("the second turn", || mock.received() == 4);

    let said = refused(&work, &mock, &[&source]);
    assert!(said.contains("1 file has changed since turn 1"), "{said}");
    let forked = fork(&work, &mock, &[&source, "--files", "turn"]);
    let made = std::fs::read_to_string(forked.worktree().join("made"));
    assert_eq!(made.expect("a file"), "first\n");
    writer.kill();
}

/// Each reason why the files of a turn are not known is given, with the way to go on.
#[test]
fn a_turn_whose_files_are_not_known_says_why() {
    let turns = || {
        Mock::start(vec![
            to("start", runs("echo first > made")),
            to("start", says("done")),
            to("go on", runs("echo second > made")),
            to("go on", says("done")),
        ])
    };
    /// What happens before the first turn, and between the turns.
    type Step = fn(&Workspace, &str);
    let cases: [(&str, Step, Step); 5] = [
        (
            "none were recorded when it ended",
            |work, _| work.configure(&json!({"worktree": {"snapshots": 0}})),
            |_, _| {},
        ),
        (
            "merge",
            |work, _| {
                let head = work.git(&["rev-parse", "HEAD"]);
                std::fs::write(work.project.join(".git/MERGE_HEAD"), head).expect("a merge");
            },
            |work, _| {
                std::fs::remove_file(work.project.join(".git/MERGE_HEAD")).expect("it is over");
            },
        ),
        (
            "only those of the latest turn are kept",
            |work, _| work.configure(&json!({"worktree": {"snapshots": 1}})),
            |_, _| {},
        ),
        (
            "they were removed to free disk space",
            |_, _| {},
            |work, source| {
                // The next turn would make the folder again.
                work.configure(&json!({"worktree": {"snapshots": 0}}));
                std::fs::remove_dir_all(kept_by(work, source).join("turns")).expect("removed");
            },
        ),
        (
            "the commit that was checked out then is gone",
            |work, _| {
                work.write("other", "x\n");
                work.git(&["add", "other"]);
                work.git(&["commit", "--quiet", "-m", "to be dropped"]);
            },
            |work, _| {
                work.git(&["reset", "--quiet", "--hard", "HEAD^"]);
                work.git(&["reflog", "expire", "--expire=now", "--all"]);
                work.git(&["gc", "--quiet", "--prune=now"]);
            },
        ),
    ];
    for (why, before, between) in cases {
        let mock = turns();
        let work = Workspace::repo();
        before(&work, "");
        work.succeeds(&mock, &["run", "start"]);
        let source = work.session_of("start");
        between(&work, &source);
        work.succeeds(&mock, &["run", &format!("-r={source}"), "go on"]);

        for args in [&["--at", "1"][..], &["--at", "1", "--files", "turn"][..]] {
            let said = refused(&work, &mock, &[&[source.as_str()], args].concat());
            assert!(
                said.contains("the files as of turn 1 are not known"),
                "{why}: {said}"
            );
            assert!(said.contains(why), "{why}: {said}");
            assert!(said.contains("--files now"), "{why}: {said}");
        }
        let now = ["--at", "1", "--files", "now"];
        fork(&work, &mock, &[&[source.as_str()], &now[..]].concat());
    }
}

/// What `servo session take <args>` said, which has to work.
fn take(work: &Workspace, mock: &Mock, args: &[&str]) -> String {
    let line = [&["session", "take"][..], args].concat();
    String::from_utf8_lossy(&work.succeeds(mock, &line).stdout).into_owned()
}

/// What the fork did, committed or not, comes into the files of the source and nowhere else,
/// and the source's model is told once. It can be put back, and taken again.
#[test]
fn what_a_fork_did_can_be_taken_into_its_source_and_put_back() {
    let work = Workspace::repo();
    // With no sandbox, which keeps a session in a subfolder from what is above it.
    work.configure(&json!({ "sandbox": { "mode": "none" } }));
    work.write("app/main", "code\n");
    work.write("app/old", "old\n");
    work.git(&["add", "."]);
    work.git(&["commit", "--quiet", "-m", "app"]);
    let mock = Mock::start(vec![
        to("start", says("done")),
        to(
            "another way",
            runs(
                "echo better > main && git add main && git -c user.name=x -c user.email=x@example.invalid commit -qm better && \
                 rm old && echo top > ../new",
            ),
        ),
        to("another way", says("tried")),
        to("look", runs("cat main ../new")),
        to("look", says("seen")),
        to("and now", says("gone")),
    ]);
    // Both work in a subfolder, and what is above it is taken too.
    let mut started = work.command(&mock);
    started.current_dir(work.project.join("app"));
    let started = started.args(["run", "start"]).output().expect("servo runs");
    assert!(started.status.success(), "{started:?}");
    let source = work.session_of("start");
    let forked = fork(&work, &mock, &[&source]);
    work.succeeds(
        &mock,
        &["run", &format!("-r={}", forked.id()), "another way"],
    );
    let commits = work.git(&["log", "--format=%H"]);
    assert_eq!(status(&work.project), "");

    let asked = work.servo(&mock, &["session", "take", forked.id()]);
    assert_ne!(asked.status.code(), Some(0));
    assert!(stderr(&asked).contains("--yes"), "{asked:?}");
    let said = take(&work, &mock, &[forked.id(), "--yes"]);

    assert!(said.contains("Took 3 files from"), "{said}");
    assert!(said.contains(forked.branch()), "{said}");
    let taken = " M app/main\n D app/old\n?? new\n";
    assert_eq!(status(&work.project), taken);
    assert_eq!(work.git(&["log", "--format=%H"]), commits);
    let of_fork = |kind: &str| {
        let logs = work.logs();
        let log = logs.iter().find(|log| log[0]["session_id"] == forked.id());
        let log = log.expect("a session");
        let record = log.iter().rfind(|record| record["type"] == kind);
        record.expect("a record").clone()
    };
    let record = of_fork("fork.taken");
    assert_eq!(record["to"], json!(work.project));
    assert_eq!(record["files"], json!(["app/main", "app/old", "new"]));

    let resume = format!("-r={source}");
    work.succeeds(&mock, &["run", &resume, "look"]);
    let result = printed(&mock, "look");
    assert!(result.contains("better\ntop\n"), "{result}");
    let told = mock.requests_to("look")[0].to_string();
    assert!(told.contains("The user took changes from a fork"), "{told}");
    assert!(told.contains("app/main"), "{told}");

    let said = take(&work, &mock, &[forked.id(), "--undo"]);
    assert!(said.contains("Put back 3 files"), "{said}");
    assert_eq!(status(&work.project), "");
    assert_eq!(of_fork("fork.untaken")["snapshot"], record["snapshot"]);
    work.succeeds(&mock, &["run", &resume, "and now"]);
    let told = mock.requests_to("and now")[0].to_string();
    assert_eq!(told.matches("The user took changes").count(), 1, "{told}");
    assert!(told.contains("The user put back changes"), "{told}");

    take(&work, &mock, &[forked.id(), "--yes"]);
    assert_eq!(status(&work.project), taken);
    let deleted = work.git(&["for-each-ref", "refs/servo/forks"]);
    assert!(deleted.contains("/taken/"), "{deleted}");
}

/// Neither side is touched while the source runs a turn or the fork is open, in whichever
/// process, nor when the fork took in commits of its source.
#[test]
fn a_take_is_refused_while_either_session_works_and_after_a_merge() {
    let mock = Mock::start(vec![
        to("start", says("done")),
        to("another way", runs("echo x > new")),
        to("another way", says("tried")),
        to("keep on", never()),
        to("go on", never()),
        to("take it", runs("servo session take x --yes; echo code $?")),
        to("take it", says("refused")),
    ]);
    let work = Workspace::repo();
    work.succeeds(&mock, &["run", "start"]);
    let source = work.session_of("start");
    let forked = fork(&work, &mock, &[&source]);
    let of_fork = format!("-r={}", forked.id());
    work.succeeds(&mock, &["run", &of_fork, "another way"]);
    let refused = || {
        let output = work.servo(&mock, &["session", "take", forked.id(), "--yes"]);
        assert_ne!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(status(&work.project), "");
        stderr(&output)
    };

    let open = work.spawn(&mock, &["run", &of_fork, "keep on"]);
    wait_until("the fork works", || !mock.requests_to("keep on").is_empty());
    let said = refused();
    assert!(said.contains("servo session stop"), "{said}");
    open.kill();

    let running = work.spawn(&mock, &["run", &format!("-r={source}"), "go on"]);
    wait_until("the source works", || !mock.requests_to("go on").is_empty());
    let said = refused();
    assert!(
        said.contains(&format!("{source} is running a turn")),
        "{said}"
    );
    running.kill();

    work.succeeds(&mock, &["run", "take it"]);
    let result = printed(&mock, "take it");
    assert!(
        result.contains("not available from a bash tool call"),
        "{result}"
    );

    work.write("later", "x\n");
    work.git(&["add", "."]);
    work.git(&["commit", "--quiet", "-m", "later"]);
    let main = work.git(&["branch", "--show-current"]);
    git(&forked.worktree(), &["merge", "--quiet", main.trim()]);
    let said = refused();
    assert!(said.contains("merged or rebased"), "{said}");
    assert!(
        said.contains(&format!("git merge {}", forked.branch())),
        "{said}"
    );
}

/// New sessions in two worktrees send the same up to where they say which one they work
/// in, and a provider that caches only at a marker is given one there.
#[test]
fn sessions_in_two_worktrees_share_the_prompt_before_the_folder() {
    let mock = Mock::start(vec![to("here", says("one")), to("there", says("two"))]);
    let work = Workspace::repo();
    work.configure(&json!({"providers": {"mock": {"caching": {"mode": "markers"}}}}));
    work.write("AGENTS.md", "Write tests first.\n");
    work.git(&["add", "AGENTS.md"]);
    work.git(&["commit", "--quiet", "-m", "instructions"]);
    let there = work.home.join("a-second-checkout");
    let path = there.to_str().expect("a path in UTF-8");
    work.git(&["worktree", "add", "--quiet", "-b", "second", path]);

    work.succeeds(&mock, &["run", "here"]);
    let output = work
        .command(&mock)
        .current_dir(&there)
        .args(["run", "there"])
        .output()
        .expect("servo runs");
    assert_eq!(output.status.code(), Some(0), "{output:?}");

    let system = |said| {
        let request = mock.requests_to(said).pop().expect("a request");
        messages(&request)[0]["content"].clone()
    };
    let (one, two) = (system("here"), system("there"));
    assert_eq!(one[0], two[0]);
    let shared = one[0]["text"].as_str().expect("a text");
    assert!(shared.contains("Write tests first."), "{shared}");
    assert!(shared.contains("installed on PATH"), "{shared}");
    assert_eq!(one[0]["cache_control"], json!({"type": "ephemeral"}));
    let own = two[1]["text"].as_str().expect("the rest");
    assert!(own.starts_with("Environment:\n- os: "), "{own}");
    assert!(own.contains("a-second-checkout"), "{own}");
}

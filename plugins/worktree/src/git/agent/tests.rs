use std::os::unix::fs::PermissionsExt as _;
use std::process::Command;

use super::super::testing::{repository, run};
use super::super::{add, remove};
use super::*;

/// A repository `proj` with a README, and the places worktrees and scratch files go.
struct World {
    _temp: tempfile::TempDir,
    base: PathBuf,
    repo: PathBuf,
}

/// Run `line` the way the host's sandbox does, less the confinement. A program can
/// tell it was started from here by `IN_SANDBOX`.
fn sandboxed(line: &str) -> Result<String, String> {
    let output = Command::new("bash")
        .args(["-c", line])
        .env("IN_SANDBOX", "1")
        .output()
        .expect("bash runs");
    // Merged as the executor merges them, errors first.
    let printed = [output.stderr, output.stdout].concat();
    let printed = String::from_utf8_lossy(&printed).into_owned();
    if output.status.success() {
        Ok(printed)
    } else {
        Err(printed)
    }
}

fn broken(_line: &str) -> Result<String, String> {
    Err("fatal: no space left on device\n".to_owned())
}

impl World {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("temp");
        let base = fs::canonicalize(temp.path()).expect("canonical");
        let repo = base.join("proj");
        repository(&repo, false);
        Self {
            _temp: temp,
            base,
            repo,
        }
    }

    fn root(&self) -> PathBuf {
        self.base.join("trees")
    }

    fn start_from(&self, source: &Path, label: Option<&str>) -> Result<Start, Refusal> {
        let scratch = tempfile::tempdir().expect("scratch");
        start(
            source,
            &self.root(),
            Owner::Agent(label),
            "ses_1",
            Scratch {
                dir: scratch.path(),
                unread: &|_| false,
            },
            Sandboxes {
                files: &sandboxed,
                refs: &sandboxed,
            },
        )
    }

    fn start(&self, label: &str) -> AgentWorktree {
        self.start_from(&self.repo, Some(label))
            .expect("started")
            .worktree
    }

    fn tree<'a>(&self, held: &'a AgentWorktree) -> Tree<'a> {
        Tree::find(held, Some(&self.root()))
            .expect("git answers")
            .expect("the checkout is there")
    }

    /// The worktree of `held`, made and filled.
    fn open(&self, held: &AgentWorktree) -> PathBuf {
        let tree = self.tree(held);
        let path = tree.attach(&sandboxed).expect("attached");
        tree.fill(&path, &sandboxed).expect("filled");
        tree.settle(&path).expect("settled");
        path
    }

    fn end(&self, held: &AgentWorktree, retire: bool) -> Left {
        let scratch = tempfile::tempdir().expect("scratch");
        let scratch = Scratch {
            dir: scratch.path(),
            unread: &|_| false,
        };
        self.tree(held)
            .end(Some((scratch, &sandboxed)), &sandboxed, retire, false)
            .expect("ended")
    }

    /// The files of the worktree of `held` that no commit has.
    fn uncommitted(&self, held: &AgentWorktree) -> Vec<String> {
        let scratch = tempfile::tempdir().expect("scratch");
        let scratch = Scratch {
            dir: scratch.path(),
            unread: &|_| false,
        };
        self.tree(held)
            .uncommitted(scratch, &sandboxed)
            .expect("git answers")
    }

    fn write(&self, name: &str, text: &str) {
        put(&self.repo, name, text);
    }

    fn has_branch(&self, branch: &str) -> bool {
        !run(&self.repo, &["branch", "--list", branch]).is_empty()
    }

    fn kept(&self) -> String {
        run(&self.repo, &["for-each-ref", "refs/servo/"])
    }

    /// What the owner's checkout says about itself.
    fn state(&self) -> (String, Vec<u8>, String) {
        // Read first: the status itself may refresh the index.
        let index = fs::read(self.repo.join(".git/index")).expect("index");
        (
            run(
                &self.repo,
                &["--no-optional-locks", "status", "--porcelain", "-uall"],
            ),
            index,
            run(&self.repo, &["stash", "list"]),
        )
    }
}

fn put(dir: &Path, name: &str, text: &str) {
    let path = dir.join(name);
    fs::create_dir_all(path.parent().expect("a folder")).expect("mkdir");
    fs::write(path, text).expect("write");
}

/// Write `name` in `dir` and commit it.
fn commit(dir: &Path, name: &str, text: &str, message: &str) {
    put(dir, name, text);
    run(dir, &["add", name]);
    run(dir, &["commit", "--quiet", "-m", message]);
}

/// Commit everything in `dir`, as an agent does before it ends.
fn commit_all(dir: &Path) {
    run(dir, &["add", "--all"]);
    run(dir, &["commit", "--quiet", "-m", "all of it"]);
}

fn read(dir: &Path, name: &str) -> String {
    fs::read_to_string(dir.join(name)).unwrap_or_else(|error| panic!("{name}: {error}"))
}

fn script(path: &Path, text: &str) {
    put(
        path.parent().expect("a folder"),
        &path.file_name().expect("a name").to_string_lossy(),
        text,
    );
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("executable");
}

/// The command in what `left` says, run in `dir` as its reader would.
fn take(left: &Left, dir: &Path) {
    let line = left
        .facts
        .iter()
        .find_map(|fact| fact.strip_prefix("To take only its work, run: "))
        .unwrap_or_else(|| panic!("{:?}", left.facts));
    let output = Command::new("bash")
        .args(["-c", &format!("set -o pipefail; {line}")])
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_COMMITTER_NAME", "Owner")
        .env("GIT_COMMITTER_EMAIL", "owner@example.invalid")
        .output()
        .expect("bash runs");
    assert!(
        output.status.success(),
        "{line}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn an_agent_starts_at_head_when_nothing_is_uncommitted() {
    let world = World::new();
    let head = run(&world.repo, &["rev-parse", "HEAD"]).trim().to_owned();
    let started = world
        .start_from(&world.repo, Some("parser"))
        .expect("started");
    assert_eq!(
        started,
        Start {
            worktree: AgentWorktree::new(
                world.repo.to_str().expect("utf8"),
                "agents/parser",
                head,
                None
            ),
            untracked: None,
        }
    );
    let path = world.open(&started.worktree);
    assert_eq!(path, world.root().join("proj/agents/parser"));
    assert_eq!(read(&path, "README"), "hello\n");
    assert_eq!(run(&path, &["status", "--porcelain"]), "");
}

#[test]
fn an_agent_gets_what_the_owner_has_not_committed_and_the_owner_keeps_it() {
    let world = World::new();
    commit(&world.repo, "gone", "bye\n", "gone");
    commit(&world.repo, ".gitignore", ".env\n", "ignore");
    world.write("stashed", "s\n");
    run(&world.repo, &["add", "stashed"]);
    run(&world.repo, &["stash", "push", "--quiet"]);
    world.write("staged", "staged\n");
    run(&world.repo, &["add", "staged"]);
    world.write("staged", "staged, then edited\n");
    world.write("README", "edited\n");
    world.write("deep/new file", "untracked\n");
    world.write(".env", "SECRET\n");
    fs::remove_file(world.repo.join("gone")).expect("rm");
    let before = world.state();
    let head = run(&world.repo, &["rev-parse", "HEAD"]).trim().to_owned();

    let started = world
        .start_from(&world.repo.join("deep"), Some("parser"))
        .expect("started");
    assert_eq!(started.untracked, Some(1));
    assert_eq!(started.worktree.base.as_ref(), Some(&head));
    assert_eq!(
        run(
            &world.repo,
            &["rev-parse", &format!("{}^", started.worktree.start)]
        )
        .trim(),
        head
    );
    let path = world.open(&started.worktree);
    assert_eq!(read(&path, "staged"), "staged, then edited\n");
    assert_eq!(read(&path, "README"), "edited\n");
    assert_eq!(read(&path, "deep/new file"), "untracked\n");
    assert!(!path.join("gone").exists());
    assert!(!path.join(".env").exists());
    assert!(!path.join("stashed").exists());
    assert_eq!(run(&path, &["status", "--porcelain"]), "");
    assert_eq!(world.state(), before);
}

#[test]
fn a_checkout_without_an_index_is_copied_from_its_files() {
    let world = World::new();
    world.write("new", "n\n");
    fs::remove_file(world.repo.join(".git/index")).expect("rm");
    let held = world.start("parser");
    assert_eq!(read(&world.open(&held), "new"), "n\n");
    assert!(!world.repo.join(".git/index").exists());
}

#[test]
fn commits_after_head_are_taken_by_picking_them() {
    let world = World::new();
    let held = world.start("parser");
    let path = world.open(&held);
    commit(&path, "one", "1\n", "one");
    commit(&path, "two", "2\n", "two");
    let left = world.end(&held, false);
    let tip = run(&world.repo, &["rev-parse", "agents/parser"]);
    assert_eq!(
        left.facts,
        [
            "Its work is on branch agents/parser: 2 commits and 2 changed files.".to_owned(),
            format!(
                "To take only its work, run: git -c core.useReplaceRefs=false cherry-pick {}..{}",
                held.start,
                tip.trim()
            ),
        ]
    );
    assert_eq!(left.files, ["one", "two"]);
    assert!(path.exists(), "it stays for a follow-up");
    assert_eq!(world.end(&held, false), left, "it says the same again");

    fs::create_dir(world.repo.join("sub")).expect("mkdir");
    commit(&world.repo, "mine", "m\n", "meanwhile");
    take(&left, &world.repo.join("sub"));
    assert_eq!(read(&world.repo, "one"), "1\n");
    assert_eq!(read(&world.repo, "two"), "2\n");
    assert_eq!(read(&world.repo, "mine"), "m\n");
}

/// A ref can put one commit in the place of another, and an agent can write one.
#[test]
fn a_commit_put_in_the_place_of_the_work_is_not_taken() {
    for dirty in [false, true] {
        let world = World::new();
        if dirty {
            world.write("draft", "d\n");
        }
        let held = world.start("parser");
        let path = world.open(&held);
        commit(&path, "one", "1\n", "one");
        let left = world.end(&held, false);
        let tip = run(&path, &["rev-parse", "HEAD"]);
        commit(&path, "other", "o\n", "other");
        let other = run(&path, &["rev-parse", "HEAD"]);
        run(&path, &["replace", tip.trim(), other.trim()]);

        assert_eq!(left.files, ["one"]);
        take(&left, &world.repo);
        assert_eq!(read(&world.repo, "one"), "1\n");
        assert!(!world.repo.join("other").exists(), "{:?}", left.facts);
    }
}

/// The owner's own changes are in what the agent started from, so taking the branch
/// would take them twice. Settings that change what `git diff` prints change nothing.
#[test]
fn work_on_uncommitted_changes_is_taken_without_them() {
    let world = World::new();
    commit(&world.repo, "lines", "1\n2\n3\n4\n5\n6\n7\n8\n9\n", "lines");
    commit(&world.repo, "sub/kept", "k\n", "sub");
    for (key, value) in [
        ("diff.noprefix", "true"),
        ("diff.external", "/bin/false"),
        ("color.ui", "always"),
    ] {
        run(&world.repo, &["config", key, value]);
    }
    world.write("lines", "mine\n2\n3\n4\n5\n6\n7\n8\n9\n");
    world.write("draft", "d\n");
    let held = world.start("the parser");
    assert_eq!(held.branch, "agents/the-parser");
    let path = world.open(&held);
    put(&path, "lines", "mine\n2\n3\n4\n5\n6\n7\n8\nthe agent's\n");
    put(&path, "binary", "a\0b");
    fs::remove_file(path.join("sub/kept")).expect("rm");
    commit_all(&path);
    let left = world.end(&held, false);
    assert_eq!(left.files, ["binary", "lines", "sub/kept"]);

    put(&world.repo, "elsewhere/x", "x\n");
    take(&left, &world.repo.join("elsewhere"));
    assert_eq!(
        read(&world.repo, "lines"),
        "mine\n2\n3\n4\n5\n6\n7\n8\nthe agent's\n"
    );
    assert_eq!(read(&world.repo, "draft"), "d\n");
    assert_eq!(read(&world.repo, "binary"), "a\0b");
    assert!(!world.repo.join("sub/kept").exists());
    assert_eq!(
        run(&world.repo, &["-c", "color.ui=false", "status", "--short"]),
        " M lines\n D sub/kept\n?? binary\n?? draft\n?? elsewhere/\n",
        "it is left uncommitted beside the owner's"
    );
}

/// `cherry-pick` stops at a merge, so what a merged branch holds is taken as one
/// difference.
#[test]
fn merged_and_rewritten_work_is_taken_as_a_difference() {
    let world = World::new();
    let merged = world.start("merged");
    let path = world.open(&merged);
    run(&path, &["switch", "--quiet", "-c", "side"]);
    commit(&path, "side", "s\n", "side");
    run(&path, &["switch", "--quiet", "agents/merged"]);
    commit(&path, "main", "m\n", "main");
    run(&path, &["merge", "--quiet", "--no-edit", "side"]);
    let left = world.end(&merged, false);
    assert!(left.facts[1].contains("diff-tree"), "{:?}", left.facts);
    take(&left, &world.repo);
    assert_eq!(read(&world.repo, "side"), "s\n");

    let amended = world.start("amended");
    let path = world.open(&amended);
    put(&path, "README", "better\n");
    run(
        &path,
        &["commit", "--quiet", "-a", "--amend", "-m", "again"],
    );
    let left = world.end(&amended, false);
    assert!(left.facts[1].contains("diff-tree"), "{:?}", left.facts);
}

#[test]
fn work_that_cancels_out_has_nothing_to_take() {
    let world = World::new();
    let held = world.start("parser");
    let path = world.open(&held);
    commit(&path, "one", "1\n", "one");
    run(&path, &["revert", "--no-edit", "HEAD"]);
    assert_eq!(
        world.end(&held, false).facts,
        ["Its work is on branch agents/parser: 2 commits and 0 changed files."]
    );
}

#[test]
fn no_hook_of_the_repository_runs() {
    let world = World::new();
    let ran = world.base.join("ran");
    let hook = format!("#!/bin/sh\necho \"$0 $*\" >> '{}'\n", ran.display());
    for folder in [".git/hooks", ".husky"] {
        for name in [
            "pre-commit",
            "commit-msg",
            "prepare-commit-msg",
            "post-commit",
            "post-checkout",
            "post-index-change",
            "reference-transaction",
            "fsmonitor",
        ] {
            script(&world.repo.join(folder).join(name), &hook);
        }
    }
    let configured = world.base.join("configured");
    script(&configured, &hook);
    let configured = configured.to_str().expect("utf8");
    run(&world.repo, &["config", "hook.lint.command", configured]);
    for event in [
        "post-checkout",
        "reference-transaction",
        "post-index-change",
    ] {
        run(&world.repo, &["config", "--add", "hook.lint.event", event]);
    }
    for hooks in [".git/hooks", ".husky"] {
        run(&world.repo, &["config", "core.hooksPath", hooks]);
        run(
            &world.repo,
            &["config", "core.fsmonitor", &format!("{hooks}/fsmonitor")],
        );
        world.write("dirty", hooks);
        let _ = fs::remove_file(&ran);
        let held = world.start("parser");
        let path = world.open(&held);
        put(&path, "work", hooks);
        world.end(&held, false);
        world.end(&held, true);
        let forgotten = world.start("other");
        world.tree(&forgotten).forget(&sandboxed);
        assert!(!ran.exists(), "{hooks}: {}", read(&world.base, "ran"));
    }
}

#[test]
fn a_hook_that_cannot_be_turned_off_stops_the_start() {
    let world = World::new();
    run(&world.repo, &["config", "hook.a=b.command", "true"]);
    let refusal = world
        .start_from(&world.repo, Some("parser"))
        .expect_err("refused");
    assert!(refusal.problem.contains("hook.a=b"), "{refusal}");
    assert!(!world.has_branch("agents/*"));
}

/// The filter is a script of the project, which the model can write. It upper-cases
/// what is recorded and lower-cases what is written.
#[test]
fn a_filter_runs_in_the_sandbox_and_nowhere_else() {
    let world = World::new();
    let outside = world.base.join("outside");
    for (name, from, to) in [("clean", "a-z", "A-Z"), ("smudge", "A-Z", "a-z")] {
        script(
            &world.repo.join(name),
            &format!(
                "#!/bin/sh\n[ -n \"$IN_SANDBOX\" ] || echo \"{name} $(ps -o command= -p $PPID)\" >> '{}'\ntr {from} {to}\n",
                outside.display()
            ),
        );
        run(
            &world.repo,
            &[
                "config",
                &format!("filter.case.{name}"),
                &world.repo.join(name).to_string_lossy(),
            ],
        );
    }
    commit(
        &world.repo,
        ".gitattributes",
        "*.txt filter=case\n",
        "attrs",
    );
    commit(&world.repo, "old.txt", "old\n", "old");
    world.write("new.txt", "new\n");
    let _ = fs::remove_file(&outside);

    let held = world.start("parser");
    let blob = |at: &str| run(&world.repo, &["cat-file", "blob", at]);
    assert_eq!(blob(&format!("{}:new.txt", held.start)), "NEW\n");
    let path = world.open(&held);
    assert_eq!(read(&path, "old.txt"), "old\n");
    assert_eq!(read(&path, "new.txt"), "new\n");
    put(&path, "work.txt", "work\n");
    assert_eq!(world.uncommitted(&held), ["work.txt"]);
    assert!(!outside.exists(), "{}", read(&world.base, "outside"));
    sandboxed(&format!(
        "cd {} && git add --all && git -c user.name=A -c user.email=a@b commit -q -m work",
        quoted(&path.to_string_lossy())
    ))
    .expect("committed");
    let left = world.end(&held, false);
    assert_eq!(left.files, ["work.txt"]);
    assert_eq!(blob("agents/parser:work.txt"), "WORK\n");
    world.end(&held, true);
    assert!(!path.exists());
    assert!(!outside.exists(), "{}", read(&world.base, "outside"));
}

#[test]
fn an_agent_that_changed_nothing_leaves_nothing() {
    let world = World::new();
    world.write("dirty", "d\n");
    for retire in [false, true] {
        let held = world.start("parser");
        let path = world.open(&held);
        assert_eq!(world.end(&held, retire), Left::default());
        assert!(!path.exists());
        assert!(!world.has_branch("agents/*"));
        assert_eq!(world.end(&held, retire), Left::default(), "again");
    }
}

/// One stopped while it was queued never had a worktree.
#[test]
fn an_agent_that_never_worked_leaves_no_branch() {
    let world = World::new();
    let held = world.start("parser");
    assert_eq!(world.end(&held, false), Left::default());
    assert!(!world.has_branch("agents/*"));
}

#[test]
fn an_ignored_file_keeps_the_worktree_and_an_ignored_folder_does_not() {
    let world = World::new();
    commit(&world.repo, ".gitignore", "target/\n.env\n", "ignore");
    let kept = |path: &Path| {
        format!(
            "Its worktree for branch agents/{} stays at {}, because it holds a file that git \
             ignores.",
            path.file_name().expect("a name").to_string_lossy(),
            path.display()
        )
    };

    let held = world.start("built");
    let path = world.open(&held);
    put(&path, "target/debug/.env", "in the folder\n");
    put(&path, "crate/target/out", "o\n");
    assert_eq!(world.end(&held, false), Left::default());
    assert!(!path.exists());

    // Also when the folder it is in has nothing else.
    for at in [".env", "config/.env"] {
        let held = world.start("secret");
        let path = world.open(&held);
        put(&path, at, "SECRET\n");
        assert_eq!(world.end(&held, false).facts, [kept(&path)], "{at}");
        commit(&path, "work", "w\n", "work");
        let left = world.end(&held, true);
        assert_eq!(left.facts.last(), Some(&kept(&path)), "{at}");
        assert_eq!(read(&path, at), "SECRET\n");
        fs::remove_file(path.join(at)).expect("rm");
        assert_eq!(world.end(&held, true).facts.len(), 2);
        assert!(!path.exists());
    }
}

#[test]
fn the_end_of_the_session_takes_the_worktree_and_leaves_the_branch() {
    let world = World::new();
    let held = world.start("parser");
    let path = world.open(&held);
    commit(&path, "work", "w\n", "work");
    let left = world.end(&held, true);
    assert_eq!(left.files, ["work"]);
    assert!(!path.exists());
    assert_eq!(world.end(&held, true), left, "the branch still says it all");

    let again = world.open(&held);
    assert_eq!(again, path);
    assert_eq!(read(&again, "work"), "w\n", "it goes on from its branch");
}

/// An agent can start its own agents, from the worktree it works in.
#[test]
fn an_agent_of_an_agent_starts_from_that_ones_worktree() {
    let world = World::new();
    let above = world.start("parser");
    let path = world.open(&above);
    put(&path, "half", "done\n");
    let below = world
        .start_from(&path, Some("lexer"))
        .expect("started")
        .worktree;
    assert_eq!(Path::new(&below.source), path);
    let nested = world.open(&below);
    assert_eq!(nested, world.root().join("proj/agents/lexer"));
    commit(&nested, "lexer", "l\n", "lexer");
    let left = world.end(&below, true);
    assert_eq!(left.files, ["lexer"]);
    take(&left, &world.base);
    commit_all(&path);
    assert_eq!(world.end(&above, true).files, ["half", "lexer"]);
}

#[test]
fn what_an_agent_started_from_outlives_its_branch() {
    let world = World::new();
    world.write("draft", "the only copy\n");
    let held = world.start("parser");
    world.open(&held);
    world.end(&held, false);
    assert!(!world.has_branch("agents/*"));
    fs::remove_file(world.repo.join("draft")).expect("rm");
    run(&world.repo, &["reflog", "expire", "--expire=now", "--all"]);
    run(&world.repo, &["gc", "--quiet", "--prune=now"]);
    assert!(
        world.kept().starts_with(&format!("{} commit", held.start)),
        "{}",
        world.kept()
    );
    // Forgetting a second agent that asked for that name leaves the first one's start.
    world.write("draft", "another\n");
    let second = world.start("parser");
    assert_ne!(second.branch, held.branch);
    world.tree(&second).forget(&sandboxed);
    assert_eq!(world.kept().lines().count(), 1, "{}", world.kept());

    let path = world.open(&held);
    assert_eq!(read(&path, "draft"), "the only copy\n");
}

#[test]
fn a_deleted_session_lets_go_of_what_a_branch_a_tag_or_a_remote_has() {
    for holder in ["branch", "tag", "remote"] {
        let world = World::new();
        world.write("draft", "not committed\n");
        let held = world.start("parser");
        let holding = match holder {
            "branch" => format!("refs/heads/{}", held.branch),
            "tag" => "refs/tags/drafts".to_owned(),
            _ => "refs/remotes/origin/drafts".to_owned(),
        };
        // The agent's own branch is one that has the commit, until it is deleted.
        if holder != "branch" {
            run(&world.repo, &["update-ref", &holding, &held.start]);
            run(&world.repo, &["branch", "-D", &held.branch]);
        }
        let kept = let_go(&world.repo, &["ses_1"], &sandboxed).expect("git answers");
        assert_eq!(kept, []);
        assert_eq!(world.kept(), "", "{holder}");
        assert_eq!(
            run(&world.repo, &["rev-parse", &holding]).trim(),
            held.start
        );
    }
}

#[test]
fn a_deleted_session_keeps_the_only_copy_and_names_it() {
    let world = World::new();
    world.write("draft", "the only copy\n");
    let held = world.start("parser");
    world.write("draft", "more of it\n");
    let committed = world.start("lexer");
    run(&world.repo, &["branch", "-D", &held.branch]);
    let kept = let_go(&world.repo, &["ses_1"], &sandboxed).expect("git answers");
    assert_eq!(
        kept,
        [Kept {
            reference: "refs/servo/agents/ses_1/parser".to_owned(),
            only_copy: true,
        }]
    );
    assert_eq!(world.kept().lines().count(), 1, "{}", world.kept());
    assert!(world.has_branch(&committed.branch));
}

#[test]
fn the_command_that_deletes_a_kept_ref_deletes_it_and_does_nothing_else() {
    let world = World::new();
    world.write("draft", "the only copy\n");
    let held = world.start("parser");
    run(&world.repo, &["branch", "-D", &held.branch]);
    let odd = "refs/servo/agents/ses_1/a;touch${IFS}'ran'";
    run(&world.repo, &["update-ref", odd, &held.start]);
    for kept in let_go(&world.repo, &["ses_1"], &sandboxed).expect("git answers") {
        sandboxed(&format!(
            "cd {} && {}",
            quoted(&world.repo.to_string_lossy()),
            kept.deletion()
        ))
        .expect("deleted");
    }
    assert_eq!(world.kept(), "");
    assert!(!world.repo.join("ran").exists());
}

#[test]
fn what_is_held_for_a_deleted_session_goes_while_it_is_what_was_seen() {
    let world = World::new();
    world.write("draft", "the only copy\n");
    let agent = world.start("parser");
    run(&world.repo, &["branch", "-D", &agent.branch]);
    run(
        &world.repo,
        &["update-ref", "refs/servo/forks/ses_1/a", "HEAD"],
    );
    let refs = held(&world.repo, &["ses_1"]).expect("git answers");
    let seen: Vec<_> = refs
        .iter()
        .map(|held| (held.reference.as_str(), held.only_copy))
        .collect();
    assert_eq!(
        seen,
        [
            ("refs/servo/agents/ses_1/parser", true),
            ("refs/servo/forks/ses_1/a", false)
        ]
    );
    assert_eq!(held(&world.repo, &["ses_"]), Ok(Vec::new()));

    run(&world.repo, &["update-ref", &refs[0].reference, "HEAD"]);
    for held in refs.iter().chain([&refs[1]]) {
        let commit = &held.commit;
        let gone = let_go_of(&world.repo, &held.reference, commit, &sandboxed);
        assert_eq!(gone, Ok(()));
    }
    let left = held(&world.repo, &["ses_1"]).expect("git answers");
    assert_eq!(left.len(), 1, "it is at another commit now");
    assert_eq!(left[0].reference, refs[0].reference);
    let (reference, commit) = (&left[0].reference, &left[0].commit);
    assert!(let_go_of(&world.repo, reference, commit, &broken).is_err());
}

#[test]
fn a_worktree_says_what_would_be_lost_with_it() {
    let world = World::new();
    let agent = world.start("parser");
    let path = world.tree(&agent).attach(&sandboxed).expect("made");
    assert_eq!(
        holds(&path),
        Ok(Some("a lock on it")),
        "it is not filled yet"
    );
    world.tree(&agent).fill(&path, &sandboxed).expect("filled");
    world.tree(&agent).settle(&path).expect("ready");
    assert_eq!(holds(&path), Ok(None));
    assert_eq!(branch(&world.repo, &agent.branch), Ok(Branch::Merged));
    fs::write(path.join("work"), "w\n").expect("written");
    assert_eq!(holds(&path), Ok(Some("uncommitted work")));
    run(&path, &["add", "work"]);
    run(&path, &["commit", "-q", "-m", "work"]);
    assert_eq!(holds(&path), Ok(None));
    assert_eq!(branch(&world.repo, &agent.branch), Ok(Branch::Unmerged));
    drop_merged(&world.repo, &agent.branch, &sandboxed).expect("git answers");
    assert!(world.has_branch(&agent.branch));
    assert_eq!(branch(&world.repo, "main"), Ok(Branch::None));
}

/// `git update-ref` follows such a link unless it is told not to.
#[test]
fn a_ref_that_is_a_link_goes_without_what_it_leads_to() {
    let world = World::new();
    run(&world.repo, &["update-ref", "refs/stash", "HEAD"]);
    for (name, target) in [("a", "refs/heads/main"), ("b", "refs/stash")] {
        let link = format!("refs/servo/agents/ses_1/{name}");
        run(&world.repo, &["symbolic-ref", &link, target]);
    }
    let kept = let_go(&world.repo, &["ses_1"], &sandboxed).expect("git answers");
    assert_eq!(kept, []);
    assert_eq!(world.kept(), "");
    for target in ["refs/heads/main", "refs/stash"] {
        run(&world.repo, &["rev-parse", "--verify", target]);
    }

    let link = "refs/servo/agents/ses_1/a";
    run(&world.repo, &["symbolic-ref", link, "refs/stash"]);
    let kept = Kept {
        reference: link.to_owned(),
        only_copy: true,
    };
    let repo = quoted(&world.repo.to_string_lossy());
    sandboxed(&format!("cd {repo} && {}", kept.deletion())).expect("deleted");
    assert_eq!(world.kept(), "");
    run(&world.repo, &["rev-parse", "--verify", "refs/stash"]);
}

#[test]
fn more_refs_than_agents_leave_are_not_gone_through() {
    let world = World::new();
    let head = run(&world.repo, &["rev-parse", "HEAD"]);
    let packed: String = (0..=MOST_KEPT)
        .map(|n| format!("{} refs/servo/agents/ses_1/{n:04}\n", head.trim()))
        .collect();
    fs::write(world.repo.join(".git/packed-refs"), packed).expect("written");
    let refusal = let_go(&world.repo, &["ses_1"], &sandboxed).expect_err("too many");
    assert!(
        refusal.problem.contains("more than 500 refs are under"),
        "{refusal:?}"
    );
}

#[test]
fn a_deleted_session_leaves_the_refs_of_others_and_says_what_git_would_not_delete() {
    let world = World::new();
    world.start("parser");
    let let_go = |sessions: &[&str], refs| let_go(&world.repo, sessions, refs);
    // Not one whose id only starts the same.
    assert_eq!(let_go(&["ses_", "ses_2"], &sandboxed), Ok(Vec::new()));
    assert_eq!(world.kept().lines().count(), 1);
    let kept = let_go(&["ses_1"], &broken).expect("git answers");
    assert!(matches!(&kept[..], [kept] if !kept.only_copy), "{kept:?}");
    assert!(super::let_go(&world.base, &["ses_1"], &sandboxed).is_err());
}

#[test]
fn an_agent_is_not_started_where_there_is_nothing_whole_to_start_from() {
    let world = World::new();
    let refused = |source: &Path| {
        world
            .start_from(source, Some("parser"))
            .expect_err("refused")
            .problem
    };
    let plain = world.base.join("plain");
    fs::create_dir(&plain).expect("mkdir");
    assert!(refused(&plain).contains("is not in a git checkout"));
    let empty = world.base.join("empty");
    repository(&empty, true);
    assert!(refused(&empty).contains("has no commit to branch from"));

    run(&world.repo, &["switch", "--quiet", "-c", "side"]);
    commit(&world.repo, "README", "side\n", "side");
    run(&world.repo, &["switch", "--quiet", "main"]);
    commit(&world.repo, "README", "main\n", "main");
    for (what, begin, abort) in [
        ("a merge", ["merge", "side"], ["merge", "--abort"]),
        ("a rebase", ["rebase", "side"], ["rebase", "--abort"]),
    ] {
        let conflict = Command::new("git")
            .arg("-C")
            .arg(&world.repo)
            .args(begin)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_COMMITTER_NAME", "T")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .output()
            .expect("git runs");
        assert!(!conflict.status.success(), "{what} conflicts");
        assert!(
            refused(&world.repo).contains(&format!("is in the middle of {what}")),
            "{what}"
        );
        run(&world.repo, &abort);
    }
    assert!(!world.has_branch("agents/*"));
}

#[test]
fn changes_that_cannot_be_copied_stop_the_start_and_leave_nothing() {
    let world = World::new();
    world.write("dirty", "d\n");
    let refusal = start(
        &world.repo,
        &world.root(),
        Owner::Agent(Some("parser")),
        "ses_1",
        Scratch {
            dir: &world.base,
            unread: &|_| false,
        },
        Sandboxes {
            files: &broken,
            refs: &sandboxed,
        },
    )
    .expect_err("refused");
    assert_eq!(
        refusal.problem,
        "the uncommitted changes could not be copied: no space left on device"
    );
    assert!(!world.has_branch("agents/*"));
    assert_eq!(world.kept(), "");

    // A name git does not take for the ref that keeps the start.
    let scratch = tempfile::tempdir().expect("scratch");
    start(
        &world.repo,
        &world.root(),
        Owner::Agent(Some("parser")),
        "not..a ref",
        Scratch {
            dir: scratch.path(),
            unread: &|_| false,
        },
        Sandboxes {
            files: &sandboxed,
            refs: &sandboxed,
        },
    )
    .expect_err("refused");
    assert!(!world.has_branch("agents/*"));
}

/// Commands can write below `refs` and `logs`, so they can put a link there. Only the
/// sandbox may follow it, and here it stands for one that will not.
#[test]
fn a_link_among_the_refs_is_only_ever_followed_in_the_sandbox() {
    let world = World::new();
    world.write("dirty", "d\n");
    let theirs = world.base.join("theirs");
    fs::write(&theirs, "").expect("write");
    let logs = world.repo.join(".git/logs/refs/heads/agents");
    fs::create_dir_all(&logs).expect("mkdir");
    std::os::unix::fs::symlink(&theirs, logs.join("parser")).expect("link");
    let scratch = tempfile::tempdir().expect("scratch");
    let refusal = start(
        &world.repo,
        &world.root(),
        Owner::Agent(Some("parser")),
        "ses_1",
        Scratch {
            dir: scratch.path(),
            unread: &|_| false,
        },
        Sandboxes {
            files: &sandboxed,
            refs: &broken,
        },
    )
    .expect_err("refused");
    assert_eq!(refusal.problem, "no space left on device");
    assert_eq!(fs::read(&theirs).expect("read"), b"");
    assert_eq!(world.kept(), "");

    fs::remove_file(logs.join("parser")).expect("rm");
    let held = world.start("parser");
    let path = world.open(&held);
    put(&path, "work", "w\n");
    let before = run(&world.repo, &["for-each-ref"]);
    let tree = world.tree(&held);
    for looking in [
        None,
        Some((
            Scratch {
                dir: scratch.path(),
                unread: &|_| false,
            },
            &broken as Sandbox<'_>,
        )),
    ] {
        let left = tree.end(looking, &broken, true, false).expect("ended");
        assert!(left.facts[0].contains(UNREADABLE), "{:?}", left.facts);
        assert_eq!(read(&path, "work"), "w\n");
    }
    tree.forget(&broken);
    assert_eq!(run(&world.repo, &["for-each-ref"]), before);
}

#[test]
fn a_worktree_is_not_recorded_through_a_link() {
    let world = World::new();
    let held = world.start("parser");
    let theirs = world.base.join("theirs");
    fs::create_dir(&theirs).expect("mkdir");
    std::os::unix::fs::symlink(&theirs, world.repo.join(".git/worktrees")).expect("link");
    let refusal = world.tree(&held).attach(&sandboxed).expect_err("refused");
    assert!(refusal.problem.contains("is a link"), "{refusal:?}");
    assert_eq!(fs::read_dir(&theirs).expect("read").count(), 0);
}

/// What fetches a missing object can be a program that the project names.
#[test]
fn a_missing_object_is_not_fetched() {
    let world = World::new();
    let ran = world.base.join("ran");
    script(
        &world.base.join("fetch.sh"),
        &format!("#!/bin/sh\ntouch '{}'\n", ran.display()),
    );
    let url = format!("ext::sh {}", world.base.join("fetch.sh").display());
    for (key, value) in [
        ("remote.x.promisor", "true"),
        ("remote.x.url", &url),
        ("protocol.ext.allow", "always"),
    ] {
        run(&world.repo, &["config", key, value]);
    }
    let blob = run(&world.repo, &["rev-parse", "HEAD:README"]);
    let (folder, file) = blob.trim().split_at(2);
    fs::remove_file(world.repo.join(".git/objects").join(folder).join(file)).expect("rm");
    let repo = Repo::at(&world.repo).expect("a repository");
    repo.git(&["cat-file", "blob", blob.trim()])
        .expect_err("it is gone");
    assert!(!ran.exists());
}

/// A tag of the branch's name is what git takes the name for.
#[test]
fn the_command_takes_the_work_it_was_printed_for() {
    let world = World::new();
    let held = world.start("parser");
    let path = world.open(&held);
    commit(&path, "work", "w\n", "work");
    let left = world.end(&held, false);
    commit(&path, "later", "l\n", "after it was reported");
    run(&path, &["tag", "agents/parser"]);
    take(&left, &world.repo);
    assert_eq!(read(&world.repo, "work"), "w\n");
    assert!(!world.repo.join("later").exists());
}

#[test]
fn a_taken_name_gets_a_number_and_what_has_it_is_left_alone() {
    let world = World::new();
    run(&world.repo, &["branch", "agents/parser"]);
    run(&world.repo, &["branch", "agents/parser-2/deeper"]);
    fs::create_dir_all(world.root().join("proj/agents/parser-3")).expect("mkdir");
    let held = world.start("parser");
    assert_eq!(held.branch, "agents/parser-4");
    world.open(&held);
    world.end(&held, false);
    assert!(world.has_branch("agents/parser"));
    assert!(world.has_branch("agents/parser-2/deeper"));
    assert!(!world.has_branch("agents/parser-4"));
}

/// A session that ends retires every agent it ever had, and one it had may be continued.
/// Both go by the name of the branch, which was gone when the second agent started.
#[test]
fn an_agent_that_is_done_does_not_take_the_worktree_of_a_later_one_of_its_name() {
    let world = World::new();
    let first = world.start("fixer");
    world.open(&first);
    world.end(&first, false);
    assert!(!world.has_branch("agents/*"));

    let second = world.start("fixer");
    let path = world.open(&second);
    put(&path, "half", "done\n");
    world.end(&first, true);
    assert_eq!(read(&path, "half"), "done\n");
    assert_eq!(run(&path, &["status", "--porcelain"]), "?? half\n");
    assert!(world.has_branch(&second.branch));

    assert_ne!(world.open(&first), path);
    // The owner may be done with a branch before its session is.
    commit_all(&path);
    world.end(&second, true);
    run(&world.repo, &["branch", "-D", &second.branch]);
    let third = world.start("fixer");
    assert_eq!(third.branch, "agents/fixer-3");
}

/// The owner used the name once it was free, and at the very commit the agent started
/// from, so only who made the branch tells the two apart.
#[test]
fn a_branch_the_owner_made_later_is_not_deleted() {
    let world = World::new();
    let held = world.start("parser");
    world.end(&held, false);
    run(
        &world.repo,
        &["branch", "--create-reflog", "agents/parser", "HEAD"],
    );
    world.end(&held, false);
    world.tree(&held).forget(&sandboxed);
    assert!(world.has_branch("agents/parser"));
}

/// A person's worktree goes where an agent's does once the name is free, and the session
/// that had the agent still cleans up after it.
#[test]
fn a_worktree_a_person_made_later_is_left_alone() {
    let world = World::new();
    let held = world.start("parser");
    let path = world.open(&held);
    world.end(&held, false);
    assert!(!path.exists(), "it did nothing");

    let theirs = add(&world.repo, &world.root(), Some("parser"), FOLDER).expect("a free name");
    assert_eq!((&theirs.path, &*theirs.branch), (&path, &*held.branch));
    put(&path, "half", "done\n");
    assert_eq!(world.tree(&held).path(), None, "the agent has none");
    assert_eq!(world.end(&held, true), Left::default());
    assert_eq!(run(&path, &["status", "--porcelain"]), "?? half\n");

    let refused = world.tree(&held).attach(&sandboxed).expect_err("in use");
    assert!(refused.problem.contains("is checked out in"), "{refused}");

    // Their branch outlives their worktree when it holds work.
    run(&path, &["add", "half"]);
    run(&path, &["commit", "--quiet", "-m", "theirs"]);
    remove(&world.repo, &path, false).expect("removed");
    let refused = world.tree(&held).attach(&sandboxed).expect_err("theirs");
    assert!(
        refused.problem.contains("not this agent's branch"),
        "{refused}"
    );
    assert_eq!(world.end(&held, true), Left::default());
    world.tree(&held).forget(&sandboxed);
    assert!(world.has_branch("agents/parser"));
}

#[test]
fn a_name_the_owners_branches_leave_no_room_for_is_refused() {
    let world = World::new();
    run(&world.repo, &["branch", "agents"]);
    let refusal = world
        .start_from(&world.repo, Some("parser"))
        .expect_err("refused");
    assert!(refusal.problem.contains("agents"), "{refusal}");

    let other = World::new();
    add(&other.repo, &other.root(), Some(FOLDER), "").expect("a free name");
    let refusal = other
        .start_from(&other.repo, Some("parser"))
        .expect_err("refused");
    assert!(refusal.problem.contains("is a worktree"), "{refusal}");
}

#[test]
fn an_agent_without_a_usable_label_gets_a_drawn_name() {
    let world = World::new();
    for label in [None, Some("..."), Some("")] {
        let held = world
            .start_from(&world.repo, label)
            .expect("started")
            .worktree;
        let leaf = held.branch.strip_prefix("agents/").expect("a prefix");
        assert_eq!(leaf.split('-').count(), 3, "{leaf}");
    }
}

#[test]
fn a_label_becomes_one_part_of_a_branch() {
    for (label, expected) in [
        ("parser", "parser"),
        ("Fix the Parser!", "fix-the-parser"),
        ("a/../b.lock", "a-b-lock"),
        ("--_x_--", "x"),
        ("sn_ke", "sn_ke"),
        ("\u{fc}ber", "ber"),
        ("\n\n", ""),
    ] {
        assert_eq!(slug(label), expected, "{label:?}");
    }
    let long = slug(&"ab ".repeat(40));
    assert!(long.len() <= MAX_NAME - 8 && !long.ends_with('-'), "{long}");
}

#[test]
fn a_word_with_anything_special_in_it_is_quoted() {
    for (text, expected) in [
        ("/a/b-c_d.e", "/a/b-c_d.e"),
        ("/a b", "'/a b'"),
        ("it's", r"'it'\''s'"),
        ("~", "'~'"),
        ("$(x)", "'$(x)'"),
        ("", "''"),
    ] {
        assert_eq!(quoted(text), expected);
    }
}

#[test]
fn a_checkout_whose_path_needs_quotes_still_gives_a_command_that_works() {
    let world = World::new();
    let repo = world.base.join("it's a $HOME");
    repository(&repo, false);
    put(&repo, "draft", "d\n");
    let held = world
        .start_from(&repo, Some("parser"))
        .expect("started")
        .worktree;
    let path = world.open(&held);
    commit(&path, "work", "w\n", "work");
    take(&world.end(&held, true), &world.base);
    assert_eq!(read(&repo, "work"), "w\n");
}

#[test]
fn forgetting_an_agent_takes_back_all_that_was_made_for_it() {
    let world = World::new();
    world.write("dirty", "d\n");
    let held = world.start("parser");
    assert!(world.has_branch("agents/parser"));
    assert_ne!(world.kept(), "");
    world.tree(&held).forget(&sandboxed);
    assert!(!world.has_branch("agents/*"));
    assert_eq!(world.kept(), "");
}

/// What is missing from a worktree that was being filled when Servo died was never
/// deleted by anyone.
#[test]
fn a_worktree_that_was_never_filled_is_not_the_agents_work() {
    let world = World::new();
    let held = world.start("parser");
    let half = world.tree(&held).attach(&sandboxed).expect("attached");
    assert_eq!(world.tree(&held).path(), None);
    assert_eq!(read(&world.open(&held), "README"), "hello\n");
    world.end(&held, false);

    let held = world.start("parser");
    world.tree(&held).attach(&sandboxed).expect("attached");
    assert_eq!(world.end(&held, false), Left::default());
    assert!(!half.exists());
    assert!(!world.has_branch("agents/*"));
}

#[test]
fn files_that_cannot_be_written_are_said_with_the_reason() {
    let world = World::new();
    let held = world.start("parser");
    let tree = world.tree(&held);
    let path = tree.attach(&sandboxed).expect("attached");
    assert_eq!(
        tree.fill(&path, &broken).expect_err("broken").problem,
        "the files of the worktree could not be written: no space left on device"
    );
    tree.take_down(&path).expect("taken down");
    assert!(!path.exists());
    assert!(world.has_branch("agents/parser"));
}

#[test]
fn a_worktree_deleted_by_hand_is_made_again() {
    let world = World::new();
    let held = world.start("parser");
    let path = world.open(&held);
    commit(&path, "work", "w\n", "work");
    fs::remove_dir_all(&path).expect("rm");
    assert_eq!(world.end(&held, false).files, ["work"]);
    assert_eq!(read(&world.open(&held), "work"), "w\n");
}

#[test]
fn a_branch_checked_out_by_the_owner_is_not_taken_from_them() {
    let world = World::new();
    let held = world.start("parser");
    run(&world.repo, &["switch", "--quiet", "agents/parser"]);
    let refusal = world.tree(&held).attach(&sandboxed).expect_err("refused");
    assert_eq!(refusal.blocked_by_worktree(), Some(world.repo.as_path()));
    world.write("mine", "m\n");
    assert_eq!(world.end(&held, true), Left::default());
    assert!(world.has_branch("agents/parser"), "it is in use");
    assert_eq!(
        run(&world.repo, &["status", "--porcelain"]),
        "?? mine\n",
        "the owner's changes are not the agent's"
    );
}

#[test]
fn a_worktree_is_found_after_the_root_moved() {
    let world = World::new();
    let held = world.start("parser");
    let path = world.open(&held);
    commit(&path, "work", "w\n", "work");
    for root in [None, Some(world.base.join("other"))] {
        let tree = Tree::find(&held, root.as_deref())
            .expect("git answers")
            .expect("the checkout is there");
        assert_eq!(tree.path(), Some(path.as_path()));
    }
    let gone = AgentWorktree::new(
        world.base.join("gone").to_str().expect("utf8"),
        "agents/parser",
        held.start.clone(),
        None,
    );
    assert!(Tree::find(&gone, None).expect("no error").is_none());
    world.end(&held, true);
    let nowhere = Tree::find(&held, None)
        .expect("git answers")
        .expect("there");
    assert!(nowhere.attach(&sandboxed).is_err());
}

/// A checkout further up is some other repository, whose branches are not ours.
#[test]
fn a_repository_around_a_checkout_that_is_gone_is_not_used() {
    let world = World::new();
    let head = run(&world.repo, &["rev-parse", "HEAD"]).trim().to_owned();
    let held = AgentWorktree::new(
        world.repo.join("nested").to_str().expect("utf8"),
        "agents/parser",
        head,
        None,
    );
    fs::create_dir(world.repo.join("nested")).expect("mkdir");
    assert!(Tree::find(&held, None).expect("no error").is_none());
}

/// The agent commits its work and nobody else does. What it leaves stays where it is, and
/// the session that started it is told.
#[test]
fn work_that_is_not_committed_is_named_and_left_as_it_is() {
    let world = World::new();
    commit(&world.repo, "old", "o\n", "old");
    let held = world.start("parser");
    assert_eq!(world.uncommitted(&held), [""; 0], "there is no worktree");
    let path = world.open(&held);
    assert_eq!(world.uncommitted(&held), [""; 0]);
    commit(&path, "done", "d\n", "done");
    put(&path, "draft", "d\n");
    put(&path, "staged", "s\n");
    run(&path, &["add", "staged"]);
    fs::remove_file(path.join("old")).expect("rm");
    let before = (
        run(&path, &["status", "--porcelain"]),
        run(&world.repo, &["for-each-ref"]),
        run(&world.repo, &["count-objects"]),
    );
    let names = ["draft", "old", "staged"];
    assert_eq!(world.uncommitted(&held), names);
    for retire in [false, true] {
        let left = world.end(&held, retire);
        assert_eq!(left.files, ["done"]);
        assert_eq!(left.uncommitted, names);
        assert_eq!(left.facts.len(), 3, "{:?}", left.facts);
        assert_eq!(
            left.facts[2],
            format!(
                "Its worktree for branch agents/parser stays at {}, because it has 3 files that \
                 are not committed.",
                path.display()
            )
        );
    }
    let after = (
        run(&path, &["status", "--porcelain"]),
        run(&world.repo, &["for-each-ref"]),
        run(&world.repo, &["count-objects"]),
    );
    assert_eq!(after, before);
    assert_eq!(
        world.tree(&held).path(),
        Some(path.as_path()),
        "a message to it goes on there"
    );

    commit_all(&path);
    assert_eq!(world.end(&held, true).uncommitted, [""; 0]);
    assert!(!path.exists());
}

#[test]
fn a_worktree_with_something_to_lose_stays() {
    let world = World::new();
    let stays = |name: &str, why: &str, leave: &dyn Fn(&Path)| {
        let held = world.start(name);
        let path = world.open(&held);
        leave(&path);
        let left = world.end(&held, true);
        assert_eq!(
            left.facts.last(),
            Some(&format!(
                "Its worktree for branch {} stays at {}, because it {why}.",
                held.branch,
                path.display()
            ))
        );
        assert!(path.exists(), "{why}");
        assert!(world.has_branch(&held.branch), "{why}");
    };
    stays("detached", OFF_BRANCH, &|path| {
        run(path, &["switch", "--quiet", "--detach"]);
        put(path, "work", "w\n");
    });
    stays("moved", OFF_BRANCH, &|path| {
        run(path, &["switch", "--quiet", "-c", "elsewhere"]);
    });
    stays("nested", NESTED, &|path| {
        repository(&path.join("vendor/lib"), false);
        commit_all(path);
    });
    stays("added", "has 1 file that is not committed", &|path| {
        repository(&path.join("vendor/lib"), false);
    });
    stays("locked", STUCK, &|path| {
        run(path, &["worktree", "lock", "."]);
    });
    stays("held", "has 1 file that is not committed", &|path| {
        put(path, "work", "w\n");
        let checkout = Checkout::detect(path).expect("a checkout");
        fs::write(checkout.git_dir.join("index.lock"), "").expect("lock");
    });
    stays("merging", UNFINISHED, &|path| {
        run(path, &["switch", "--quiet", "-c", "merging-side"]);
        commit(path, "side", "s\n", "side");
        run(path, &["switch", "--quiet", "agents/merging"]);
        commit(path, "main", "m\n", "main");
        run(path, &["merge", "--quiet", "--no-commit", "merging-side"]);
    });
    stays("broken", UNREADABLE, &|path| {
        fs::write(path.join(".git"), "gitdir: /nowhere\n").expect("write");
    });
}

/// The sandbox refuses these names whoever asks, so they are there before it is asked.
#[test]
fn files_the_sandbox_protects_are_written_before_it_runs() {
    let world = World::new();
    commit(&world.repo, "plain", "p\n", "plain");
    commit(&world.repo, "a/.servo.json", "{}\n", "config");
    commit(&world.repo, ".zed/settings.json", "{}\n", "editor");
    commit(&world.repo, "b/.zed/tasks.json", "[]\n", "tasks");
    commit(&world.repo, ".cursor/mcp.json", "{}\n", "servers");
    commit(&world.repo, ".cursor/rules/a.mdc", "r\n", "rules");
    std::os::unix::fs::symlink("a/.servo.json", world.repo.join(".servo.json")).expect("link");
    script(
        &world.repo.join("fixtures/bare.git/hooks/pre-push"),
        "#!/bin/sh\n",
    );
    put(&world.repo, "fixtures/bare.git/blob", "\u{0}\u{1}");
    repository(&world.repo.join("sub.git"), false);
    run(&world.repo, &["add", "."]);
    run(&world.repo, &["commit", "--quiet", "-m", "protected"]);
    let held = world.start("parser");
    let tree = world.tree(&held);
    let path = tree.attach(&sandboxed).expect("attached");
    tree.fill(&path, &|line| {
        assert!(!path.join("plain").exists());
        assert_eq!(read(&path, "a/.servo.json"), "{}\n");
        assert_eq!(read(&path, ".zed/settings.json"), "{}\n");
        assert_eq!(read(&path, ".cursor/mcp.json"), "{}\n");
        assert!(!path.join(".cursor/rules").exists());
        // A command could not make the folder.
        assert_eq!(read(&path, "b/.zed/tasks.json"), "[]\n");
        assert_eq!(
            fs::read_link(path.join(".servo.json")).expect("a link"),
            Path::new("a/.servo.json")
        );
        assert_eq!(read(&path, "fixtures/bare.git/blob"), "\u{0}\u{1}");
        let hook = fs::metadata(path.join("fixtures/bare.git/hooks/pre-push")).expect("hook");
        assert_ne!(hook.permissions().mode() & 0o100, 0);
        assert!(path.join("sub.git").is_dir());
        sandboxed(line)
    })
    .expect("filled");
    tree.settle(&path).expect("settled");
    assert_eq!(read(&path, "plain"), "p\n");
    assert_eq!(run(&path, &["status", "--porcelain"]), "");
}

/// Git reads a file again that is as new as the index, so one nobody may read has to be
/// left as the index has it.
#[test]
fn an_unchanged_file_nobody_may_read_is_copied_as_git_has_it() {
    let world = World::new();
    // A mode stands for what a sandbox refuses, and must not look like a change.
    run(&world.repo, &["config", "core.fileMode", "false"]);
    run(&world.repo, &["config", "core.trustctime", "false"]);
    commit(&world.repo, "secrets/kept", "k\n", "kept");
    commit(&world.repo, "secrets/gone", "g\n", "gone");
    let kept = world.repo.join("secrets/kept");
    // The index is as old as the file, so this does not depend on the clock.
    let then = fs::metadata(&kept)
        .and_then(|file| file.modified())
        .expect("dated");
    fs::File::open(world.repo.join(".git/index"))
        .and_then(|index| index.set_modified(then))
        .expect("dated");
    let mode = |mode| fs::set_permissions(&kept, fs::Permissions::from_mode(mode)).expect("mode");
    mode(0o000);
    fs::remove_file(world.repo.join("secrets/gone")).expect("rm");
    world.write("draft", "d\n");
    let unread = |file: &Path| file.starts_with(world.repo.join("secrets"));
    let start = || {
        let scratch = tempfile::tempdir().expect("scratch");
        start(
            &world.repo,
            &world.root(),
            Owner::Agent(Some("parser")),
            "ses_1",
            Scratch {
                dir: scratch.path(),
                unread: &unread,
            },
            Sandboxes {
                files: &sandboxed,
                refs: &sandboxed,
            },
        )
    };

    let branch = start().expect("started").worktree.branch;
    let of = |name: &str| run(&world.repo, &["show", &format!("{branch}:{name}")]);
    assert_eq!(of("secrets/kept"), "k\n");
    assert_eq!(of("draft"), "d\n");
    let listed = run(
        &world.repo,
        &["ls-tree", "--name-only", &branch, "secrets/"],
    );
    assert_eq!(listed, "secrets/kept\n", "what was removed stays removed");

    mode(0o600);
    fs::write(&kept, "changed\n").expect("write");
    mode(0o000);
    let refusal = start().expect_err("it cannot be read");
    assert!(refusal.problem.contains("secrets/kept"), "{refusal:?}");
}

/// Git takes a file it cannot read for a changed one, when the file is as new as the
/// index.
#[test]
fn a_file_nobody_may_read_does_not_look_changed_once_the_index_is_steady() {
    let world = World::new();
    commit(&world.repo, "secret", "s\n", "secret");
    commit(&world.repo, "plain", "p\n", "plain");
    let held = world.start("parser");
    let tree = world.tree(&held);
    let path = tree.attach(&sandboxed).expect("attached");
    tree.fill(&path, &sandboxed).expect("filled");

    let ran = std::cell::Cell::new(0);
    let counted = |line: &str| {
        ran.set(ran.get() + 1);
        sandboxed(line)
    };
    tree.steady(&path, &|_| false, &counted)
        .expect("nothing to do");
    assert_eq!(ran.get(), 0);
    tree.steady(&path, &|file| file.ends_with("secret"), &counted)
        .expect("steady");
    assert_eq!(ran.get(), 1);

    // What a sandbox refuses leaves the file as it is, and a mode does not.
    run(&path, &["config", "core.fileMode", "false"]);
    run(&path, &["config", "core.trustctime", "false"]);
    let secret = path.join("secret");
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o000)).expect("mode");
    put(&path, "work", "w\n");
    run(&path, &["add", "--all"]);
    assert_eq!(run(&path, &["diff", "--cached", "--name-only"]), "work\n");
    tree.steady(&path, &|_| true, &|_| Err("no".to_owned()))
        .expect_err("refused");
}

/// A branch is a thing a command can move, so what it leads to may be made to look like
/// a path out of the worktree.
#[test]
fn a_commit_with_a_path_out_of_the_worktree_is_refused() {
    let world = World::new();
    let held = world.start("parser");
    let blob = run(&world.repo, &["rev-parse", "HEAD:README"]);
    let make = |entry: String| {
        let output = Command::new("bash")
            .args([
                "-c",
                "printf \"$1\" | git -C \"$2\" mktree",
                "bash",
                &entry,
                &world.repo.to_string_lossy(),
            ])
            .output()
            .expect("bash runs");
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    };
    let inner = make(format!("100644 blob {}\\t.servo.json\\n", blob.trim()));
    let outer = make(format!("040000 tree {inner}\\t..\\n"));
    let commit = run(&world.repo, &["commit-tree", &outer, "-m", "x"]);
    run(
        &world.repo,
        &["update-ref", "refs/heads/agents/parser", commit.trim()],
    );
    let tree = world.tree(&held);
    let path = tree.attach(&sandboxed).expect("attached");
    tree.fill(&path, &sandboxed).expect_err("refused");
    assert!(!path.with_file_name(".servo.json").exists());
}

#[test]
fn a_person_git_does_not_know_can_run_agents() {
    let world = World::new();
    run(&world.repo, &["config", "user.name", ""]);
    world.write("dirty", "d\n");
    let held = world.start("parser");
    assert_eq!(
        run(
            &world.repo,
            &["log", "-1", "--format=%an <%ae>", &held.start]
        ),
        "Servo <servo@localhost>\n"
    );
}

#[test]
fn a_file_the_worktree_will_not_have_is_named() {
    let world = World::new();
    commit(&world.repo, ".gitignore", ".local\nlink\n", "ignore");
    commit(&world.repo, "skills/a/SKILL.md", "a\n", "skill");
    put(&world.repo, ".local/SKILL.md", "l\n");
    fs::create_dir(world.repo.join(".claude")).expect("mkdir");
    std::os::unix::fs::symlink("../skills", world.repo.join(".claude/skills")).expect("link");
    std::os::unix::fs::symlink("skills", world.repo.join("link")).expect("link");
    std::os::unix::fs::symlink(".local", world.repo.join("local")).expect("link");
    let held = world.start("parser");
    let files = [
        ".claude/skills/a/SKILL.md",
        ".local/SKILL.md",
        "link/a/SKILL.md",
        "local/SKILL.md",
        "skills/a/SKILL.md",
    ];
    assert_eq!(
        world.tree(&held).left_out(&files).expect("git answers"),
        [".local/SKILL.md", "link/a/SKILL.md", "local/SKILL.md"]
    );
    // More than git is asked about at once.
    let mut many = vec!["skills/a/SKILL.md"; 600];
    many.insert(0, ".local/SKILL.md");
    many.push("local/SKILL.md");
    assert_eq!(
        world.tree(&held).left_out(&many).expect("git answers"),
        [".local/SKILL.md", "local/SKILL.md"]
    );
    assert_eq!(
        world.tree(&held).left_out(&[]).expect("nothing asked"),
        Vec::<&str>::new()
    );
}

/// The worktree of the fork `ses_1`, and where it is.
fn forked(world: &World) -> (AgentWorktree, PathBuf) {
    let scratch = tempfile::tempdir().expect("scratch");
    let held = start(
        &world.repo,
        &world.root(),
        Owner::Fork("agents", None),
        "ses_1",
        Scratch {
            dir: scratch.path(),
            unread: &|_| false,
        },
        RUN,
    )
    .expect("started")
    .worktree;
    let tree = Tree::of_fork(&held, Some(&world.root()), "ses_1")
        .expect("git answers")
        .expect("the checkout is there");
    let path = made(&tree);
    drop(tree);
    (held, path)
}

const RUN: Sandboxes<'static> = Sandboxes {
    files: &sandboxed,
    refs: &sandboxed,
};

fn made(tree: &Tree<'_>) -> PathBuf {
    let path = tree.attach(&sandboxed).expect("attached");
    tree.fill(&path, &sandboxed).expect("filled");
    tree.settle(&path).expect("settled");
    path
}

fn fork_tree<'a>(held: &'a AgentWorktree, place: &Path) -> Tree<'a> {
    Tree::of_fork(held, None, "ses_1")
        .expect("git answers")
        .expect("the checkout is there")
        .at(place)
}

/// It goes with its branch and with what marks that, what it started from stays, and it is
/// made again from that where it was.
#[test]
fn an_unused_worktree_of_a_fork_goes_and_is_made_again() {
    let world = World::new();
    world.write("dirty", "mine\n");
    let (held, path) = forked(&world);
    let state = world.state();
    let marked = || super::super::is_servo_branch(&world.repo, &held.branch).expect("git answers");
    assert!(marked());

    assert_eq!(fork_tree(&held, &path).end_unused(RUN), Ok(true));
    assert!(!path.exists());
    assert!(!world.has_branch(&held.branch));
    assert!(!marked());
    assert!(world.kept().contains("refs/servo/forks/ses_1/start"));
    assert_eq!(fork_tree(&held, &path).end_unused(RUN), Ok(false), "gone");

    assert_eq!(made(&fork_tree(&held, &path)), path);
    assert_eq!(
        fs::read_to_string(path.join("dirty")).expect("a file"),
        "mine\n"
    );
    assert!(marked(), "its branch is Servo's again");
    assert_eq!(world.state(), state);

    fork_tree(&held, &path).forget(&sandboxed);
    assert!(world.has_branch(&held.branch), "it is checked out");
    assert_eq!(world.kept(), "");
}

/// A person who takes the name of a branch that went has it.
#[test]
fn a_fork_does_not_take_a_branch_of_its_name_that_is_not_its_own() {
    let world = World::new();
    let (held, path) = forked(&world);
    assert_eq!(fork_tree(&held, &path).end_unused(RUN), Ok(true));
    run(&world.repo, &["branch", &held.branch]);
    let refusal = fork_tree(&held, &path)
        .attach(&sandboxed)
        .expect_err("it is somebody's");
    assert!(
        refusal.to_string().contains("not this fork's branch"),
        "{refusal}"
    );
}

/// Whatever git cannot answer for keeps it.
#[test]
fn a_worktree_of_a_fork_that_cannot_be_judged_stays() {
    let world = World::new();
    let (held, path) = forked(&world);
    let tree = || fork_tree(&held, &path);
    tree()
        .end_unused(Sandboxes {
            files: &broken,
            refs: &sandboxed,
        })
        .expect_err("git could not look");
    assert!(path.exists());

    run(&path, &["checkout", "--quiet", "--detach"]);
    assert_eq!(tree().end_unused(RUN), Ok(false), "off its branch");
    run(&path, &["checkout", "--quiet", &held.branch]);

    let git_dir = Checkout::detect(&path).expect("a checkout").git_dir;
    let head = run(&path, &["rev-parse", "HEAD"]);
    fs::write(git_dir.join("MERGE_HEAD"), head).expect("write");
    assert_eq!(tree().end_unused(RUN), Ok(false), "in a merge");
    fs::remove_file(git_dir.join("MERGE_HEAD")).expect("removed");
    assert_eq!(tree().end_unused(RUN), Ok(true));
}

/// Uncommitted work a fork started from can be the only copy when its session is deleted.
#[test]
fn a_deleted_fork_lets_go_of_a_start_that_is_kept_elsewhere() {
    let world = World::new();
    world.write("dirty", "mine\n");
    let (held, path) = forked(&world);
    assert_eq!(fork_tree(&held, &path).end_unused(RUN), Ok(true));
    let kept = let_go(&world.repo, &["ses_1"], &sandboxed).expect("git answers");
    assert_eq!(kept.len(), 1);
    assert!(kept[0].only_copy);
    run(&world.repo, &["branch", "saved", &held.start]);
    assert_eq!(let_go(&world.repo, &["ses_1"], &sandboxed), Ok(Vec::new()));
    assert_eq!(world.kept(), "");
}

/// A root inside the checkout is one a command can write, links and all.
#[test]
fn a_link_on_the_way_to_a_worktree_is_refused() {
    let world = World::new();
    let held = world.start("parser");
    let root = world.repo.join(".worktrees");
    let elsewhere = world.base.join("elsewhere");
    let refused = |link: &Path, root: &Path| {
        fs::create_dir_all(link.parent().expect("a folder")).expect("mkdir");
        fs::create_dir_all(&elsewhere).expect("mkdir");
        std::os::unix::fs::symlink(&elsewhere, link).expect("link");
        let tree = Tree::find(&held, Some(root))
            .expect("git answers")
            .expect("the checkout is there");
        let refusal = tree.attach(&sandboxed).expect_err("refused");
        assert!(refusal.problem.contains("is a link"), "{}", refusal.problem);
        assert_eq!(
            fs::read_dir(&elsewhere).expect("a folder").count(),
            0,
            "nothing was written where it leads"
        );
        fs::remove_file(link).expect("unlink");
    };
    refused(&root, &root);
    refused(&root.join("proj"), &root);
    refused(&root.join("proj/agents"), &root);
    refused(
        &world.repo.join("deep"),
        &world.repo.join("deep/.worktrees"),
    );
    // And below a root outside the checkout.
    refused(&world.root().join("proj/agents"), &world.root());
}

#[test]
fn a_worktree_that_a_link_now_leads_elsewhere_is_not_opened() {
    let world = World::new();
    let held = world.start("parser");
    let path = world.open(&held);
    let group = path.parent().expect("a folder").to_path_buf();
    let moved = world.base.join("moved");
    fs::rename(&group, &moved).expect("moved");
    std::os::unix::fs::symlink(&moved, &group).expect("link");
    let tree = world.tree(&held);
    assert_eq!(tree.path(), None);
    let refusal = tree.attach(&sandboxed).expect_err("refused");
    assert!(refusal.problem.contains("is a link"), "{}", refusal.problem);
}

/// A root that is itself a link, outside any checkout, is the owner's to choose.
#[test]
fn a_root_that_is_the_owners_own_link_is_followed() {
    let world = World::new();
    let held = world.start("parser");
    let real = world.base.join("disk");
    fs::create_dir(&real).expect("mkdir");
    std::os::unix::fs::symlink(&real, world.root()).expect("link");
    let path = world.open(&held);
    assert!(path.starts_with(&real), "{}", path.display());
    assert_eq!(world.tree(&held).path(), Some(path.as_path()));
}

#[test]
fn a_lock_that_is_a_link_is_not_read() {
    let world = World::new();
    let held = world.start("parser");
    let path = world.open(&held);
    let checkout = Checkout::detect(&path).expect("a checkout");
    let outside = world.base.join("outside");
    fs::write(&outside, WORKTREE_MARK).expect("write");
    std::os::unix::fs::symlink(&outside, checkout.git_dir.join("locked")).expect("link");
    assert!(!is_marked(&path));
}

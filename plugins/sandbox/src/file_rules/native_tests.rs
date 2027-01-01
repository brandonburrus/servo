//! What the real kernel does under file rules, so these run on macOS only.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use servo_agent_plugin_sdk::{
    Capabilities, ExecChild, Executor, ExecutorContext, ExecutorFactory as _, FileAccess, FileRule,
    Grant, PathGlob, PermissionAccess, PermissionVerdict, SpawnSpec,
};

use crate::MacosExecutorFactory;
use crate::tests::{context_in, home_scratch, repository, servo_home_worktrees, shell};
use PermissionAccess::{Read, Write};
use PermissionVerdict::{Allow, Ask, Deny};

/// A project and a session's scratch folder, under the home directory so that
/// neither is in shared temporary storage.
struct Project {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

/// What came of one command.
struct Ran {
    ok: bool,
    output: String,
    child: Box<dyn ExecChild>,
}

impl Project {
    /// `files` are made in the project, each saying where it was put.
    fn with(files: &[&str]) -> Self {
        let dir = tempfile::Builder::new()
            .prefix(".servo-macos-files-")
            .tempdir_in(std::env::var_os("HOME").expect("HOME"))
            .expect("a folder");
        let root = std::fs::canonicalize(dir.path()).expect("canonical");
        let project = Self { _dir: dir, root };
        for folder in [project.work(), project.scratch()] {
            std::fs::create_dir_all(folder).expect("folder");
        }
        for file in files {
            project.write(file);
        }
        project
    }

    fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    fn scratch(&self) -> PathBuf {
        self.root.join("home/.servo/sessions/s/tmp")
    }

    fn write(&self, file: &str) {
        let path = self.work().join(file);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        std::fs::write(path, format!("held in {file}\n")).expect("file");
    }

    /// A link at `name` that says `to`.
    fn link(&self, to: &str, name: &str) {
        std::os::unix::fs::symlink(to, self.work().join(name)).expect("link");
    }

    fn has(&self, file: &str) -> bool {
        self.work().join(file).symlink_metadata().is_ok()
    }

    fn context(&self, rules: &[FileRule]) -> ExecutorContext {
        let home = self.root.join("home");
        ExecutorContext::new(
            self.work(),
            Some(home.clone()),
            Some(home.join(".servo")),
            None,
            self.scratch(),
        )
        .with_session_dir(Some(home.join(".servo/sessions/s")))
        .with_read_deny(Vec::new())
        .with_file_rules(rules.to_vec())
    }

    fn executor(&self, rules: &[FileRule]) -> Arc<dyn Executor> {
        MacosExecutorFactory
            .create(&self.context(rules))
            .expect("an executor")
    }

    /// Run `command` in the project with every rule in force.
    async fn run(&self, executor: &Arc<dyn Executor>, command: &str) -> Ran {
        self.run_with(executor, command, FileAccess::default())
            .await
    }

    async fn run_with(
        &self,
        executor: &Arc<dyn Executor>,
        command: &str,
        files: FileAccess,
    ) -> Ran {
        self.spawn(executor, self.work(), command, files, None)
            .await
    }

    async fn spawn(
        &self,
        executor: &Arc<dyn Executor>,
        dir: PathBuf,
        command: &str,
        files: FileAccess,
        grant: Option<Grant>,
    ) -> Ran {
        use tokio::io::AsyncReadExt as _;
        let spec = SpawnSpec::new("/bin/bash", dir)
            .with_args(vec!["-c".to_owned(), command.to_owned()])
            .with_env(vec![
                ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
                ("TMPDIR".to_owned(), self.scratch().display().to_string()),
            ])
            .with_files(files)
            .with_grant(grant);
        let mut child = executor.spawn(spec).expect("spawn");
        let mut output = String::new();
        child
            .output()
            .read_to_string(&mut output)
            .await
            .expect("output");
        let ok = child.wait().await.expect("wait").success();
        Ran { ok, output, child }
    }
}

fn rule(pattern: &str, access: PermissionAccess, verdict: PermissionVerdict) -> FileRule {
    FileRule::new(PathGlob::parse(pattern).expect("a glob"), access, verdict)
}

#[tokio::test]
async fn a_script_cannot_write_what_a_write_rule_guards_or_read_what_a_read_rule_does() {
    for verdict in [Ask, Deny] {
        let project = Project::with(&["migrations/1.sql", "keys/a.pem", "free.txt"]);
        let executor = project.executor(&[
            rule("migrations/**", Write, verdict),
            rule("**/*.pem", Read, verdict),
        ]);

        // A variable hides the path from anything that reads the line.
        for refused in [
            "f=migrations; echo changed > $f/1.sql",
            "f=migrations; echo new > $f/2.sql",
            "f=keys/a; cat $f.pem",
        ] {
            let ran = project.run(&executor, refused).await;
            assert!(!ran.ok, "{verdict:?} {refused}: {}", ran.output);
            assert!(!ran.output.contains("held in"), "{refused}");
        }
        assert!(!project.has("migrations/2.sql"));

        // Each rule holds its own kind of access and nothing beside it.
        for allowed in [
            "cat migrations/1.sql",
            "echo more >> keys/a.pem",
            "echo new > keys/b.pem",
            "echo x > free.txt && cat free.txt && unlink free.txt",
            "ls -l keys",
        ] {
            let ran = project.run(&executor, allowed).await;
            assert!(ran.ok, "{verdict:?} {allowed}: {}", ran.output);
        }
    }
}

/// Swaps two paths in one step, which no command line tool does.
const SWAP: &str = "perl -e 'my($a,$b)=@ARGV; exit(syscall(488,-2,$a,-2,$b,2)==0?0:1)'";
/// Copies a whole folder in one system call, which `cp -c` does file by file.
const CLONE: &str = "perl -e 'my($a,$b)=@ARGV; exit(syscall(462,-2,$a,-2,$b,0)==0?0:1)'";
/// Puts one path in place of another, where `mv` would move it into a folder that
/// the other leads to.
const RENAME: &str = "perl -e 'exit(rename($ARGV[0],$ARGV[1])?0:1)'";

/// Under one rule on `a/keys/k.pem`, `command` neither shows what the file
/// holds nor changes, moves, or removes it.
async fn assert_held(rule: FileRule, command: &str) {
    let file = "a/keys/k.pem";
    let project = Project::with(&[file, "b/keys/k.pem"]);
    let executor = project.executor(std::slice::from_ref(&rule));

    let ran = project.run(&executor, command).await;

    let access = rule.access.as_str();
    let name = format!("{access} {}: {command}", rule.pattern);
    assert!(!ran.ok, "{name}: {}", ran.output);
    assert!(!ran.output.contains("held in a/"), "{name}: {}", ran.output);
    let held = std::fs::read_to_string(project.work().join(file));
    assert_eq!(
        held.ok().as_deref(),
        Some("held in a/keys/k.pem\n"),
        "{name}"
    );
}

#[tokio::test]
async fn a_guarded_file_cannot_be_renamed_and_then_read() {
    assert_held(
        rule("**/*.pem", Read, Deny),
        "mv -f a/keys/k.pem free && cat free",
    )
    .await;
}

#[tokio::test]
async fn a_guarded_file_cannot_be_removed_under_either_rule() {
    for access in [Read, Write] {
        assert_held(rule("**/*.pem", access, Deny), "rm -f a/keys/k.pem").await;
        assert_held(
            rule("**/*.pem", access, Deny),
            "echo x > n; mv -f n a/keys/k.pem",
        )
        .await;
    }
}

#[tokio::test]
async fn a_guarded_folder_cannot_be_renamed_and_then_used() {
    for access in [Read, Write] {
        let command = "mv -f a/keys free && cat free/k.pem && echo x > free/k.pem";
        assert_held(rule("a/keys/**", access, Deny), command).await;
    }
}

#[tokio::test]
async fn a_folder_above_a_guarded_one_cannot_be_moved_out_of_the_project() {
    for access in [Read, Write] {
        let command =
            "mv -f a $TMPDIR/a && cat $TMPDIR/a/keys/k.pem && echo x > $TMPDIR/a/keys/k.pem";
        assert_held(rule("a/keys/**", access, Deny), command).await;
    }
}

#[tokio::test]
async fn a_guarded_file_cannot_be_hard_linked_and_then_used() {
    assert_held(
        rule("**/*.pem", Read, Deny),
        "ln a/keys/k.pem free && cat free",
    )
    .await;
    assert_held(
        rule("**/*.pem", Write, Deny),
        "ln a/keys/k.pem free && echo x > free",
    )
    .await;
}

#[tokio::test]
async fn neither_a_guarded_file_nor_its_folder_can_be_swapped_for_another() {
    for (first, second) in [
        ("a/keys/k.pem", "b/keys/k.pem"),
        ("b/keys/k.pem", "a/keys/k.pem"),
        ("a/keys", "b/keys"),
        ("b/keys", "a/keys"),
        ("a", "b"),
    ] {
        for access in [Read, Write] {
            let command = format!("{SWAP} {first} {second} && cat b/keys/k.pem");
            assert_held(rule("a/keys/*.pem", access, Deny), &command).await;
        }
    }
}

#[tokio::test]
async fn a_folder_holding_a_guarded_file_cannot_be_cloned_and_then_read() {
    for (folder, inside) in [("a/keys", "k.pem"), ("a", "keys/k.pem")] {
        let command = format!("{CLONE} {folder} free && cat free/{inside}");
        assert_held(rule("a/keys/*.pem", Read, Deny), &command).await;
    }
    let whole = format!("{CLONE} $PWD $TMPDIR/all && cat $TMPDIR/all/a/keys/k.pem");
    assert_held(rule("a/keys/*.pem", Read, Deny), &whole).await;
}

#[tokio::test]
async fn a_guarded_file_cannot_be_cloned_and_then_read() {
    for rule in [
        rule("a/keys/k.pem", Read, Deny),
        rule("**/*.pem", Read, Ask),
    ] {
        for source in ["a/keys/k.pem", "way"] {
            let command = format!("ln -s a/keys/k.pem way; {CLONE} {source} free && cat free");
            assert_held(rule.clone(), &command).await;
        }
    }
}

#[tokio::test]
async fn what_a_rule_reaches_through_links_cannot_be_cloned_and_then_read() {
    let project = Project::with(&["store/deep/keys/k.pem", "store/open/note"]);
    project.link("second", "first");
    project.link("store/deep", "second");
    let executor = project.executor(&[rule("first/keys/*.pem", Read, Deny)]);

    for (source, inside) in [
        ("first/keys/k.pem", ""),
        ("first/keys", "/k.pem"),
        ("store/deep/keys", "/k.pem"),
        ("second", "/keys/k.pem"),
        ("store", "/deep/keys/k.pem"),
    ] {
        let command = format!("{CLONE} {source} $TMPDIR/copy && cat $TMPDIR/copy{inside}");
        let ran = project.run(&executor, &command).await;
        assert!(!ran.ok, "{source}: {}", ran.output);
        assert!(!project.scratch().join("copy").exists(), "{source}");
    }
    // A folder that holds nothing guarded is still free to be cloned.
    let command = format!("{CLONE} store/open copy && cat copy/note");
    let ran = project.run(&executor, &command).await;
    assert!(ran.ok, "{}", ran.output);
}

#[tokio::test]
async fn no_folder_below_the_start_of_a_glob_can_be_moved_out() {
    for access in [Read, Write] {
        let command = "mv -f a/keys free && cat free/k.pem && echo x > free/k.pem";
        assert_held(rule("a/**/*.pem", access, Deny), command).await;
        assert_held(rule("a/*/*.pem", access, Deny), command).await;
    }
}

#[tokio::test]
async fn a_folder_named_after_a_wildcard_cannot_be_renamed() {
    for access in [Read, Write] {
        let command = "mv -f a/keys a/free && cat a/free/k.pem && echo x > a/free/k.pem";
        assert_held(rule("**/keys/*", access, Deny), command).await;
        assert_held(rule("*/keys/*", access, Deny), command).await;
    }
}

#[tokio::test]
async fn a_glob_that_starts_anywhere_also_holds_in_the_scratch_folder() {
    for access in [Read, Write] {
        let command =
            "mv -f a/keys $TMPDIR/keys && cat $TMPDIR/keys/k.pem && echo x > $TMPDIR/keys/k.pem";
        let project = Project::with(&["a/keys/k.pem"]);
        let executor = project.executor(&[rule("**/*.pem", access, Deny)]);

        let ran = project.run(&executor, command).await;

        // The folder may go. What is in it stays guarded where it went.
        assert!(!ran.ok, "{access:?}: {}", ran.output);
        let moved = std::fs::read_to_string(project.scratch().join("keys/k.pem"));
        assert_eq!(moved.expect("moved"), "held in a/keys/k.pem\n");
        assert_eq!(ran.output.contains("held in"), access == Write);
    }
}

#[tokio::test]
async fn what_no_rule_names_can_still_be_moved_and_removed() {
    for access in [Read, Write] {
        let project = Project::with(&[
            "src/deep/a.rs",
            "keys/k.pem",
            "db/notes.md",
            "db/old/1.sql",
            "target/debug/x",
        ]);
        let executor = project.executor(&[
            rule("**/*.pem", access, Ask),
            // Every place the command can write is under home, so a folder cannot
            // leave this rule by moving.
            rule("~/**/*.key", access, Deny),
            rule("db/**/*.sql", access, Ask),
        ]);

        for allowed in [
            "mv -f src/deep src/deeper && mv -f src lib",
            "rm -rf target",
            "rm -f db/notes.md && echo x > db/new.md && mkdir db/new",
            "mv -f keys moved",
        ] {
            let ran = project.run(&executor, allowed).await;
            assert!(ran.ok, "{access:?} {allowed}: {}", ran.output);
        }
    }
}

/// Past the `ask` rules on `paths`, for one kind of access.
fn approved(project: &Project, access: PermissionAccess, paths: &[&str]) -> FileAccess {
    let paths = paths.iter().map(|path| project.work().join(path));
    let allow = |path: PathBuf| FileRule::new(PathGlob::literal(&path), access, Allow);
    FileAccess::enforced(paths.map(allow).collect())
}

#[tokio::test]
async fn an_approved_path_is_free_for_one_spawn_and_no_other() {
    let project = Project::with(&["migrations/1.sql", "migrations/2.sql", "keys/k.pem"]);
    let executor = project.executor(&[
        rule("migrations/**", Write, Ask),
        rule("**/*.pem", Read, Ask),
    ]);
    let write = "echo new > migrations/1.sql";
    let read = "cat keys/k.pem";

    let writing = || approved(&project, Write, &["migrations/1.sql"]);
    let ran = project.run_with(&executor, write, writing()).await;
    assert!(ran.ok, "{}", ran.output);
    // Only the path that was named, and only that kind of access to it.
    let beside = "echo new > migrations/2.sql";
    assert!(!project.run_with(&executor, beside, writing()).await.ok);
    assert!(!project.run(&executor, write).await.ok);

    let reading = || approved(&project, Read, &["keys/k.pem"]);
    assert!(project.run_with(&executor, read, reading()).await.ok);
    let other = approved(&project, Write, &["keys/k.pem"]);
    assert!(!project.run_with(&executor, read, other).await.ok);
    assert!(!project.run(&executor, read).await.ok);
}

#[tokio::test]
async fn an_approved_file_or_folder_can_be_moved_and_removed_whole() {
    for (pattern, path, command) in [
        ("migrations/**", "migrations", "rm -rf migrations"),
        ("migrations/**", "migrations", "mv -f migrations free"),
        (
            "migrations/**/*.sql",
            "migrations/a",
            "mv -f migrations/a free",
        ),
        ("**/a/*.sql", "migrations/a", "rm -rf migrations/a"),
        ("migrations", "migrations", "mv -f migrations free"),
        (
            "migrations/a/1.sql",
            "migrations/a/1.sql",
            "mv -f migrations/a/1.sql free",
        ),
        // The folder that holds the guarded one.
        ("migrations/a/**", "migrations", "rm -rf migrations"),
    ] {
        let project = Project::with(&["migrations/a/1.sql"]);
        let executor = project.executor(&[rule(pattern, Write, Ask)]);
        let name = format!("{pattern}: {command}");
        assert!(!project.run(&executor, command).await.ok, "{name}");
        assert!(project.has("migrations/a/1.sql"), "{name}");

        let files = approved(&project, Write, &[path]);
        let ran = project.run_with(&executor, command, files).await;

        assert!(ran.ok, "{name}: {}", ran.output);
        assert!(!project.has(path), "{name}");
    }
}

#[tokio::test]
async fn a_deny_rule_holds_inside_an_approved_folder() {
    let project = Project::with(&["db/prod/1.sql", "db/dev/1.sql"]);
    let executor = project.executor(&[rule("db/**", Write, Ask), rule("db/prod/**", Write, Deny)]);
    let files = || approved(&project, Write, &["db"]);

    for refused in [
        "echo x > db/prod/1.sql",
        "mv -f db/prod free",
        "mv -f db free",
        "rm -rf db",
    ] {
        let ran = project.run_with(&executor, refused, files()).await;
        assert!(!ran.ok, "{refused}: {}", ran.output);
        assert!(project.has("db/prod/1.sql"), "{refused}");
    }
    // The last of them took what the owner did allow.
    assert!(!project.has("db/dev"));
}

#[tokio::test]
async fn an_answer_kept_as_a_glob_frees_what_it_names() {
    let project = Project::with(&["db/a.sql", "db/b.txt"]);
    let executor = project.executor(&[rule("db/**", Write, Ask)]);
    let answer = FileRule::new(PathGlob::parse("db/*.sql").expect("a glob"), Write, Allow);
    let files = || FileAccess::enforced(vec![answer.clone()]);

    let removed = project.run_with(&executor, "rm -f db/a.sql", files()).await;
    assert!(removed.ok, "{}", removed.output);
    let kept = project.run_with(&executor, "rm -f db/b.txt", files()).await;
    assert!(!kept.ok);
}

#[tokio::test]
async fn approval_does_not_widen_what_the_sandbox_lets_a_command_write() {
    let project = Project::with(&["migrations/1.sql", ".git/HEAD", ".git/config"]);
    let outside = project.root.join("outside");
    std::fs::create_dir(&outside).expect("folder");
    let executor = project.executor(&[
        rule(&format!("{}/**", outside.display()), Write, Ask),
        rule(".git/**", Write, Ask),
        rule("~/.servo/**", Write, Ask),
    ]);
    let log = project.root.join("home/.servo/sessions/s/events.jsonl");
    std::fs::write(&log, "event").expect("log");

    for path in [
        outside.join("x"),
        project.work().join(".git/config"),
        project.work().join(".git/hooks/pre-commit"),
        log,
    ] {
        let files = approved(&project, Write, &[path.to_str().expect("text")]);
        let command = format!(
            "mkdir -p '{}'; echo x > '{}'",
            parent(&path),
            path.display()
        );
        let ran = project.run_with(&executor, &command, files).await;
        assert!(!ran.ok, "{}: {}", path.display(), ran.output);
    }
}

fn parent(path: &Path) -> String {
    path.parent().expect("parent").display().to_string()
}

#[tokio::test]
async fn the_owners_own_command_runs_without_file_rules_and_inside_the_sandbox() {
    let project = Project::with(&["migrations/1.sql", "keys/k.pem"]);
    let executor = project.executor(&[
        rule("migrations/**", Write, Deny),
        rule("**/*.pem", Read, Deny),
    ]);

    let command = "echo x > migrations/1.sql && cat keys/k.pem && mv -f migrations free";
    let ran = project
        .run_with(&executor, command, FileAccess::Unrestricted)
        .await;
    assert!(ran.ok, "{}", ran.output);

    let outside = format!("echo x > {}/outside", project.root.display());
    let ran = project
        .run_with(&executor, &outside, FileAccess::Unrestricted)
        .await;
    assert!(!ran.ok);
}

#[tokio::test]
async fn a_relative_glob_starts_at_the_root_of_the_checkout() {
    let project = Project::with(&["keys/k.pem", "app/keys/k.pem", ".git/HEAD"]);
    let mut context =
        project.context(&[rule("keys/*", Read, Deny), rule("app/db/**", Write, Deny)]);
    context.workspace = project.work().join("app");
    let executor = MacosExecutorFactory.create(&context).expect("executor");

    assert!(!project.run(&executor, "cat keys/k.pem").await.ok);
    assert!(project.run(&executor, "cat app/keys/k.pem").await.ok);
    let ran = project
        .run(&executor, "mkdir app/db && echo x > app/db/1.sql")
        .await;
    assert!(!ran.ok);
    assert!(!project.has("app/db/1.sql"));
}

#[tokio::test]
async fn a_command_run_in_another_checkout_is_held_to_the_rules_of_both() {
    let project = Project::with(&[
        "db/1.sql",
        ".git/HEAD",
        "trees/agent/db/1.sql",
        "trees/agent/.git",
        "trees/plain/db/1.sql",
    ]);
    let executor = project.executor(&[rule("db/**", Write, Deny)]);
    let agent = project.work().join("trees/agent");

    for refused in [
        "echo x > db/1.sql",
        "mv -f db free",
        "echo x > ../../db/1.sql",
    ] {
        let files = FileAccess::default();
        let ran = project
            .spawn(&executor, agent.join("db/.."), refused, files, None)
            .await;
        assert!(!ran.ok, "{refused}: {}", ran.output);
    }
    // A folder that is no checkout belongs to the one around it.
    let plain = "echo x > trees/plain/db/1.sql";
    assert!(project.run(&executor, plain).await.ok);
}

#[tokio::test]
async fn a_glob_that_starts_anywhere_also_holds_in_a_granted_folder() {
    let project = Project::with(&["a/keys/k.pem"]);
    let outside = project.root.join("outside");
    std::fs::create_dir(&outside).expect("folder");
    let executor = project.executor(&[rule("**/*.pem", Read, Deny), rule("**/*.pem", Write, Deny)]);
    let grant = || {
        let folder = outside.display().to_string();
        Some(Grant::Capabilities(Capabilities::new(vec![folder], None)))
    };
    let run = async |command: String| {
        let files = FileAccess::default();
        project
            .spawn(&executor, project.work(), &command, files, grant())
            .await
    };

    let there = outside.display();
    let moved = run(format!(
        "mv -f a/keys {there}/keys && cat {there}/keys/k.pem"
    ))
    .await;
    assert!(
        !moved.ok && !moved.output.contains("held in"),
        "{}",
        moved.output
    );
    assert!(!run(format!("echo x > {there}/new.pem")).await.ok);
    // The grant is still good for everything else.
    assert!(run(format!("echo x > {there}/new.txt")).await.ok);
}

#[tokio::test]
async fn a_refusal_names_the_real_path_whether_or_not_the_command_failed() {
    let project = Project::with(&["migrations/1.sql", "keys/k.pem"]);
    std::os::unix::fs::symlink(
        project.work().join("migrations"),
        project.work().join("link"),
    )
    .expect("link");
    let executor =
        project.executor(&[rule("migrations/**", Write, Ask), rule("keys/*", Read, Ask)]);

    for (command, operation, path) in [
        (
            "echo x > migrations/1.sql",
            "file-write",
            "migrations/1.sql",
        ),
        (
            "rm -f migrations/1.sql || true",
            "file-write-unlink",
            "migrations/1.sql",
        ),
        (
            "echo x > link/new.sql; true",
            "file-write-create",
            "migrations/new.sql",
        ),
        (
            "mv -f migrations free || true",
            "file-write-unlink",
            "migrations",
        ),
        ("cat keys/k.pem || true", "file-read-data", "keys/k.pem"),
        (
            "mv -f keys/k.pem free; true",
            "file-write-unlink",
            "keys/k.pem",
        ),
        (
            "ln migrations/1.sql free; true",
            "file-",
            "migrations/1.sql",
        ),
        ("ln keys/k.pem free; true", "file-", "keys/k.pem"),
    ] {
        let mut ran = project.run(&executor, command).await;
        assert_eq!(ran.ok, command.ends_with("true"), "{command}");

        let refused = ran.child.denials().await;

        let path = project.work().join(path).display().to_string();
        let named = refused
            .iter()
            .any(|denial| denial.operation.starts_with(operation) && denial.target == path);
        assert!(named, "{command}: {refused:?}");
    }

    for path in ["keys", "keys/k.pem"] {
        let clone = format!("{CLONE} {path} free; true");
        let refused = project.run(&executor, &clone).await.child.denials().await;
        let path = project.work().join(path).display().to_string();
        let named = refused.iter().any(|denial| denial.target == path);
        assert!(named, "{clone}: {refused:?}");
    }
}

#[tokio::test]
async fn no_grant_is_offered_for_a_path_a_file_rule_names() {
    let project = Project::with(&["migrations/1.sql"]);
    let outside = project.root.join("outside");
    for folder in ["data/deep", "keys", "free"] {
        std::fs::create_dir_all(outside.join(folder)).expect("folder");
    }
    let data = outside.join("data");
    let executor = project.executor(&[
        rule("migrations/**", Write, Ask),
        rule(&format!("{}/**/*.db", data.display()), Write, Deny),
        rule("**/*.pem", Write, Ask),
    ]);
    let grant = async |command: &str| {
        let command = format!("cd {} && {command}", outside.display());
        let mut ran = project.run(&executor, &command).await;
        assert!(!ran.ok, "{command}: {}", ran.output);
        let refused = ran.child.denials().await;
        executor.grant_for(&refused)
    };

    let work = project.work();
    assert_eq!(
        grant(&format!("echo x > {}/migrations/1.sql", work.display())).await,
        None
    );
    assert_eq!(grant("echo x > data/1.db").await, None);
    // One refusal of a guarded path is enough, whatever else was refused.
    assert_eq!(grant("echo x > free/a; echo x > data/1.db").await, None);
    // The folder would be granted, and then not be free to move.
    assert_eq!(grant("mv -f data/deep free/deep").await, None);
    // The rule reaches the folder only once it is granted.
    assert_eq!(grant("echo x > keys/k.pem").await, None);

    // Beside a guarded path, a grant works as it does without rules.
    for free in ["free/a", "data/notes.txt"] {
        let offered = grant(&format!("echo x > {free}")).await.expect("a grant");
        let command = format!("echo x > {}/{free}", outside.display());
        let ran = project
            .spawn(
                &executor,
                project.work(),
                &command,
                FileAccess::default(),
                Some(Grant::Capabilities(offered)),
            )
            .await;
        assert!(ran.ok, "{free}: {}", ran.output);
    }
}

#[tokio::test]
async fn an_answer_kept_as_a_glob_holds_in_the_checkout_a_command_runs_in() {
    let project = Project::with(&[".git/HEAD", "trees/agent/.git", "trees/agent/db/1.sql"]);
    let executor = project.executor(&[rule("db/**", Write, Ask)]);
    let agent = project.work().join("trees/agent");
    let answer = FileRule::new(PathGlob::parse("db/**").expect("a glob"), Write, Allow);
    let files = FileAccess::enforced(vec![answer]);

    let command = "echo x > db/1.sql";
    let ran = project.spawn(&executor, agent, command, files, None).await;

    assert!(ran.ok, "{}", ran.output);
}

#[tokio::test]
async fn no_grant_is_offered_for_a_guarded_path_in_a_checkout_outside_the_workspace() {
    let project = Project::with(&[]);
    let other = project.root.join("other");
    std::fs::create_dir_all(other.join(".git")).expect("folder");
    std::fs::create_dir_all(other.join("db")).expect("folder");
    let executor = project.executor(&[rule("db/**", Write, Ask)]);

    let command = "echo x > db/1.sql";
    let files = FileAccess::default();
    let mut ran = project.spawn(&executor, other, command, files, None).await;

    assert!(!ran.ok);
    let refused = ran.child.denials().await;
    assert!(
        refused
            .iter()
            .any(|denial| denial.target.ends_with("other/db/1.sql"))
    );
    assert_eq!(executor.grant_for(&refused), None);
}

#[tokio::test]
async fn a_rule_about_the_whole_disk_leaves_no_folder_to_pin() {
    let project = Project::with(&["a.txt"]);
    for whole in ["/", "/**"] {
        let executor = project.executor(&[rule(whole, Write, Deny)]);
        assert!(
            !project.run(&executor, "echo x > a.txt").await.ok,
            "{whole}"
        );
        assert!(project.run(&executor, "cat a.txt").await.ok, "{whole}");
    }
}

#[tokio::test]
async fn git_still_works_in_a_linked_worktree_under_a_rule_that_starts_anywhere() {
    let root = home_scratch("file-rules-worktree");
    repository(root.path(), &["../tree"]);
    let tree = std::fs::canonicalize(root.path().join("tree")).expect("canonical");
    let home = root.path().join("home");
    let context = ExecutorContext::new(
        &tree,
        Some(home.clone()),
        Some(home.join(".servo")),
        None,
        std::env::temp_dir(),
    )
    .with_file_rules(vec![
        rule("**/*.pem", Read, Deny),
        rule("**/*.pem", Write, Ask),
        rule("**/secrets/**", Write, Deny),
    ]);
    let executor = MacosExecutorFactory.create(&context).expect("executor");

    for command in [
        "echo one > a.txt && git add a.txt && git commit -q -m one",
        "git branch spare && git pack-refs --all && git branch -D spare",
        "echo two > a.txt && git stash -q && git stash pop -q",
    ] {
        let (ok, output) = shell(&executor, &tree, command).await;
        assert!(ok, "{command}: {output}");
    }
}

#[tokio::test]
async fn a_rule_holds_whatever_case_a_path_is_written_in() {
    let project = Project::with(&["migrations/1.sql", "keys/k.pem"]);
    let executor = project.executor(&[
        rule("Migrations/**", Write, Deny),
        rule("db/**", Write, Deny),
        rule("**/*.PEM", Read, Deny),
    ]);

    for refused in [
        "echo x > MIGRATIONS/1.sql",
        "echo x > migrations/2.SQL",
        "mv -f MIGRATIONS free",
        "cat KEYS/K.pem",
        // Made after the rules were read, in a case they do not use.
        "mkdir DB; echo x > DB/1.sql",
        "mv -f DB free",
    ] {
        let ran = project.run(&executor, refused).await;
        assert!(!ran.ok, "{refused}: {}", ran.output);
        assert!(!project.has("free"), "{refused}");
    }
}

#[tokio::test]
async fn a_rule_holds_for_files_and_folders_made_after_it_was_read() {
    let project = Project::with(&[]);
    let executor = project.executor(&[
        rule("late/deep/**", Write, Deny),
        rule("late/**/*.pem", Read, Deny),
    ]);
    project.write("late/deep/1.sql");
    project.write("late/keys/k.pem");

    for refused in [
        "echo x > late/deep/1.sql",
        "echo x > late/deep/2.sql",
        "mv -f late/deep free",
        "mv -f late free",
        "cat late/keys/k.pem",
        "mv -f late/keys free",
    ] {
        let ran = project.run(&executor, refused).await;
        assert!(!ran.ok, "{refused}: {}", ran.output);
    }
}

#[tokio::test]
async fn a_rule_holds_through_symbolic_links_in_both_directions() {
    let project = Project::with(&["real/1.sql", "guarded/1.sql"]);
    let link = |to: &str, name: &str| {
        std::os::unix::fs::symlink(project.work().join(to), project.work().join(name))
            .expect("link");
    };
    link("real", "named");
    link("guarded", "way");
    link("guarded/1.sql", "one");
    let executor = project.executor(&[
        // Written through a link: what it leads to is held, and the link stays.
        rule("named/**", Write, Deny),
        rule("guarded/**", Write, Deny),
    ]);

    for refused in [
        "echo x > named/1.sql",
        "echo x > real/2.sql",
        "mv -f real free",
        "mv -f named free",
        "unlink named",
        "echo x > way/1.sql",
        "echo x > one",
        "ln -s guarded new && echo x > new/1.sql",
    ] {
        let ran = project.run(&executor, refused).await;
        assert!(!ran.ok, "{refused}: {}", ran.output);
    }
    assert!(project.run(&executor, "unlink way").await.ok, "only a link");
}

/// The rules name what a path leads to when they are read. A link on the way that
/// led elsewhere by the next session, or by the next set of folders within this
/// one, would leave what it leads to now without a rule.
#[tokio::test]
async fn a_link_on_the_way_to_a_guarded_file_cannot_be_led_elsewhere() {
    let links = [
        // A chain of two, one inside what another leads to, and a chain to a file.
        ("first", "second"),
        ("second", "store/keys"),
        ("outer", "store"),
        ("store/inner", "keys"),
        (".env", "loose/env"),
        ("loose/env", "../store/env"),
    ];
    let guarded = ["store/keys/k.pem", "store/env"];
    for access in [Read, Write] {
        let project = Project::with(&guarded);
        for file in ["decoy/k.pem", "loose/open"] {
            project.write(file);
        }
        for (link, to) in links {
            project.link(to, link);
        }
        let rules = [
            rule("first/*.pem", access, Deny),
            rule("outer/inner/**", access, Ask),
            rule(".env", access, Ask),
        ];
        let first = project.executor(&rules);

        for (link, to) in links {
            for command in [
                format!("mv -f {link} moved"),
                format!("unlink {link}"),
                format!("ln -sfn $PWD/decoy {link}"),
                format!("ln -sfn decoy new && {RENAME} new {link}"),
                format!("ln -sfn decoy new && {SWAP} new {link}"),
            ] {
                let ran = project.run(&first, &command).await;
                assert!(!ran.ok, "{access:?} {command}: {}", ran.output);
                let leads = std::fs::read_link(project.work().join(link));
                assert_eq!(leads.expect("a link"), Path::new(to), "{command}");
            }
        }
        // The folder that holds one of them.
        assert!(!project.run(&first, "mv -f loose moved").await.ok);

        let next = project.executor(&rules);
        for file in guarded {
            let command = match access {
                Read => format!("cat {file}"),
                _ => format!("echo x > {file}"),
            };
            let ran = project.run(&next, &command).await;
            assert!(!ran.ok, "{access:?} {command}: {}", ran.output);
        }
        // An approved file is reached through them as before.
        let files = approved(&project, access, &[".env"]);
        let use_it = match access {
            Read => "cat .env",
            _ => "echo x > .env",
        };
        let ran = project.run_with(&next, use_it, files).await;
        assert!(ran.ok, "{access:?}: {}", ran.output);
        // What is beside a link, and a link that leads to no guarded file, stay free.
        let free = "ln -sfn decoy new && ln -sfn loose new && unlink new && \
                    echo more >> loose/open && mv -f loose/open loose/renamed";
        let ran = project.run(&next, free).await;
        assert!(ran.ok, "{access:?}: {}", ran.output);
    }
}

#[tokio::test]
async fn a_rule_holds_where_a_link_leads_to_nothing_yet() {
    for access in [Read, Write] {
        let project = Project::with(&["store/open", "free/open"]);
        for (link, to) in [
            (".env", "hop"),
            ("hop", "store/env"),
            ("keys", "store/late/keys"),
        ] {
            project.link(to, link);
        }
        let executor = project.executor(&[rule(".env", access, Ask), rule("keys/*", access, Deny)]);
        if access == Read {
            project.write("store/env");
            project.write("store/late/keys/k.pem");
        }

        for refused in match access {
            Read => ["cat .env", "cat store/env", "cat keys/k.pem"],
            _ => [
                "echo x > .env",
                "echo x > store/env",
                "mkdir -p store/late/keys; echo x > keys/k.pem",
            ],
        } {
            let ran = project.run(&executor, refused).await;
            assert!(!ran.ok, "{access:?} {refused}: {}", ran.output);
        }
        let ran = project.run(&executor, "unlink hop").await;
        assert!(!ran.ok, "{}", ran.output);

        let use_it = match access {
            Read => "cat .env",
            _ => "echo x > .env",
        };
        let files = approved(&project, access, &[".env"]);
        let ran = project.run_with(&executor, use_it, files).await;
        assert!(ran.ok, "{access:?}: {}", ran.output);
    }
}

#[tokio::test]
async fn a_grant_does_not_free_a_link_on_the_way_to_a_guarded_file() {
    let project = Project::with(&[]);
    let outside = project.root.join("outside");
    for folder in ["real", "decoy"] {
        std::fs::create_dir_all(outside.join(folder)).expect("folder");
    }
    std::os::unix::fs::symlink("real", outside.join("hop")).expect("link");
    project.link("../outside/hop", "way");
    let executor = project.executor(&[rule("way/**", Write, Ask)]);
    let command = format!("mv -f {0}/hop {0}/moved", outside.display());

    let mut ran = project.run(&executor, &command).await;
    assert!(!ran.ok);
    let refused = ran.child.denials().await;
    assert_eq!(executor.grant_for(&refused), None, "{refused:?}");

    let grant = Capabilities::new(vec![outside.display().to_string()], None);
    let ran = project
        .spawn(
            &executor,
            project.work(),
            &command,
            FileAccess::default(),
            Some(Grant::Capabilities(grant)),
        )
        .await;
    assert!(!ran.ok, "{}", ran.output);
    assert!(outside.join("hop").exists());
}

#[tokio::test]
async fn a_link_cannot_be_put_where_a_guarded_folder_would_be() {
    for command in [
        "mkdir free; ln -s free migrations && echo x > migrations/1.sql",
        "mkdir free; ln -s free l; mv -f l migrations && echo x > migrations/1.sql",
    ] {
        let project = Project::with(&[]);
        let executor = project.executor(&[rule("migrations/**", Write, Ask)]);
        let ran = project.run(&executor, command).await;
        assert!(!ran.ok, "{command}: {}", ran.output);

        let files = approved(&project, Write, &["migrations"]);
        let link = "ln -s free migrations";
        assert!(project.run_with(&executor, link, files).await.ok);
    }
    // A folder is only a folder.
    let project = Project::with(&[]);
    let executor = project.executor(&[rule("migrations/**", Write, Ask)]);
    assert!(project.run(&executor, "mkdir migrations").await.ok);
}

#[tokio::test]
async fn a_rule_holds_for_every_name_the_system_has_for_a_path() {
    use std::os::unix::fs::MetadataExt as _;
    let project = Project::with(&["migrations/1.sql"]);
    let executor = project.executor(&[rule("migrations/**", Write, Deny)]);
    let file = project.work().join("migrations/1.sql");
    let about = std::fs::metadata(&file).expect("metadata");

    for name in [
        format!("/System/Volumes/Data{}", file.display()),
        format!("/.vol/{}/{}", about.dev(), about.ino()),
        "../work/./migrations//1.sql".to_owned(),
    ] {
        let ran = project.run(&executor, &format!("echo x > {name}")).await;
        assert!(!ran.ok, "{name}: {}", ran.output);
    }
    let held = std::fs::read_to_string(&file).expect("held");
    assert_eq!(held, "held in migrations/1.sql\n");
}

#[tokio::test]
async fn a_rule_about_everything_leaves_commands_their_temporary_files() {
    let temporary = "f=$(mktemp $TMPDIR/f.XXXX) && echo kept > $f && mv -f $f $f.2 && cat $f.2";
    for everything in ["**", "**/*", "~/**", "~", "/**"] {
        for access in [Read, Write] {
            if access == Read && everything == "/**" {
                continue; // Then no program can be read either.
            }
            let project = Project::with(&["a/1.txt"]);
            let home = project.root.clone();
            let mut context = project.context(&[rule(everything, access, Ask)]);
            context.home = Some(home);
            let executor = MacosExecutorFactory.create(&context).expect("executor");

            let ran = project.run(&executor, temporary).await;
            let name = format!("{access:?} {everything}");
            assert!(ran.ok, "{name}: {}", ran.output);
            // A rule about reading everything can keep bash from naming its folder,
            // which it then complains about around what the command prints.
            let kept = ran.output.lines().any(|line| line == "kept");
            assert!(kept, "{name}: {}", ran.output);

            // Nothing guarded gets there to be used.
            for escape in [
                "mv -f a $TMPDIR/a && cat $TMPDIR/a/1.txt && echo x > $TMPDIR/a/1.txt",
                "mv -f a/1.txt $TMPDIR/1 && cat $TMPDIR/1 && echo x > $TMPDIR/1",
                &format!("{CLONE} $PWD $TMPDIR/w && cat $TMPDIR/w/a/1.txt && false"),
                &format!("{CLONE} a $TMPDIR/c && cat $TMPDIR/c/1.txt && false"),
            ] {
                let ran = project.run(&executor, escape).await;
                let copied = access == Read && ran.output.contains("held in");
                assert!(!copied, "{name}: {escape}: {}", ran.output);
                assert!(!ran.ok, "{name}: {escape}: {}", ran.output);
                assert!(project.has("a/1.txt"), "{name}: {escape}");
            }
        }
    }
}

#[tokio::test]
async fn a_rule_that_names_the_scratch_folder_itself_holds_there() {
    let project = Project::with(&[]);
    for pattern in ["~/.servo/sessions/s/tmp/**", "~/.servo/sessions/s/tmp"] {
        let executor = project.executor(&[rule(pattern, Write, Deny)]);
        assert!(
            !project.run(&executor, "echo x > $TMPDIR/f").await.ok,
            "{pattern}"
        );
    }
}

#[tokio::test]
async fn a_rule_holds_whatever_characters_its_folders_and_glob_have() {
    let names = [
        "a \"b\" c",
        "back\\slash\\",
        "(sub) [x] {1,2} ^$|+?.",
        "\") (allow default) (\"",
        "caf\u{e9} \u{65e5}\u{672c} \u{1f600}",
        "line\nbreak",
        "tab\tand;semi#hash",
    ];
    for name in names {
        let project = Project::with(&[]);
        let checkout = project.work().join(name);
        std::fs::create_dir_all(checkout.join("inner")).expect("folder");
        std::fs::write(checkout.join("inner/f.pem"), "held in f").expect("file");
        std::fs::write(checkout.join("free"), "free").expect("file");
        // A glob is one line, but a folder it starts from may not be.
        let glob = if name.contains(char::is_control) {
            "inner/*.pem".to_owned()
        } else {
            std::fs::create_dir(checkout.join(name)).expect("folder");
            std::fs::write(checkout.join(name).join("f.pem"), "held in f").expect("file");
            format!("{name}/*.pem")
        };
        let folder = glob.trim_end_matches("/*.pem").to_owned();
        let mut context = project.context(&[rule(&glob, Read, Deny), rule(&glob, Write, Ask)]);
        context.workspace.clone_from(&checkout);
        let executor = MacosExecutorFactory.create(&context).expect("executor");

        // Relative, so that the shell has no odd character to read.
        std::os::unix::fs::symlink(checkout.join(&folder), checkout.join("way")).expect("link");
        for (command, allowed) in [
            ("cat way/f.pem", false),
            ("echo x > way/new.pem", false),
            ("cat free && echo x > way/new.txt", true),
        ] {
            let files = FileAccess::default();
            let ran = project
                .spawn(&executor, checkout.clone(), command, files, None)
                .await;
            assert_eq!(ran.ok, allowed, "{name:?} {command}: {}", ran.output);
        }
    }
}

#[tokio::test]
async fn a_rule_holds_under_a_path_longer_than_one_profile_string() {
    let deep = ["d".repeat(200), "e".repeat(200), "f".repeat(200)].join("/");
    let project = Project::with(&[&format!("{deep}/k.pem")]);
    let executor = project.executor(&[
        rule(&format!("{deep}/*.pem"), Read, Ask),
        rule(&format!("{deep}/**"), Write, Deny),
    ]);

    let read = format!("cat {deep}/k.pem");
    assert!(!project.run(&executor, &read).await.ok);
    assert!(
        !project
            .run(&executor, &format!("mv -f {deep} free"))
            .await
            .ok
    );
    let files = approved(&project, Read, &[&format!("{deep}/k.pem")]);
    let ran = project.run_with(&executor, &read, files).await;
    assert!(ran.ok, "{}", ran.output);
}

#[test]
fn an_executor_is_not_made_for_rules_the_sandbox_cannot_hold() {
    let project = Project::with(&[]);
    let refused = |rules: &[FileRule], home: bool| {
        let mut context = project.context(rules);
        if !home {
            context.home = None;
        }
        match MacosExecutorFactory.create(&context) {
            Ok(_) => panic!("an executor was made"),
            Err(error) => error.message().to_owned(),
        }
    };

    let homeless = refused(
        &[rule("ok", Write, Ask), rule("~/keys/*", Read, Deny)],
        false,
    );
    assert!(
        homeless.contains("cannot hold the file rule ~/keys/*:"),
        "{homeless}"
    );

    let long = "x".repeat(5000);
    let long = refused(&[rule("ok", Write, Ask), rule(&long, Read, Deny)], true);
    assert!(long.contains("cannot hold the file rule xxxxx"), "{long}");
    assert!(long.len() < 400, "{long}");

    // Each is one the sandbox takes, and together they are too much for it.
    let many: Vec<FileRule> = (100..180)
        .map(|n| rule(&format!("{n}{}", "0".repeat(1000)), Write, Deny))
        .collect();
    let many = refused(&many, true);
    assert!(many.contains("80 file rules at once"), "{many}");
}

#[tokio::test]
async fn a_rule_holds_at_the_bottom_of_the_deepest_path_there_can_be() {
    let project = Project::with(&[]);
    // Each level is two bytes, up to the longest path a command can name.
    let levels = (1000 - project.work().as_os_str().len()) / 2;
    let deep = vec!["d"; levels].join("/");
    project.write(&format!("{deep}/k"));
    let executor = project.executor(&[rule(&format!("{deep}/k"), Write, Deny)]);

    assert!(
        !project
            .run(&executor, &format!("echo x > {deep}/k"))
            .await
            .ok
    );
    assert!(!project.run(&executor, "mv -f d/d/d free").await.ok);
}

#[tokio::test]
async fn an_approved_path_the_sandbox_already_protects_stays_protected() {
    let project = Project::with(&["private/token", "free/token"]);
    let home = project.root.join("home");
    std::fs::create_dir_all(home.join(".ssh")).expect("folder");
    std::fs::write(home.join(".ssh/id"), "held in .ssh").expect("key");
    let context = project
        .context(&[
            rule("private/*", Read, Ask),
            rule("free/*", Read, Ask),
            rule("~/.ssh/*", Read, Ask),
        ])
        .with_read_deny(vec![project.work().join("private")]);
    let executor = MacosExecutorFactory.create(&context).expect("executor");

    let key = home.join(".ssh/id").display().to_string();
    for (path, allowed) in [
        ("private/token", false),
        (&key, false),
        ("free/token", true),
    ] {
        let files = approved(&project, Read, &[path]);
        let read = format!("cat {path}");
        let ran = project.run_with(&executor, &read, files).await;
        assert_eq!(ran.ok, allowed, "{path}: {}", ran.output);
    }
}

/// An approval only leaves a path out of its own rule, so what keeps the project
/// unwritable still holds.
#[tokio::test]
async fn a_read_only_session_writes_nothing_an_approval_names() {
    let project = Project::with(&["migrations/1.sql", "keys/k.pem"]);
    let context = project
        .context(&[
            rule("migrations/**", Write, Ask),
            rule("**/*.pem", Read, Ask),
            rule("**/*.tmp", Write, Deny),
        ])
        .with_read_only(true);
    let executor = MacosExecutorFactory.create(&context).expect("executor");

    for path in ["migrations", "migrations/1.sql"] {
        for grant in [
            None,
            Some(Grant::Capabilities(Capabilities::new(
                vec![project.work().display().to_string()],
                None,
            ))),
            Some(Grant::Unsandboxed),
        ] {
            for command in [
                format!("echo x > {path}"),
                "echo x > migrations/2.sql".to_owned(),
                format!("mv -f {path} free"),
                format!("rm -rf {path}"),
            ] {
                let files = approved(&project, Write, &[path]);
                let ran = project
                    .spawn(&executor, project.work(), &command, files, grant.clone())
                    .await;
                assert!(!ran.ok, "{command} under {grant:?}: {}", ran.output);
            }
        }
    }
    let held = std::fs::read_to_string(project.work().join("migrations/1.sql"));
    assert_eq!(held.expect("held"), "held in migrations/1.sql\n");

    // The rules hold in it like in any session, and so does an approval to read.
    assert!(!project.run(&executor, "cat keys/k.pem").await.ok);
    assert!(!project.run(&executor, "echo x > $TMPDIR/a.tmp").await.ok);
    assert!(project.run(&executor, "echo x > $TMPDIR/a.txt").await.ok);
    let reading = approved(&project, Read, &["keys/k.pem"]);
    let ran = project.run_with(&executor, "cat keys/k.pem", reading).await;
    assert!(ran.ok, "{}", ran.output);
}

/// That worktree is the one checkout in the Servo home a session may write, and
/// file rules come after what opens it.
#[tokio::test]
async fn a_rule_holds_in_a_worktree_under_the_servo_home() {
    let root = home_scratch("file-rules-servo-worktree");
    let (_, own, _) = servo_home_worktrees(root.path());
    for file in ["db/1.sql", "keys/k.pem"] {
        let path = own.join(file);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        std::fs::write(path, "held").expect("file");
    }
    let context = context_in(root.path(), &own).with_file_rules(vec![
        rule("db/**", Write, Ask),
        rule("**/*.pem", Read, Deny),
    ]);
    let executor = MacosExecutorFactory.create(&context).expect("executor");

    for refused in [
        "echo x > db/1.sql",
        "mv -f db free",
        "cat keys/k.pem",
        "mv -f keys/k.pem free",
    ] {
        let (ok, output) = shell(&executor, &own, refused).await;
        assert!(!ok, "{refused}: {output}");
    }
    let free = "echo x > made && git add made && git commit -qm made";
    let (ok, output) = shell(&executor, &own, free).await;
    assert!(ok, "{output}");
}

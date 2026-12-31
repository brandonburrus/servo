use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::process::Command;

use super::super::testing::{repository, run};
use super::*;

/// A checkout, and the worktree of a fork of the session in it.
struct World {
    _temp: tempfile::TempDir,
    source: PathBuf,
    fork: PathBuf,
    start: String,
}

fn sandboxed(line: &str) -> Result<String, String> {
    let output = Command::new("bash").args(["-c", line]).output();
    let output = output.expect("bash runs");
    let printed = [output.stderr, output.stdout].concat();
    let printed = String::from_utf8_lossy(&printed).into_owned();
    if output.status.success() {
        Ok(printed)
    } else {
        Err(printed)
    }
}

fn commit(dir: &Path, message: &str) {
    run(dir, &["add", "-A"]);
    run(dir, &["commit", "-q", "-m", message]);
}

/// Run `body` with an empty folder to work in.
fn scratched<T>(body: impl FnOnce(Scratch<'_>) -> T) -> T {
    let temp = tempfile::tempdir().expect("scratch");
    body(Scratch {
        dir: temp.path(),
        unread: &|_| false,
    })
}

const FILES: [(&str, &str); 5] = [
    ("edited", "1\n2\n3\n4\n5\n6\n7\n8\n9\n"),
    ("removed", "gone soon\n"),
    ("old name", "a\nb\nc\nd\ne\nf\ng\nh\n"),
    ("sub/binary", "\u{0}\u{1}one"),
    (".servo.json", "{}\n"),
];

impl World {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("temp");
        let base = fs::canonicalize(temp.path()).expect("canonical");
        let (source, fork) = (base.join("proj"), base.join("the fork"));
        repository(&source, false);
        fs::create_dir(source.join("sub")).expect("dir");
        for (name, contents) in FILES {
            fs::write(source.join(name), contents).expect("written");
        }
        commit(&source, "files");
        let place = fork.to_str().expect("utf8");
        run(&source, &["worktree", "add", "-q", "-b", "agents/x", place]);
        let start = run(&source, &["rev-parse", "HEAD"]).trim().to_owned();
        Self {
            _temp: temp,
            source,
            fork,
            start,
        }
    }

    fn new_in_fork(&self, taken: Option<&str>) -> Result<Changes, Refusal> {
        let since = Since {
            start: &self.start,
            taken,
        };
        scratched(|scratch| Changes::in_fork(&self.fork, &self.source, since, scratch, &sandboxed))
    }

    fn take(&self, taken: Option<&str>) -> Changes {
        let changes = self.new_in_fork(taken).expect("compared");
        assert_eq!(apply(&changes), Vec::<String>::new());
        changes
    }

    /// Every kind of change, some of them committed.
    fn work_in_fork(&self) {
        let fork = &self.fork;
        fs::write(fork.join("edited"), "one\n2\n3\n4\n5\n6\n7\n8\n9\n").expect("written");
        fs::remove_file(fork.join("removed")).expect("removed");
        commit(fork, "some of it");
        fs::rename(fork.join("old name"), fork.join("new name")).expect("renamed");
        fs::write(fork.join("sub/binary"), "\u{0}\u{1}two").expect("written");
        fs::create_dir(fork.join("dir")).expect("dir");
        fs::write(fork.join("dir/script"), "#!/bin/sh\n").expect("written");
        let executable = fs::Permissions::from_mode(0o755);
        fs::set_permissions(fork.join("dir/script"), executable).expect("mode");
        symlink("edited", fork.join("link")).expect("link");
    }

    /// The files of the source, each with what is in it, and its index.
    fn state(&self) -> String {
        run(&self.source, &["diff", "HEAD", "--binary"])
            + &run(
                &self.source,
                &["status", "--porcelain=v1", "--untracked-files=all"],
            )
            + &run(&self.source, &["ls-files", "--stage"])
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.source.join(name)).expect("a file")
    }
}

fn apply(changes: &Changes) -> Vec<String> {
    scratched(|scratch| changes.apply(scratch, &sandboxed)).expect("applied")
}

fn listed(changes: &Changes) -> Vec<&str> {
    changes
        .files
        .iter()
        .map(|file| file.path.as_str())
        .collect()
}

/// Committed or not, everything new is brought, on top of what the owner is doing, and
/// what they staged stays as it is. Taken back, only their own work is left.
#[test]
fn everything_new_is_taken_and_can_be_taken_back() {
    let world = World::new();
    fs::write(
        world.source.join("edited"),
        "1\n2\n3\n4\n5\n6\n7\n8\nmine\n",
    )
    .expect("written");
    fs::write(world.source.join("staged"), "mine\n").expect("written");
    run(&world.source, &["add", "staged"]);
    let before = world.state();
    let index = fs::read(world.source.join(".git/index")).expect("an index");
    world.work_in_fork();

    let taken = world.take(None);

    let expected = [
        "dir/script",
        "edited",
        "link",
        "new name",
        "removed",
        "sub/binary",
    ];
    let mut names = listed(&taken);
    names.sort_unstable();
    assert_eq!(names, expected);
    assert_eq!(world.read("edited"), "one\n2\n3\n4\n5\n6\n7\n8\nmine\n");
    assert_eq!(world.read("new name"), FILES[2].1);
    assert!(!world.source.join("old name").exists());
    assert!(!world.source.join("removed").exists());
    assert_eq!(world.read("sub/binary"), "\u{0}\u{1}two");
    let link = fs::read_link(world.source.join("link")).expect("a link");
    assert_eq!(link, Path::new("edited"));
    let mode = fs::metadata(world.source.join("dir/script")).expect("a file");
    assert_eq!(mode.permissions().mode() & 0o111, 0o111);
    assert_eq!(
        fs::read(world.source.join(".git/index")).expect("an index"),
        index
    );

    let back = Changes::of_take(&world.source, &world.start, None, &taken.snapshot);
    let back = back.expect("compared");
    assert_eq!(back.files, taken.files);
    assert_eq!(apply(&back), Vec::<String>::new());
    assert_eq!(world.state(), before);
    // And taken once more.
    world.take(None);
    assert_eq!(world.read("sub/binary"), "\u{0}\u{1}two");
}

#[test]
fn a_second_take_brings_what_is_new_since_the_first() {
    let world = World::new();
    world.work_in_fork();
    let first = world.take(None);
    let again = world.new_in_fork(Some(&first.snapshot)).expect("compared");
    assert!(again.files.is_empty(), "{again:?}");
    assert_eq!(again.tree, first.tree);
    let before = world.state();

    commit(&world.fork, "the rest");
    fs::write(world.fork.join("link2"), "x\n").expect("written");
    let second = world.take(Some(&first.snapshot));
    assert_eq!(listed(&second), ["link2"]);

    let back = Changes::of_take(
        &world.source,
        &world.start,
        Some(&first.snapshot),
        &second.snapshot,
    );
    assert_eq!(apply(&back.expect("compared")), Vec::<String>::new());
    assert_eq!(world.state(), before);
}

/// One file that does not fit keeps the others out too, and each that does not is named.
#[test]
fn changes_that_do_not_all_fit_write_nothing() {
    let world = World::new();
    world.work_in_fork();
    fs::write(world.source.join("edited"), "uno\n2\n3\n4\n5\n6\n7\n8\n9\n").expect("written");
    fs::create_dir(world.source.join("dir")).expect("dir");
    fs::write(world.source.join("dir/script"), "mine\n").expect("written");
    let before = world.state();
    let changes = world.new_in_fork(None).expect("compared");
    let misfits = ["dir/script", "edited"];
    let named = scratched(|scratch| changes.misfits(scratch, &sandboxed));
    assert_eq!(named.expect("answered"), misfits);
    assert_eq!(apply(&changes), misfits);
    assert_eq!(world.state(), before);
    assert_eq!(world.read("dir/script"), "mine\n");
}

/// A disk that fills half way leaves what was there. Which file it is does not matter.
#[test]
fn changes_that_stop_half_way_are_put_back() {
    let world = World::new();
    fs::write(
        world.source.join("edited"),
        "1\n2\n3\n4\n5\n6\n7\n8\nmine\n",
    )
    .expect("written");
    let before = world.state();
    world.work_in_fork();
    let changes = world.new_in_fork(None).expect("compared");
    let breaking = |line: &str| match line.contains(" apply ") && !line.starts_with("LC_ALL") {
        true => {
            let source = world.source.clone();
            fs::remove_file(source.join("removed")).expect("removed");
            fs::write(source.join("edited"), "half").expect("written");
            fs::write(source.join("new name"), "half").expect("written");
            Err("fatal: No space left on device".to_owned())
        }
        false => sandboxed(line),
    };
    let refused = scratched(|scratch| changes.apply(scratch, &breaking));
    let refused = refused.expect_err("it stopped").problem;
    assert!(refused.contains("every file is as it was"), "{refused}");
    assert!(refused.contains("No space left"), "{refused}");
    assert_eq!(world.state(), before);
}

/// They are copied many at a time first, which must not mix up two of the same name.
#[test]
fn files_of_the_same_name_are_put_back_where_they_were() {
    let world = World::new();
    let names = [
        "a/mod",
        "b/mod",
        "b/MOD.x",
        "c/mod.X",
        "c/\u{e9}",
        "d/e\u{301}",
        "d/-n o",
    ];
    for name in names {
        for checkout in [&world.source, &world.fork] {
            let file = checkout.join(name);
            fs::create_dir_all(file.parent().expect("folder")).expect("dir");
            let whose = if *checkout == world.fork {
                "new"
            } else {
                "mine"
            };
            fs::write(file, format!("{name} {whose}\n")).expect("written");
        }
    }
    commit(&world.source, "the source has them too");
    let changes = Changes::between(
        &Repo::at(&world.source).expect("repo"),
        world.source.clone(),
        run(&world.source, &["rev-parse", "HEAD"]).trim().to_owned(),
        {
            commit(&world.fork, "changed");
            run(&world.fork, &["rev-parse", "HEAD"]).trim().to_owned()
        },
        Way::Into,
    )
    .expect("compared");
    assert_eq!(changes.files.len(), names.len());
    let before = world.state();
    let breaking = |line: &str| match line.contains(" apply ") && !line.starts_with("LC_ALL") {
        true => {
            for name in names {
                fs::remove_file(world.source.join(name)).expect("removed");
            }
            Err("fatal: No space left on device".to_owned())
        }
        false => sandboxed(line),
    };
    let refused = scratched(|scratch| changes.apply(scratch, &breaking));
    let refused = refused.expect_err("it stopped").problem;
    assert!(refused.contains("every file is as it was"), "{refused}");
    for name in names {
        assert_eq!(world.read(name), format!("{name} mine\n"));
    }
    assert_eq!(world.state(), before);
}

/// Neither the owner's settings for a diff nor those for a patch change what is brought.
#[test]
fn settings_of_the_owner_do_not_matter() {
    let world = World::new();
    for (key, value) in [
        ("diff.noprefix", "true"),
        ("diff.mnemonicPrefix", "true"),
        ("diff.renames", "copies"),
        ("diff.external", "false"),
        ("diff.context", "0"),
        ("color.ui", "always"),
        ("apply.whitespace", "error"),
        ("diff.ignoreSubmodules", "all"),
    ] {
        run(&world.source, &["config", key, value]);
    }
    world.work_in_fork();
    fs::write(world.fork.join("edited"), "1 \n2\n3\n4\n5\n6\n7\n8\n9\t \n").expect("written");
    world.take(None);
    assert_eq!(world.read("edited"), "1 \n2\n3\n4\n5\n6\n7\n8\n9\t \n");
}

/// Files that Servo reads are for the owner to change, and git takes a submodule along
/// only as a commit.
#[test]
fn some_changes_are_named_and_not_taken() {
    let world = World::new();
    fs::write(world.fork.join(".servo.json"), "{\"a\": 1}\n").expect("written");
    fs::write(world.fork.join("edited"), "x\n").expect("written");
    let module = world.fork.join("module");
    repository(&module, false);
    let taken = world.take(None);
    assert_eq!(listed(&taken), ["edited"]);
    assert_eq!(taken.left_out, [".servo.json", "module"]);
    assert_eq!(world.read(".servo.json"), "{}\n");
    assert!(!world.source.join("module").exists());
}

/// Commits of the source in the fork would come back as if the fork had made them.
#[test]
fn a_fork_that_was_merged_or_rebased_is_left_to_git() {
    for how in ["merge", "rebase"] {
        let world = World::new();
        fs::write(world.fork.join("in fork"), "x\n").expect("written");
        commit(&world.fork, "fork");
        fs::write(world.source.join("in source"), "x\n").expect("written");
        commit(&world.source, "source");
        world.new_in_fork(None).expect("each has its own commits");
        let main = run(&world.source, &["branch", "--show-current"]);
        run(&world.fork, &[how, "-q", main.trim()]);
        let refused = world
            .new_in_fork(None)
            .expect_err("it has a commit of the source");
        assert!(
            refused.problem.contains("merged or rebased"),
            "{how}: {refused}"
        );
    }
    let world = World::new();
    let head = run(&world.source, &["rev-parse", "HEAD"]);
    fs::write(world.source.join(".git/MERGE_HEAD"), head).expect("a merge");
    let refused = world.new_in_fork(None).expect_err("a merge");
    assert!(refused.problem.contains("in the middle of"), "{refused}");
}

/// The commit is kept from git's own cleaning, until it is taken back.
#[test]
fn what_was_taken_is_kept() {
    let world = World::new();
    world.work_in_fork();
    let taken = world.take(None);
    taken.note("ses_2", &sandboxed).expect("noted");
    run(&world.source, &["gc", "--quiet", "--prune=now"]);
    let back = Changes::of_take(&world.source, &world.start, None, &taken.snapshot);
    let back = back.expect("compared");
    back.note("ses_2", &sandboxed).expect("noted");
    assert_eq!(run(&world.source, &["for-each-ref", "refs/servo"]), "");
}

#[test]
fn nothing_is_written_through_a_link_that_a_command_left() {
    let world = World::new();
    world.work_in_fork();
    let changes = world.new_in_fork(None).expect("compared");
    let temp = tempfile::tempdir().expect("temp");
    let elsewhere = temp.path().join("elsewhere");
    fs::write(&elsewhere, "as it was").expect("written");
    scratched(|scratch| {
        // What the first command runs, such as a filter, can write to the folder too.
        let leaves_links = |line: &str| {
            for name in ["copy.sh", "back.sh"] {
                let _ = symlink(&elsewhere, scratch.dir.join(name));
            }
            sandboxed(line)
        };
        assert_eq!(changes.apply(scratch, &leaves_links), Ok(Vec::new()));
        assert!(scratch.write("copy.sh", "x").is_ok(), "one is replaced");
    });
    let kept = fs::read_to_string(&elsewhere).expect("a file");
    assert_eq!(kept, "as it was");
    assert!(world.read("edited").starts_with("one"));
}

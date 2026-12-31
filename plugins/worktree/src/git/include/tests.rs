use std::os::unix::fs::symlink;
use std::time::{Duration, SystemTime};

use tempfile::TempDir;

use super::super::testing::{commit, repository, run};
use super::*;

/// A repository whose main checkout ignores `.env`, `*.local`, and `deps/`, with a new
/// worktree of it.
struct World {
    _temp: TempDir,
    main: PathBuf,
    tree: PathBuf,
}

impl World {
    fn new(patterns: &str) -> Self {
        let temp = tempfile::tempdir().expect("temp");
        let base = fs::canonicalize(temp.path()).expect("canonical");
        let main = base.join("proj");
        repository(&main, false);
        commit(&main, ".gitignore", ".env\n*.local\ndeps/\n", "ignore");
        let made = super::super::add(&main, &base.join("trees"), None, "").expect("a worktree");
        let world = Self {
            _temp: temp,
            main,
            tree: made.path,
        };
        world.write(INCLUDE_FILE, patterns);
        world
    }

    fn write(&self, name: &str, text: &str) {
        let file = self.main.join(name);
        fs::create_dir_all(file.parent().expect("a folder")).expect("folders");
        fs::write(file, text).expect("a file");
    }

    fn copy(&self) -> Included {
        copy_included(&self.main, &self.tree, &|_| false)
    }

    fn read(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.tree.join(name)).ok()
    }
}

fn files(names: &[&str]) -> Included {
    Included {
        files: names.iter().map(|name| (*name).to_owned()).collect(),
        problems: Vec::new(),
    }
}

#[test]
fn a_file_is_copied_when_it_is_named_and_ignored() {
    let world = World::new("# secrets\n.env\nnotes.txt\n/deps/\n!deps/skip.js\nseed\n");
    world.write(".env", "KEY=1");
    world.write("app/.env", "KEY=2");
    world.write("mine.local", "not named");
    world.write("notes.txt", "not ignored");
    world.write("deps/a/run.sh", "#!/bin/sh");
    let run_file = world.main.join("deps/a/run.sh");
    fs::set_permissions(&run_file, fs::Permissions::from_mode(0o755)).expect("mode");
    let long_ago = SystemTime::now() - Duration::from_secs(1000);
    File::open(&run_file)
        .and_then(|file| file.set_modified(long_ago))
        .expect("time");

    assert_eq!(world.copy(), files(&[".env", "app/.env", "deps/a/run.sh"]));
    assert_eq!(world.read("app/.env").as_deref(), Some("KEY=2"));
    assert_eq!(world.read("notes.txt"), None);
    assert_eq!(world.read("mine.local"), None);
    let copy = world.tree.join("deps/a/run.sh").metadata().expect("a copy");
    assert_eq!(copy.permissions().mode() & 0o777, 0o755);
    assert_eq!(copy.modified().expect("a time"), long_ago);
    assert!(run(&world.tree, &["status", "--porcelain"]).is_empty());
}

#[test]
fn without_the_file_or_a_pattern_nothing_is_copied() {
    let world = World::new("\n");
    world.write(".env", "KEY=1");
    assert_eq!(world.copy(), Included::default());
    fs::remove_file(world.main.join(INCLUDE_FILE)).expect("removed");
    assert_eq!(world.copy(), Included::default());
    // A link could lead to a file of the owner's that says something else.
    world.write("patterns", ".env");
    symlink("patterns", world.main.join(INCLUDE_FILE)).expect("a link");
    let refused = world.copy();
    assert!(refused.files.is_empty());
    assert!(refused.problems[0].starts_with("The files that .worktreeinclude names were not"));
}

#[test]
fn no_link_is_followed_or_copied_and_no_file_is_replaced() {
    let world = World::new(".env\n*.local\ndeps/\n");
    let outside = world.main.with_file_name("outside");
    fs::create_dir(&outside).expect("a folder");
    fs::write(outside.join("secret"), "secret").expect("a file");
    symlink(outside.join("secret"), world.main.join(".env")).expect("a link");
    symlink(&outside, world.main.join("deps")).expect("a link");
    world.write("there.local", "new");
    world.write("way/in.local", "through");
    fs::write(world.tree.join("there.local"), "old").expect("a file");
    symlink(&outside, world.tree.join("way")).expect("a link");

    let included = world.copy();
    assert!(included.files.is_empty(), "{included:?}");
    assert_eq!(world.read("there.local").as_deref(), Some("old"));
    assert!(!outside.join("in.local").exists());
    assert_eq!(
        included.problems,
        [
            "1 of the files that .worktreeinclude names could not be copied, the first of them \
             way/in.local: a link or a file is in its way"
        ]
    );
}

#[test]
fn a_file_the_model_may_not_read_is_left_out() {
    let world = World::new(".env\n*.local\n");
    world.write(".env", "KEY=1");
    world.write("a.local", "a");
    let secret = world.main.join(".env");
    let included = copy_included(&world.main, &world.tree, &|file| file == secret);
    assert_eq!(included, files(&["a.local"]));
}

/// The branch can have another `.gitignore`, and then the next commit would have the file.
#[test]
fn a_copy_that_git_would_not_ignore_there_is_taken_back() {
    let world = World::new(".env\nnew/\n*.local\n");
    fs::write(world.main.join(".gitignore"), ".env\nnew/\n*.local\n").expect("written");
    world.write(".env", "KEY=1");
    world.write("new/deep/secret", "s");
    assert_eq!(world.copy(), files(&[".env"]));
    assert!(!world.tree.join("new").exists());
}

#[test]
fn copying_stops_at_the_limits() {
    let world = World::new("*.local\n");
    for name in ["a", "b", "c"] {
        world.write(&format!("{name}.local"), "four");
    }
    let within = |files, bytes| {
        let temp = World::new("");
        let room = Room { files, bytes };
        copy_within(&world.main, &temp.tree, &|_| false, room).expect("copied")
    };
    assert_eq!(within(3, 12).problems, Vec::<String>::new());
    for stopped in [within(2, 100), within(9, 11)] {
        assert_eq!(stopped.files, ["a.local", "b.local"]);
        assert!(stopped.problems[0].contains("stopped after 2 files"));
    }
}

#[test]
fn a_copy_counts_as_the_owners_file_once_it_changed() {
    let world = World::new(".env\na.local\n");
    world.write(".env", "KEY=1");
    world.write("a.local", "a");
    world.copy();
    let holds = || super::super::agent::holds(&world.tree).expect("known");
    assert_eq!(holds(), None);
    fs::remove_file(world.tree.join("a.local")).expect("removed");
    assert_eq!(holds(), None);
    fs::write(world.tree.join(".env"), "KEY=2").expect("written");
    assert_eq!(holds(), Some("a file that git ignores"));

    let world = World::new(".env\n");
    world.write(".env", "KEY=1");
    world.copy();
    fs::write(world.tree.join("own.local"), "mine").expect("written");
    let holds = super::super::agent::holds(&world.tree).expect("known");
    assert_eq!(holds, Some("a file that git ignores"));
}

#[test]
fn many_copies_are_named_by_their_folders() {
    let few = files(&[".env", "app/.env"]);
    assert_eq!(few.named(), [".env", "app/.env"]);
    assert_eq!(
        few.line().as_deref(),
        Some("Copied .env and app/.env, which git ignores and .worktreeinclude names")
    );
    assert_eq!(Included::default().line(), None);
    let mut many = files(&[".env"]);
    many.files
        .extend((0..20).map(|at| format!("node_modules/{at}")));
    assert_eq!(many.named(), [".env", "node_modules/"]);
    many.files.extend((0..20).map(|at| format!("{at}.local")));
    assert_eq!(many.named().len(), 11);
    assert_eq!(many.named()[10], "12 more");
}

const IGNORED: Option<&str> = Some("a file that git ignores");

fn holds(world: &World) -> Option<&'static str> {
    super::super::agent::holds(&world.tree).expect("known")
}

fn record(world: &World) -> PathBuf {
    record_of(&world.tree).expect("a worktree")
}

/// git names only the folder then, and never the file.
#[test]
fn a_changed_copy_in_an_ignored_folder_keeps_the_worktree() {
    let world = World::new("deps/\n");
    world.write("deps/a/config", "one");
    world.write("deps/b", "b");
    world.copy();
    fs::write(world.tree.join("deps/built"), "output").expect("written");
    assert_eq!(holds(&world), None);
    fs::remove_file(world.tree.join("deps/b")).expect("removed");
    assert_eq!(holds(&world), None);
    fs::write(world.tree.join("deps/a/config"), "mine").expect("written");
    assert_eq!(holds(&world), IGNORED);
    // Nor is a folder that became a file anything of the owner's in the copy.
    fs::remove_dir_all(world.tree.join("deps/a")).expect("removed");
    fs::write(world.tree.join("deps/a"), "").expect("written");
    assert_eq!(holds(&world), None);
}

#[test]
fn a_record_that_does_not_say_what_was_copied_keeps_the_worktree() {
    let world = World::new("deps/\n");
    world.write("deps/a", "a");
    world.copy();
    let record = record(&world);
    let good = fs::read(&record).expect("a record");
    let away = world.main.with_file_name("away");
    fs::write(&away, &good).expect("written");

    for text in ["", "[]", r#"{"../proj/seed":[0,0]}"#, r#"{"/etc":[0,0]}"#] {
        fs::write(&record, text).expect("written");
        assert_eq!(holds(&world), IGNORED, "{text}");
    }
    File::create(&record)
        .and_then(|file| file.set_len(MOST_RECORD_BYTES + 1))
        .expect("a large file");
    assert_eq!(holds(&world), IGNORED);
    fs::remove_file(&record).expect("removed");
    symlink(&away, &record).expect("a link");
    assert_eq!(holds(&world), IGNORED);
    fs::remove_file(&record).expect("removed");
    fs::create_dir(&record).expect("a folder");
    assert_eq!(holds(&world), IGNORED);

    fs::remove_dir(&record).expect("removed");
    fs::write(&record, &good).expect("written");
    assert_eq!(holds(&world), None);
}

#[test]
fn copies_that_cannot_be_written_down_are_taken_back() {
    let world = World::new("deps/\n");
    world.write("deps/a/b", "b");
    fs::create_dir(record(&world)).expect("in its way");
    let included = world.copy();
    assert!(included.files.is_empty(), "{included:?}");
    assert!(included.problems[0].contains("could not be written down"));
    assert!(!world.tree.join("deps").exists());
}

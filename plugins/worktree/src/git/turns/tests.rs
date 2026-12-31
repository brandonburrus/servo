use std::os::unix::fs::PermissionsExt as _;
use std::process::Command;

use super::super::agent::{Owner, Sandboxes, start};
use super::super::testing::{commit, repository, run};
use super::*;

/// A repository `proj` with a README, and the plugin's folder of a session.
struct World {
    _temp: tempfile::TempDir,
    base: PathBuf,
    repo: PathBuf,
    dir: PathBuf,
}

/// Run `line` the way the host's sandbox does, less the confinement. A program can tell it
/// was started from here by `IN_SANDBOX`.
fn sandboxed(line: &str) -> Result<String, String> {
    let output = Command::new("bash")
        .args(["-c", line])
        .env("IN_SANDBOX", "1")
        .output()
        .expect("bash runs");
    let printed = [output.stderr, output.stdout].concat();
    let printed = String::from_utf8_lossy(&printed).into_owned();
    if output.status.success() {
        Ok(printed)
    } else {
        Err(printed)
    }
}

fn session(room: &dyn Fn() -> StorageRoom) -> Session<'_> {
    Session {
        sandbox: &sandboxed,
        confined: true,
        room,
    }
}

impl World {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("temp");
        let base = fs::canonicalize(temp.path()).expect("canonical");
        // Git parts folders of objects by a colon.
        let (repo, dir) = (base.join("proj"), base.join("ses: 1"));
        repository(&repo, false);
        fs::create_dir(&dir).expect("dir");
        Self {
            _temp: temp,
            base,
            repo,
            dir,
        }
    }

    fn write(&self, file: &str, contents: &str) {
        fs::write(self.repo.join(file), contents).expect("written");
    }

    fn ends(&self, turn: &str) {
        self.ends_keeping(turn, 100);
    }

    fn ends_keeping(&self, turn: &str, most: usize) {
        record(
            &self.dir,
            &self.repo,
            turn,
            most,
            session(&|| StorageRoom::Free),
        )
        .expect("recorded");
    }

    /// End `turn` where the host gives `answers` when it is asked for room, and then that
    /// there is some.
    fn ends_with(&self, turn: &str, answers: &[StorageRoom]) {
        let left = std::cell::RefCell::new(answers.iter().cloned());
        let room = || left.borrow_mut().next().unwrap_or(StorageRoom::Free);
        record(&self.dir, &self.repo, turn, 100, session(&room)).expect("recorded");
        assert_eq!(left.borrow().len(), 0, "all were asked for");
    }

    fn find(&self, turn: &str) -> Result<Snapshot, String> {
        find(&self.dir, &self.repo, turn, &|_| false).expect("git answers")
    }

    fn known(&self, turn: &str) -> Snapshot {
        self.find(turn).expect("known")
    }

    /// The files that are not as `turn` left them.
    fn changed(&self, turn: &str) -> Vec<String> {
        let scratch = tempfile::tempdir().expect("scratch");
        let scratch = Scratch {
            dir: scratch.path(),
            unread: &|_| false,
        };
        self.known(turn)
            .changed(&self.repo, scratch, &sandboxed)
            .expect("compared")
            .into_iter()
            .map(|file| file.path)
            .collect()
    }

    /// Every object, ref and index of the repository.
    fn state(&self) -> String {
        let git = self.repo.join(".git");
        run(
            &self.repo,
            &["cat-file", "--batch-all-objects", "--batch-check"],
        ) + &run(&self.repo, &["for-each-ref"])
            + &format!("{:?}", fs::read(git.join("index")).expect("index"))
    }

    /// Start a fork from the files of `turn`, and give the commit it starts at.
    fn fork(&self, turn: &str) -> String {
        let scratch = tempfile::tempdir().expect("scratch");
        let snapshot = self.known(turn);
        start(
            &self.repo,
            &self.base.join("trees"),
            Owner::Fork("agents", Some(&snapshot)),
            turn,
            Scratch {
                dir: scratch.path(),
                unread: &|_| false,
            },
            Sandboxes {
                files: &sandboxed,
                refs: &sandboxed,
            },
        )
        .expect("started")
        .worktree
        .start
    }

    fn show(&self, what: &str) -> String {
        run(&self.repo, &["show", what])
    }
}

/// A turn is recorded with nothing written in the repository, and a fork gets its files on
/// top of the commit that was checked out then.
#[test]
fn a_fork_starts_with_the_files_a_turn_left() {
    let world = World::new();
    world.write("README", "one\n");
    world.write("new", "one\n");
    let before = world.state();
    world.ends("turn_1");
    assert_eq!(world.state(), before);
    assert_eq!(world.changed("turn_1"), Vec::<String>::new());

    let head = run(&world.repo, &["rev-parse", "HEAD"]);
    commit(&world.repo, "README", "two\n", "second");
    fs::remove_file(world.repo.join("new")).expect("removed");
    world.write("later", "two\n");
    let before = world.state();
    assert_eq!(world.changed("turn_1"), ["README", "later", "new"]);
    assert_eq!(world.state(), before);

    let start = world.fork("turn_1");
    assert_eq!(run(&world.repo, &["rev-parse", &format!("{start}^")]), head);
    assert_eq!(world.show(&format!("{start}:README")), "one\n");
    assert_eq!(world.show(&format!("{start}:new")), "one\n");
    // All of it is in the repository now.
    fs::remove_dir_all(&world.dir).expect("removed");
    run(&world.repo, &["gc", "--quiet", "--prune=now"]);
    run(&world.repo, &["fsck", "--strict"]);
    assert_eq!(world.show(&format!("{start}:new")), "one\n");
}

/// Nothing was uncommitted, so the fork starts at the commit that was checked out.
#[test]
fn a_turn_with_nothing_uncommitted_is_its_commit() {
    let world = World::new();
    let head = run(&world.repo, &["rev-parse", "HEAD"]);
    world.ends("turn_1");
    commit(&world.repo, "README", "two\n", "second");
    assert_eq!(world.changed("turn_1"), ["README"]);
    assert_eq!(world.fork("turn_1"), head.trim());
}

/// Git's objects are named another way in such a repository, and nothing could be borrowed
/// from it by one of the usual kind.
#[test]
fn a_repository_with_the_longer_hashes_is_recorded() {
    let world = World::new();
    fs::remove_dir_all(&world.repo).expect("removed");
    fs::create_dir(&world.repo).expect("dir");
    run(&world.repo, &["init", "--quiet", "--object-format=sha256"]);
    commit(&world.repo, "README", "hello\n", "first");
    world.write("new", "one\n");
    world.ends("turn_1");
    let start = world.fork("turn_1");
    assert_eq!(start.len(), 64);
    assert_eq!(world.show(&format!("{start}:new")), "one\n");
}

/// What a commit has to hold: a nested repository's commit, a tracked file that is ignored,
/// and what a filter makes of a file. The filter is the project's, so it runs in the sandbox.
#[test]
fn a_fork_can_be_merged_without_losing_what_git_tracks() {
    let world = World::new();
    let filter = world.base.join("filter");
    fs::write(
        &filter,
        "#!/bin/sh\n[ -n \"$IN_SANDBOX\" ] || exit 1\ntr a-z A-Z\n",
    )
    .expect("written");
    fs::set_permissions(&filter, fs::Permissions::from_mode(0o755)).expect("mode");
    world.write(".gitattributes", "*.up filter=up\n");
    world.write(".gitignore", "kept.log\n");
    world.write("kept.log", "log\n");
    let nested = world.repo.join("nested");
    repository(&nested, false);
    run(&world.repo, &["add", "--force", "."]);
    run(&world.repo, &["commit", "--quiet", "-m", "all"]);
    let filter = filter.to_str().expect("UTF-8");
    run(&world.repo, &["config", "filter.up.clean", filter]);
    run(&world.repo, &["config", "filter.up.required", "true"]);
    let nested = run(&nested, &["rev-parse", "HEAD"]);

    world.write("a.up", "loud\n");
    world.ends("turn_1");
    let start = world.fork("turn_1");
    let tree = run(&world.repo, &["ls-tree", "-r", &start]);
    assert!(tree.contains(nested.trim()), "{tree}");
    assert!(tree.contains("kept.log"), "{tree}");
    assert_eq!(world.show(&format!("{start}:a.up")), "LOUD\n");
}

/// Each reason not to know the files of a turn is kept with it, or found when it is asked.
#[test]
fn a_turn_whose_files_are_not_known_says_why() {
    let world = World::new();
    let why = |turn: &str| world.find(turn).expect_err("not known");
    assert_eq!(why("turn_0"), "none were recorded when it ended");

    let merging = world.repo.join(".git/MERGE_HEAD");
    fs::write(&merging, run(&world.repo, &["rev-parse", "HEAD"])).expect("merging");
    world.ends("turn_1");
    fs::remove_file(merging).expect("over");
    assert!(
        why("turn_1").ends_with("is in the middle of a merge"),
        "{}",
        why("turn_1")
    );

    let big = fs::File::create(world.repo.join("big")).expect("made");
    big.set_len(MOST_ADDED + 1).expect("sized");
    world.ends("turn_2");
    assert_eq!(why("turn_2"), "more than 100 MiB was uncommitted then");
    fs::remove_file(world.repo.join("big")).expect("removed");

    let failing = Session {
        sandbox: &|_| Err("warning: hm\nfatal: no space left on device\n".to_owned()),
        ..session(&|| StorageRoom::Free)
    };
    record(&world.dir, &world.repo, "turn_3", 100, failing).expect("recorded");
    assert_eq!(why("turn_3"), "no space left on device");

    world.write("secret", "mine\n");
    world.ends("turn_4");
    let guarded = |file: &Path| file.ends_with("secret");
    let found = find(&world.dir, &world.repo, "turn_4", &guarded).expect("git answers");
    assert_eq!(
        found.expect_err("guarded"),
        "\"secret\" had changed, which the agent may not read"
    );

    // The commit that was checked out is replaced, and then really gone.
    commit(&world.repo, "README", "two\n", "second");
    world.ends("turn_5");
    run(&world.repo, &["reset", "--quiet", "--hard", "HEAD^"]);
    run(&world.repo, &["reflog", "expire", "--expire=now", "--all"]);
    run(&world.repo, &["gc", "--quiet", "--prune=now"]);
    assert_eq!(
        why("turn_5"),
        "the commit that was checked out then is gone"
    );

    // What was only staged is borrowed, and git may clean that up as well.
    world.write("staged", "one\n");
    run(&world.repo, &["add", "staged"]);
    world.ends("turn_6");
    run(&world.repo, &["reset", "--quiet"]);
    run(&world.repo, &["gc", "--quiet", "--prune=now"]);
    assert_eq!(why("turn_6"), "not all of them are there any more");
}

/// A session that is moved to another repository starts over, since nothing it kept can be
/// read from there.
#[test]
fn another_repository_starts_over() {
    let world = World::new();
    world.write("new", "one\n");
    world.ends("turn_1");
    let other = world.base.join("other");
    repository(&other, false);
    let elsewhere = "the session worked in another repository then";
    let found = find(&world.dir, &other, "turn_1", &|_| false).expect("git answers");
    assert!(found.expect_err("elsewhere").starts_with(elsewhere));

    record(
        &world.dir,
        &other,
        "turn_2",
        100,
        session(&|| StorageRoom::Free),
    )
    .expect("recorded");
    let found = |turn: &str| find(&world.dir, &other, turn, &|_| false).expect("git answers");
    assert_eq!(found("turn_1").expect_err("elsewhere"), elsewhere);
    assert!(found("turn_2").is_ok());
}

/// A record that cannot be read is no reason to delete what the turns before it left.
#[test]
fn an_unreadable_record_leaves_the_files_alone() {
    let world = World::new();
    world.write("new", "one\n");
    world.ends("turn_1");
    let record_file = world.dir.join(RECORD);
    fs::write(&record_file, "{\"turns\": [{\"id\": 7}]}").expect("written");
    let before = fs::read(&record_file).expect("read");
    let refused = record(
        &world.dir,
        &world.repo,
        "turn_2",
        100,
        session(&|| StorageRoom::Free),
    )
    .expect_err("unreadable");
    assert!(
        refused.problem.starts_with("could not read "),
        "{}",
        refused.problem
    );
    assert_eq!(fs::read(&record_file).expect("read"), before);
    assert!(world.dir.join(STORE).join("objects").exists());
    assert!(!is_stored(&world.dir));
}

/// The list is read at every command, so it does not grow with the session.
#[test]
fn old_turns_leave_the_record() {
    let world = World::new();
    for turn in 0..LET_GO + 5 {
        world.ends_keeping(&format!("turn_{turn}"), 2);
    }
    let record = Record::read(&world.dir).expect("readable");
    assert_eq!(record.turns.len(), LET_GO + 2);
    let found = find(&world.dir, &world.repo, "turn_0", &|_| false).expect("git answers");
    assert_eq!(found.expect_err("dropped"), "they are no longer kept");
}

/// Only the latest are kept, what the others had goes, and what is left can still be read.
#[test]
fn the_oldest_turns_are_let_go() {
    let world = World::new();
    let size = || {
        let objects = world.dir.join(STORE).join("objects");
        let count = |dir: fs::DirEntry| fs::read_dir(dir.path()).expect("listed").count();
        fs::read_dir(objects)
            .expect("listed")
            .map(|dir| count(dir.expect("entry")))
            .sum::<usize>()
    };
    let turns = 2 + LET_GO;
    for turn in 1..=turns {
        world.write("new", &format!("{turn}\n"));
        world.ends_keeping(&format!("turn_{turn}"), 2);
    }
    assert!(size() <= 4, "{}", size());
    assert_eq!(
        world.find("turn_1").expect_err("let go"),
        "only those of the latest 2 turns are kept"
    );
    for turn in [turns - 1, turns] {
        let start = world.fork(&format!("turn_{turn}"));
        assert_eq!(world.show(&format!("{start}:new")), format!("{turn}\n"));
    }
}

/// A fork can be forked at a turn it was given, also when its source is gone.
#[test]
fn a_fork_is_given_the_turns_it_keeps() {
    let world = World::new();
    for turn in 1..=3 {
        world.write("new", &format!("{turn}\n"));
        world.ends(&format!("turn_{turn}"));
    }
    let to = world.base.join("ses_2");
    hand_on(&world.dir, &to, &["turn_1", "turn_2"]).expect("handed on");
    fs::remove_dir_all(&world.dir).expect("removed");
    fs::rename(&to, &world.dir).expect("renamed");

    assert!(world.find("turn_3").is_err());
    let start = world.fork("turn_2");
    assert_eq!(world.show(&format!("{start}:new")), "2\n");
    // The next turn clears what only the third had.
    world.ends("turn_4");
    assert_eq!(world.changed("turn_1"), ["new"]);
}

/// Over the limit of the session the oldest turns go, and only as many as it takes.
#[test]
fn the_oldest_turns_make_room() {
    let world = World::new();
    // Large and unlike each other, so that a pack is not mostly its own index.
    let files = |turn: u64| -> String {
        std::iter::successors(Some(turn), |last| {
            Some(last.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(turn))
        })
        .take(2_000)
        .map(|number| format!("{number}\n"))
        .collect()
    };
    for turn in 1..=8 {
        world.write("new", &files(turn));
        world.ends(&format!("turn_{turn}"));
    }
    world.write("new", &files(9));
    world.ends_with("turn_9", &[StorageRoom::Trim(1)]);
    for turn in 1..=2 {
        assert_eq!(
            world.find(&format!("turn_{turn}")).expect_err("gone"),
            REMOVED
        );
    }
    for turn in 3..=9 {
        let start = world.fork(&format!("turn_{turn}"));
        assert_eq!(world.show(&format!("{start}:new")), files(turn));
    }

    world.ends_with("turn_10", &[StorageRoom::Trim(u64::MAX)]);
    assert_eq!(world.find("turn_9").expect_err("gone"), REMOVED);
    let start = world.fork("turn_10");
    assert_eq!(world.show(&format!("{start}:new")), files(9));
}

/// A turn that there is no room for says why, and the next one is recorded again.
#[test]
fn a_turn_without_room_is_not_recorded() {
    let world = World::new();
    world.write("new", "1\n");
    let full = StorageRoom::Stop("the disk is full".to_owned());
    world.ends_with("turn_1", std::slice::from_ref(&full));
    assert_eq!(
        world.find("turn_1").expect_err("no room"),
        "the disk is full"
    );
    // Nothing is there to drop, and the host is asked once more for what else can go.
    world.ends_with("turn_2", &[StorageRoom::Trim(1), StorageRoom::Trim(1)]);
    assert_eq!(
        world.find("turn_2").expect_err("no room"),
        "there was no more room for them"
    );
    world.ends_with("turn_3", &[]);
    world.ends_with("turn_4", &[full]);
    assert!(world.find("turn_3").is_ok());
}

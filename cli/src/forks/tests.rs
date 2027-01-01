//! Forks over a real git and a home of the test's own. What a fork's session does in its
//! worktree is in the end-to-end tests.

use std::path::Path;

use servo_agent_core::{ProjectContent, TrustStore};
use servo_agent_plugin_sdk::{ForkOpts, Sessions as _};

use super::*;
use crate::manager::Manager;
use crate::tests::{in_throwaway_home, store_session};
use crate::worktree::testing::{git_in, repository};

const SOURCE: &str = "20261218-100000-abcd";

/// A home with a stored session, and the repository it works in.
struct World {
    home: PathBuf,
    project: PathBuf,
}

impl World {
    /// The session works in `folder` of the project.
    fn at(root: &Path, folder: &str) -> Self {
        let home = root.join("home/.servo");
        let project = root.join("project").canonicalize().expect("a folder");
        repository(&project, false);
        let cwd = project.join(folder);
        std::fs::create_dir_all(&cwd).expect("a folder");
        store_session(root, SOURCE, cwd.to_str().expect("utf8"));
        Self { home, project }
    }

    fn fork(&self, here: bool) -> servo_agent_plugin_sdk::Result<Forked> {
        let sessions = Manager::with_policy(servo_agent_core::ProjectConfigPolicy::RequireTrust);
        let asked = sessions.fork(ForkOpts::new(SOURCE).with_here(here));
        crate::driving_runtime().expect("a runtime").block_on(asked)
    }

    fn fork_of(&self, source: &SessionId) -> Forked {
        let store = SessionStore::new(&self.home);
        let opts = ForkOpts::new(source.to_string());
        Asked::of(&store, source, &opts, &Given::default())
            .fork()
            .expect("a fork")
    }

    fn refs(&self) -> String {
        git_in(&self.project, &["for-each-ref", "refs/servo"])
    }

    fn worktrees(&self) -> usize {
        let listed = git_in(&self.project, &["worktree", "list", "--porcelain"]);
        listed.matches("worktree ").count() - 1
    }

    fn stored(&self) -> usize {
        let sessions = std::fs::read_dir(self.home.join("sessions"));
        sessions.expect("a store").count()
    }
}

/// Run `body` over a session that works in `folder`.
fn forking(test: &str, folder: &str, body: impl FnOnce(World)) {
    let test = format!("forks::tests::{test}");
    in_throwaway_home(&test, &[], |root| body(World::at(root, folder)));
}

/// A folder that holds nothing git knows is made in the worktree, and dropping the fork
/// takes back everything that was made for it.
#[test]
fn a_fork_has_a_worktree_until_it_is_dropped() {
    forking(
        "a_fork_has_a_worktree_until_it_is_dropped",
        "scratch",
        |world| {
            std::fs::write(world.project.join("README"), "changed\n").expect("write");
            let forked = world.fork(false).expect("a fork");

            let place = forked.from.workspace.clone().expect("where it works");
            let root = PathBuf::from(place.worktree.expect("a worktree"));
            assert_eq!(place.files, ForkedFiles::Now);
            assert!(root.join("scratch").is_dir());
            let read = std::fs::read_to_string(root.join("README"));
            assert_eq!(read.expect("a file"), "changed\n");
            let facts = facts(&forked);
            assert_eq!(facts[0], ("Worktree", root.display().to_string()));
            assert_eq!(facts[1], ("Branch", place.branch.expect("a branch")));
            assert_eq!(world.worktrees(), 1);
            assert!(!world.refs().is_empty());

            sessions::drop_fork(&forked.id, &Given::default());
            assert_eq!(world.worktrees(), 0);
            assert!(!root.exists());
            assert_eq!(world.refs(), "");
            assert_eq!(git_in(&world.project, &["branch"]).lines().count(), 1);
            assert_eq!(world.stored(), 1);
        },
    );
}

/// Asked for, it is not explained. Dropping one that shares a folder leaves the folder.
#[test]
fn a_fork_in_place_is_explained_only_when_nobody_asked_for_it() {
    forking(
        "a_fork_in_place_is_explained_only_when_nobody_asked_for_it",
        "",
        |world| {
            let asked = world.fork(true).expect("a fork");
            assert!(asked.notes.is_empty(), "{:?}", asked.notes);
            assert!(facts(&asked).is_empty());

            let off = r#"{"worktree": {"disabled": true}}"#;
            std::fs::write(world.home.join("config.json"), off).expect("write");
            let forked = world.fork(false).expect("a fork");
            assert_eq!(
                forked.notes,
                ["It works in the same folder as its source, because the worktree plugin is off."]
            );
            assert_eq!(world.worktrees(), 0);
            sessions::drop_fork(&forked.id, &Given::default());
            assert!(world.project.join("README").exists());
        },
    );
}

/// A log that cannot be written takes the worktree that was made for it back.
#[test]
fn a_fork_that_is_not_stored_leaves_no_worktree() {
    forking(
        "a_fork_that_is_not_stored_leaves_no_worktree",
        "",
        |world| {
            let store = SessionStore::new(&world.home);
            let source = SessionId::from(SOURCE);
            let mut made = None;
            let mut notes = Vec::new();
            let id = SessionId::from("20261218-100000-ffff");
            let (opts, given) = (ForkOpts::new(SOURCE), Given::default());
            let asked = Asked::of(&store, &source, &opts, &given);
            let point = store.fork_point(&source, None).expect("a finished turn");
            let place = asked.place(&id, &point, &mut made, &mut notes);
            assert!(place.expect("no failure").is_ok());
            assert_eq!(world.worktrees(), 1);
            let (id, Made { ground, held }) = made.expect("it was made");
            ground.unfork(&held, &id);
            assert_eq!(world.worktrees(), 0);

            let opts = opts.at(9);
            let error = Asked::of(&store, &source, &opts, &given)
                .fork()
                .expect_err("no such turn");
            assert!(error.message().contains("turn 9"), "{}", error.message());
            assert_eq!(world.worktrees(), 0);
            assert_eq!(world.refs(), "");
        },
    );
}

/// An unused worktree goes, is made again for the session that works in it with the folder
/// it works in, and is left alone for one that was moved out of it.
#[test]
fn an_unused_worktree_goes_and_comes_back() {
    forking(
        "an_unused_worktree_goes_and_comes_back",
        "scratch",
        |world| {
            let store = SessionStore::new(&world.home);
            let given = Given::default();
            let forked = world.fork(false).expect("a fork");
            let meta = |store: &SessionStore| store.open(&forked.id).expect("it opens").meta();
            let cwd = PathBuf::from(meta(&store).cwd);
            assert!(cwd.is_dir());

            let of_it = world.fork_of(&forked.id);
            tidy(&store, &forked.id, &given);
            assert_eq!(world.worktrees(), 2, "another was forked from it");
            sessions::drop_fork(&of_it.id, &given);
            tidy(&store, &forked.id, &given);
            assert_eq!(world.worktrees(), 0);

            come_back(&meta(&store), &given).expect("made again");
            assert!(cwd.is_dir());
            assert_eq!(world.worktrees(), 1);
            come_back(&meta(&store), &given).expect("it is there");
            tidy(&store, &forked.id, &given);
            assert_eq!(world.worktrees(), 0);

            let open = store.open(&forked.id).expect("it opens");
            let elsewhere = world.project.to_str().expect("utf8");
            store.record_move(open, elsewhere).expect("moved");
            come_back(&meta(&store), &given).expect("nothing to do");
            assert_eq!(world.worktrees(), 0);
        },
    );
}

/// Its model is told of the ignored files that it has, and an unchanged copy is nothing that
/// anybody would miss.
#[test]
fn a_fork_has_the_ignored_files_that_are_named_and_can_go_all_the_same() {
    forking(
        "a_fork_has_the_ignored_files_that_are_named_and_can_go_all_the_same",
        "scratch",
        |world| {
            let names = [(".gitignore", ".env\n"), (".worktreeinclude", ".env\n")];
            for (name, text) in names {
                crate::worktree::testing::commit(&world.project, name, text);
            }
            std::fs::write(world.project.join(".env"), "KEY=1").expect("a file");
            let content = ProjectContent::resolve(&world.project).expect("content");
            let trust = TrustStore::at(world.home.join(servo_agent_core::TRUST_FILE));
            trust.grant(&content).expect("trusted");

            let store = SessionStore::new(&world.home);
            let forked = world.fork(false).expect("a fork");
            assert!(forked.notes.is_empty(), "{:?}", forked.notes);
            let meta = store.open(&forked.id).expect("it opens").meta();
            let from = meta.forked_from.expect("a fork");
            let place = from.workspace.expect("a folder of its own");
            assert_eq!(place.included, [".env"]);
            let copy = Path::new(&place.worktree.expect("a worktree")).join(".env");
            assert_eq!(std::fs::read_to_string(&copy).expect("a copy"), "KEY=1");
            tidy(&store, &forked.id, &Given::default());
            assert_eq!(world.worktrees(), 0);
        },
    );
}

/// Without the repository, the worktree cannot come back, and the refusal says of what.
#[test]
fn a_worktree_whose_repository_is_gone_does_not_come_back() {
    forking(
        "a_worktree_whose_repository_is_gone_does_not_come_back",
        "",
        |world| {
            let store = SessionStore::new(&world.home);
            let forked = world.fork(false).expect("a fork");
            tidy(&store, &forked.id, &Given::default());
            std::fs::remove_dir_all(world.project.join(".git")).expect("removed");
            let meta = store.open(&forked.id).expect("it opens").meta();
            let refused = come_back(&meta, &Given::default()).expect_err("no repository");
            let place = forked.from.workspace.expect("a place").worktree;
            assert!(
                refused.problem().contains(&place.expect("a worktree")),
                "{refused}"
            );
        },
    );
}

/// Files that would be rewritten under the source, and files that nothing kept, are refused
/// where they are asked for, and there is no question about them when they are not.
#[test]
fn the_files_of_a_turn_need_a_worktree_and_a_copy() {
    forking(
        "the_files_of_a_turn_need_a_worktree_and_a_copy",
        "",
        |world| {
            let store = SessionStore::new(&world.home);
            let source = SessionId::from(SOURCE);
            let given = Given::default();
            let of_turn = ForkOpts::new(SOURCE).with_files(Some(ForkFiles::Turn));
            let refused = |opts: &ForkOpts| {
                let refused = Asked::of(&store, &source, opts, &given).fork();
                let fail = refused.expect_err("no files to start with");
                assert_eq!((world.stored(), world.worktrees()), (1, 0), "{fail}");
                fail
            };
            let here = refused(&of_turn.clone().with_here(true));
            assert!(here.problem().contains("source's folder"), "{here}");
            let unknown = refused(&of_turn);
            assert_eq!(
                unknown.problem(),
                "the files as of turn 1 are not known: none were recorded when it ended"
            );
            assert!(unknown.hint().contains("--files now"), "{unknown}");

            let opts = ForkOpts::new(SOURCE);
            let start = Asked::of(&store, &source, &opts, &given).start();
            assert_eq!(start.expect("a turn"), ForkStart::new(1));

            std::fs::remove_dir_all(world.project.join(".git")).expect("removed");
            let shared = Asked::of(&store, &source, &of_turn, &given).fork();
            let shared = shared.expect_err("no worktree to put them in");
            assert_eq!(world.stored(), 1);
            assert!(shared.problem().contains("the same folder"), "{shared}");
        },
    );
}

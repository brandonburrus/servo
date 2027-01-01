//! The question and the refusals. What a take brings over is in the plugin's tests and the
//! end-to-end ones.

use std::path::PathBuf;

use servo_agent_plugin_sdk::ForkOpts;

use super::*;
use crate::forks::Asked;
use crate::tests::{in_throwaway_home, store_session};
use crate::worktree::testing::{git_in, repository};

const SOURCE: &str = "20261218-100000-abcd";

/// A home with a session in a repository, and a fork of it.
struct World {
    store: SessionStore,
    project: PathBuf,
    fork: String,
    worktree: PathBuf,
    branch: String,
}

type Ended = Result<Vec<String>, Fail>;

impl World {
    fn at(root: &Path) -> Self {
        let project = root.join("project").canonicalize().expect("a folder");
        repository(&project, false);
        store_session(root, SOURCE, project.to_str().expect("utf8"));
        let store = SessionStore::new(root.join("home/.servo"));
        let (source, opts) = (SessionId::from(SOURCE), ForkOpts::new(SOURCE));
        let forked = Asked::of(&store, &source, &opts, &Given::default())
            .fork()
            .expect("a fork");
        let place = forked.from.workspace.expect("a place");
        Self {
            store,
            project,
            fork: forked.id.to_string(),
            worktree: PathBuf::from(place.worktree.expect("a worktree")),
            branch: place.branch.expect("a branch"),
        }
    }

    fn told(&self, work: impl FnOnce(Fork<'_>, Log<'_>, Say<'_>) -> Result<(), Fail>) -> Ended {
        let given = Given::default();
        let mut said = Vec::new();
        let id = SessionId::from(self.fork.as_str());
        let (fork, log) = Fork::closed(&self.store, &id, &given)?;
        work(fork, log, &mut |line| {
            said.push(line);
            Ok(())
        })?;
        Ok(said)
    }

    fn take(&self) -> Ended {
        self.told(|fork, log, say| fork.take_unasked(log, say))
    }

    fn untake(&self) -> Ended {
        self.told(|fork, log, say| told_back(&fork.untake(log)?, say))
    }

    /// Take, with `answer` to the question, which is given back with what was said.
    fn asked(&self, mut answer: impl FnMut() -> &'static str) -> (String, Ended) {
        let mut question = String::new();
        let ended = self.told(|fork, log, say| {
            let mut ask = |asked: &str| {
                question = asked.to_owned();
                Ok(answer().to_owned())
            };
            fork.take_asked(log, &mut ask, say)
        });
        (question, ended)
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.worktree.join(name), text).expect("write");
    }

    fn has(&self, name: &str) -> bool {
        self.project.join(name).exists()
    }
}

fn taking(test: &str, body: impl FnOnce(World)) {
    let test = format!("forks::take::tests::{test}");
    in_throwaway_home(&test, &[], |root| body(World::at(root)));
}

/// The files are shown before they are asked about, and only a yes takes them. The source
/// can run a turn while the question waits.
#[test]
fn the_files_are_shown_and_taken_only_after_a_yes() {
    taking("the_files_are_shown_and_taken_only_after_a_yes", |world| {
        world.write("README", "one\ntwo\n");
        world.write("new", "x\n");
        let (question, ended) = world.asked(|| "\n");
        assert_eq!(
            question,
            format!("Bring 2 files into {}? [y/N] ", world.project.display())
        );
        assert_eq!(
            ended.expect("answered"),
            [
                format!("New in {}:", world.branch),
                "  M README +2 -1".to_owned(),
                "  A new +1".to_owned(),
                "Nothing was taken.".to_owned(),
            ]
        );
        assert!(!world.has("new"));

        let source = SessionId::from(SOURCE);
        let (_, ended) = world.asked(|| {
            let turn = world.store.hold_turns(&source).expect("a session");
            assert!(turn.is_some(), "it is free while the question waits");
            "Y\n"
        });
        let said = ended.expect("taken");
        assert!(said.last().expect("a line").starts_with("Took 2 files"));
        assert!(world.has("new"));
        assert_eq!(
            world.take().expect("nothing to do"),
            [format!("Nothing is new in {}.", world.branch)]
        );
    });
}

#[test]
fn what_changed_after_it_was_shown_is_not_taken() {
    taking("what_changed_after_it_was_shown_is_not_taken", |world| {
        world.write("new", "x\n");
        let (_, ended) = world.asked(|| {
            world.write("new", "y\n");
            "y\n"
        });
        let refused = ended.expect_err("it was not shown");
        assert!(refused.problem().contains("changed after"), "{refused}");
        assert!(!world.has("new"));
    });
}

/// Neither is anything taken, nor anything asked, when a file does not fit.
#[test]
fn a_file_that_does_not_fit_names_the_branch_to_merge() {
    taking(
        "a_file_that_does_not_fit_names_the_branch_to_merge",
        |world| {
            world.write("README", "theirs\n");
            world.write("new", "x\n");
            std::fs::write(world.project.join("README"), "mine\n").expect("write");
            let (question, asked) = world.asked(|| "y\n");
            assert_eq!(question, "");
            for ended in [asked, world.take()] {
                let refused = ended.expect_err("it does not fit");
                assert_eq!(
                    refused.problem(),
                    "1 file does not fit, so nothing was taken: README"
                );
                let merge = format!("git merge {}", world.branch);
                assert!(refused.hint().contains(&merge), "{refused}");
            }
            assert!(!world.has("new"));
        },
    );
}

/// A take is reversed once, the last one first, and not over what the owner did since.
#[test]
fn takes_are_reversed_from_the_last_one_on() {
    taking("takes_are_reversed_from_the_last_one_on", |world| {
        let refused = world.untake().expect_err("nothing was taken");
        assert!(refused.problem().contains("nothing"), "{refused}");
        world.write("one", "x\n");
        world.take().expect("taken");
        world.write("two", "x\n");
        let said = world.take().expect("taken");
        assert!(said[0].starts_with("Took 1 file from"), "{said:?}");

        std::fs::write(world.project.join("two"), "mine\n").expect("write");
        let refused = world.untake().expect_err("it changed");
        assert!(refused.problem().ends_with(": two"), "{refused}");
        std::fs::write(world.project.join("two"), "x\n").expect("write");
        world.untake().expect("put back");
        assert_eq!((world.has("one"), world.has("two")), (true, false));
        world.untake().expect("put back");
        assert!(!world.has("one"));
        assert!(world.untake().is_err());
        let refs = git_in(&world.project, &["for-each-ref", "refs/servo"]);
        assert!(!refs.contains("/taken/"), "{refs}");

        let said = world.take().expect("taken again");
        assert!(said[0].starts_with("Took 2 files"), "{said:?}");
    });
}

/// The files are what the log says, whichever way the changes went.
#[test]
fn a_take_that_cannot_be_written_down_leaves_the_files_as_they_were() {
    taking(
        "a_take_that_cannot_be_written_down_leaves_the_files_as_they_were",
        |world| {
            let id = SessionId::from(world.fork.as_str());
            let given = Given::default();
            let write = |_| Err(Fail::new("the fork did not answer", "try again"));
            let log = || Log::running(&world.store, &id, &write).expect("no turn runs");
            let fork = || Fork::stored(&world.store, &id, &given).expect("a fork");
            world.write("new", "n\n");
            fork().take(log(), None).expect_err("not written down");
            assert!(!world.has("new"));
            world.take().expect("taken");
            assert!(world.has("new"));
            let refused = fork().untake(log()).expect_err("not written down");
            assert_eq!(refused.problem(), "the fork did not answer");
            assert!(world.has("new"), "the log still has the take");
            world.untake().expect("put back");
            assert!(!world.has("new"));
        },
    );
}

/// What a fork took from its own fork is not something that was taken from it.
#[test]
fn a_fork_of_a_fork_starts_with_nothing_taken() {
    taking("a_fork_of_a_fork_starts_with_nothing_taken", |mut world| {
        world.write("one", "x\n");
        world.take().expect("taken");
        let first = SessionId::from(world.fork.clone());
        let opts = ForkOpts::new(world.fork.clone());
        let second = Asked::of(&world.store, &first, &opts, &Given::default())
            .fork()
            .expect("a fork");
        let place = second.from.workspace.expect("a place");
        world.fork = second.id.to_string();
        world.project = std::mem::replace(
            &mut world.worktree,
            PathBuf::from(place.worktree.expect("a worktree")),
        );
        assert!(world.untake().is_err());
        world.write("two", "x\n");
        let said = world.take().expect("taken");
        assert!(said[0].starts_with("Took 1 file from"), "{said:?}");
        assert!(world.has("two"));
    });
}

#[test]
fn a_take_needs_a_fork_that_has_its_own_files_and_a_quiet_source() {
    taking(
        "a_take_needs_a_fork_that_has_its_own_files_and_a_quiet_source",
        |mut world| {
            let own = world.fork.clone();
            let refused = |world: &World| {
                let refused = world.take().expect_err("there is nothing to take");
                refused.problem().to_owned()
            };
            world.fork = SOURCE.to_owned();
            assert!(refused(&world).ends_with("is not a fork"));

            let source = SessionId::from(SOURCE);
            let here = ForkOpts::new(SOURCE).with_here(true);
            let given = Given::default();
            let here = Asked::of(&world.store, &source, &here, &given).fork();
            world.fork = here.expect("a fork").id.to_string();
            assert!(refused(&world).contains("source's folder"));

            world.fork = own;
            world.write("new", "x\n");
            let turn = world.store.hold_turns(&source).expect("a session");
            assert!(turn.is_some());
            assert!(refused(&world).ends_with("is running a turn"));
            drop(turn);

            let fork = SessionId::from(world.fork.clone());
            std::fs::remove_dir_all(&world.worktree).expect("removed");
            assert!(refused(&world).contains("the worktree of the fork"));
            assert!(world.store.open(&fork).is_ok(), "nobody holds it any more");
        },
    );
}

/// The source may be deleted by then. Its folder is what matters.
#[test]
fn a_take_goes_ahead_without_its_source_session() {
    taking("a_take_goes_ahead_without_its_source_session", |world| {
        let source = SessionId::from(SOURCE);
        let locked = world.store.lock_only(&source).expect("a session");
        world.store.remove(locked).expect("deleted");
        world.write("new", "x\n");
        world.take().expect("taken");
        assert!(world.has("new"));
        std::fs::remove_dir_all(&world.project).expect("removed");
        let refused = world.untake().expect_err("the checkout is gone");
        assert!(!refused.problem().is_empty());
    });
}

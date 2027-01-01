use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use servo_agent_plugin_sdk::Stays;

use super::*;
use crate::worktree::Worktrees;
use crate::worktree::testing::{commit, git_in, repository};

const AT: &str = "2026-12-19T10:33:00.000Z";

/// A home with a project that is a repository with one commit, on `main`.
pub(crate) struct World {
    pub(crate) store: SessionStore,
    pub(crate) home: PathBuf,
    pub(crate) project: PathBuf,
}

/// Run `body` in a home of its own, with git there to be configured by it alone.
fn in_world(test: &str, body: impl FnOnce(&World)) {
    in_world_of(&format!("deleting::tests::{test}"), body);
}

/// The same for the test at the path `test`.
pub(crate) fn in_world_of(test: &str, body: impl FnOnce(&World)) {
    crate::tests::in_throwaway_home(test, &[("GIT_CONFIG_NOSYSTEM", "1")], |root| {
        let home = root.join("home").canonicalize().expect("home");
        let project = root.join("project").canonicalize().expect("project");
        // Only what these write to the repository is asked for here, not how a sandbox
        // keeps it to that.
        let config = r#"{"sandbox": {"mode": "none"}}"#;
        fs::write(home.join(".servo/config.json"), config).expect("config");
        repository(&project, false);
        body(&World {
            store: SessionStore::new(home.join(".servo")),
            home,
            project,
        });
    });
}

impl World {
    /// A stored session that works in `cwd`, an agent of `parent` when that is given, with
    /// `more` in its log.
    pub(crate) fn session(
        &self,
        id: &str,
        cwd: &Path,
        parent: Option<&str>,
        more: &[Value],
    ) -> SessionId {
        let id = SessionId::new(id);
        let dir = self.store.dir(&id).expect("a plain id");
        fs::create_dir_all(&dir).expect("a session");
        let mut events = vec![
            json!({"type": "session.created", "schema_version": 4, "session_id": id,
                "parent_id": parent, "depth": 0, "cwd": cwd, "model": "m", "provider": "p",
                "api": "chat_completions", "executor": "none", "servo_version": "0.1.0",
                "plugins": [], "system_prompt_sha256": "0".repeat(64),
                "system_prompt_blob": format!("sha256:{}", "0".repeat(64))}),
            json!({"type": "user.message", "msg_id": "m1",
                "content": [{"type": "text", "text": format!("fix {id}")}]}),
        ];
        events.extend_from_slice(more);
        let mut log = String::new();
        for (at, event) in events.iter_mut().enumerate() {
            event["seq"] = json!(at + 1);
            event["ts"] = json!(AT);
            log.push_str(&format!("{event}\n"));
        }
        fs::write(dir.join("events.jsonl"), log).expect("its log");
        id
    }

    /// A worktree as `--worktree` makes one.
    pub(crate) fn worktree(&self, name: &str) -> PathBuf {
        self.worktrees()
            .create(&self.project, Some(name))
            .expect("made")
            .created
            .path
    }

    fn worktrees(&self) -> Worktrees {
        Worktrees::read(
            &servo_agent_core::PluginSettings::default(),
            true,
            &crate::app::process_env(),
            Some(self.home.join(".servo")),
        )
        .expect("settings")
    }

    fn look(&self, id: &SessionId) -> Deletion {
        look(&self.store, id, &Given::default()).expect("it can be deleted")
    }

    fn delete(&self, agreed: &Deletion) -> Vec<String> {
        let gone = self.gone(agreed);
        assert_eq!((gone.kept, gone.faults), (vec![], vec![]));
        gone.left
    }

    fn gone(&self, agreed: &Deletion) -> Gone {
        delete(&self.store, agreed, &Given::default()).expect("deleted")
    }

    /// Have the owner's config run `script` before a worktree is removed.
    pub(crate) fn hook(&self, script: &str) {
        let config = json!({"sandbox": {"mode": "none"}, "hooks": {"handlers": [{
            "event": "worktree_remove", "type": "command", "command": "/bin/sh",
            "args": ["-c", script]}]}});
        fs::write(self.home.join(".servo/config.json"), config.to_string()).expect("config");
    }

    pub(crate) fn there(&self, id: &SessionId) -> bool {
        self.store.dir(id).expect("a plain id").exists()
    }

    pub(crate) fn git(&self, args: &[&str]) -> String {
        git_in(&self.project, args).trim().to_owned()
    }

    /// A commit that no branch has, with something in it the person had not committed.
    pub(crate) fn uncommitted(&self) -> String {
        fs::write(self.project.join("draft"), "the only copy\n").expect("written");
        self.git(&["add", "draft"]);
        let commit = self.git(&["stash", "create"]);
        self.git(&["reset", "--hard", "--quiet"]);
        commit
    }

    /// The branch that Servo makes for an agent, at `commit`.
    fn agent_branch(&self, name: &str, commit: &str) {
        let reference = format!("refs/heads/{name}");
        let made = "servo: made for an agent";
        self.git(&[
            "update-ref",
            "--create-reflog",
            "-m",
            made,
            &reference,
            commit,
        ]);
    }

    /// What the log of a parent says of an agent on `branch`.
    fn queued(&self, branch: &str, start: &str) -> Value {
        json!({"type": "agent.queued", "id": "a1", "label": "", "spec": {
            "prompt": "go",
            "worktree": {"source": self.project, "branch": branch, "start": start}}})
    }

    fn nothing_is_left_to_do(&self) {
        let left = fs::read_dir(self.home.join(".servo/deleting")).expect("a folder");
        let left: Vec<_> = left.map(|entry| entry.expect("read").file_name()).collect();
        assert_eq!(left, ["lock"]);
    }
}

fn whats(deletion: &Deletion) -> Vec<&str> {
    let whats = deletion.stays.iter().map(|stays| stays.what.as_str());
    whats.collect()
}

#[test]
fn a_session_goes_with_its_agents_its_worktree_and_its_prompts() {
    in_world(
        "a_session_goes_with_its_agents_its_worktree_and_its_prompts",
        |world| {
            let worktree = world.worktree("limiter");
            // What a build leaves keeps nothing.
            commit(&world.project, ".gitignore", "target/\n.env\n");
            git_in(&worktree, &["merge", "--quiet", "main"]);
            fs::create_dir(worktree.join("target")).expect("made");
            fs::write(worktree.join("target/out"), "").expect("written");
            let branch = git_in(&worktree, &["branch", "--show-current"]);
            let top = world.session("01A", &worktree, None, &[]);
            let agent = world.session("01B", &worktree, Some("01A"), &[]);
            let other = world.session("01C", &world.project, None, &[]);
            let history = world.home.join(".servo/history");
            fs::write(&history, "fix 01A\nfix 01C\n").expect("written");

            let seen = world.look(&top);
            assert_eq!((seen.messages, seen.agents), (1, 1));
            assert_eq!(seen.last_used, AT);
            assert_eq!(seen.stays, []);
            assert!(!seen.only_copy && !seen.kept && seen.bytes > 0);
            assert!(world.there(&top) && worktree.exists(), "it only looks");

            assert_eq!(world.delete(&seen), [""; 0]);
            assert!(!world.there(&top) && !world.there(&agent) && !worktree.exists());
            assert!(world.there(&other));
            assert_eq!(world.git(&["branch", "--list", branch.trim()]), "");
            assert_eq!(fs::read_to_string(&history).expect("read"), "fix 01C\n");
            world.nothing_is_left_to_do();
        },
    );
}

#[test]
fn a_worktree_that_holds_something_stays_and_is_named() {
    in_world(
        "a_worktree_that_holds_something_stays_and_is_named",
        |world| {
            commit(&world.project, ".gitignore", ".env\n");
            let changed = world.worktree("changed");
            fs::write(changed.join("draft"), "d").expect("written");
            let ignored = world.worktree("ignored");
            fs::write(ignored.join(".env"), "KEY=1").expect("written");
            let ahead = world.worktree("ahead");
            commit(&ahead, "work", "w\n");
            let shared = world.worktree("shared");
            world.session("01Z", &shared, None, &[]);
            let own = world.home.join("own");
            let path = own.to_str().expect("UTF-8");
            world.git(&["worktree", "add", "--quiet", "-b", "mine", path]);

            for (id, path, why) in [
                ("01A", &changed, "with uncommitted work"),
                ("01B", &ignored, "with a file that git ignores"),
                ("01C", &ahead, "with work that isn't merged"),
                ("01D", &shared, "which another session works in"),
                ("01E", &own, "which Servo didn't make"),
            ] {
                let id = world.session(id, path, None, &[]);
                let seen = world.look(&id);
                let place = path.strip_prefix(&world.home).expect("in the home");
                let stays = Stays::new(format!("Its worktree, {why}"))
                    .with_place(Some(format!("~/{}", place.display())));
                assert_eq!(seen.stays, [stays]);
                assert_eq!(world.delete(&seen), [""; 0]);
                assert!(!world.there(&id) && path.exists(), "{why}");
            }
            // The main checkout is nothing Servo would remove, so it is not spoken of.
            let id = world.session("01F", &world.project, None, &[]);
            assert_eq!(world.look(&id).stays, []);
        },
    );
}

#[test]
fn what_an_agent_left_in_git_goes_unless_it_is_not_merged() {
    in_world(
        "what_an_agent_left_in_git_goes_unless_it_is_not_merged",
        |world| {
            let head = world.git(&["rev-parse", "HEAD"]);
            let draft = world.uncommitted();
            world.agent_branch("agents/done", &head);
            world.agent_branch("agents/parser", &draft);
            // One of that name which the person made.
            world.git(&["branch", "agents/mine"]);
            let queued: Vec<Value> = ["agents/done", "agents/parser", "agents/mine"]
                .iter()
                .map(|branch| world.queued(branch, &head))
                .collect();
            let refs = ["agents/01A/parser", "forks/01A/start", "agents/01B/x"];
            for name in refs {
                world.git(&["update-ref", &format!("refs/servo/{name}"), &draft]);
            }
            let top = world.session("01A", &world.project, None, &queued);
            let other = world.session("01B", &world.project, None, &[]);

            let seen = world.look(&top);
            assert_eq!(whats(&seen), ["The branch agents/parser, not merged"]);
            assert!(!seen.only_copy, "the branch has it too");
            assert_eq!(world.delete(&seen), [""; 0]);
            let left = world.git(&["for-each-ref", "--format=%(refname)", "refs/servo"]);
            assert_eq!(left, "refs/servo/agents/01B/x");
            let branches = world.git(&["branch", "--format=%(refname:short)"]);
            assert_eq!(branches, "agents/mine\nagents/parser\nmain");

            world.git(&["branch", "--quiet", "-D", "agents/parser"]);
            let seen = world.look(&other);
            assert!(seen.only_copy);
            assert_eq!(world.delete(&seen), [""; 0]);
            assert_eq!(world.git(&["for-each-ref", "refs/servo"]), "");
        },
    );
}

#[test]
fn a_repository_that_is_gone_may_have_had_the_only_copy() {
    in_world(
        "a_repository_that_is_gone_may_have_had_the_only_copy",
        |world| {
            let mut queued = world.queued("agents/parser", "c0ffee");
            queued["spec"]["worktree"]["source"] = json!(world.home.join("gone"));
            let id = world.session("01A", &world.project, None, &[queued]);
            let seen = world.look(&id);
            assert!(seen.only_copy);
            assert_eq!(seen.messages, 1, "the log was read");
            assert_eq!(world.delete(&seen), [""; 0]);
            assert!(!world.there(&id));
        },
    );
}

#[test]
fn what_changed_since_the_person_was_asked_is_asked_again() {
    in_world(
        "what_changed_since_the_person_was_asked_is_asked_again",
        |world| {
            let worktree = world.worktree("limiter");
            let id = world.session("01A", &worktree, None, &[]);
            let seen = world.look(&id);
            fs::write(worktree.join("draft"), "d").expect("written");
            let refused = delete(&world.store, &seen, &Given::default()).expect_err("it changed");
            assert!(refused.to_string().contains("has changed"), "{refused}");
            assert!(world.there(&id));

            let open = world.store.lock_only(&id).expect("free");
            for refused in [
                look(&world.store, &id, &Given::default()).map(drop),
                delete(&world.store, &seen, &Given::default()).map(drop),
            ] {
                let refused = refused.expect_err("it is open");
                assert!(refused.to_string().contains("is open"), "{refused}");
                assert!(refused.hint().contains("servo session stop"));
            }
            drop(open);
            assert_eq!(world.delete(&world.look(&id)), [""; 0]);
            assert!(worktree.join("draft").exists());
        },
    );
}

/// What was agreed to is not asked again, but what is in a worktree by then is safe.
#[test]
fn a_deletion_that_was_cut_short_is_finished_at_the_next_start() {
    in_world(
        "a_deletion_that_was_cut_short_is_finished_at_the_next_start",
        |world| {
            let (clean, changed) = (world.worktree("clean"), world.worktree("changed"));
            let top = world.session("01A", &clean, None, &[]);
            let agent = world.session("01B", &changed, Some("01A"), &[]);
            let head = world.git(&["rev-parse", "HEAD"]);
            world.git(&["update-ref", "refs/servo/agents/01A/x", &head]);
            let contents = contents(&world.store, &top).expect("read");
            let (seen, going) = planned(&world.store, contents, &Given::default()).expect("read");
            assert_eq!(seen.stays, []);
            assert_eq!((going.worktrees.len(), going.refs.len()), (2, 1));

            assert_eq!(finish(&world.store), [""; 0], "nothing to do yet");
            let deleting = Deleting::begin(&world.store).expect("free");
            deleting.write_down(&going).expect("written");
            assert_eq!(finish(&world.store), [""; 0], "somebody is at it");
            assert!(world.there(&top));
            drop(deleting);
            fs::write(changed.join("draft"), "d").expect("written");

            assert_eq!(finish(&world.store), [""; 0]);
            assert!(!world.there(&top) && !world.there(&agent));
            assert!(!clean.exists() && changed.join("draft").exists());
            assert_eq!(world.git(&["for-each-ref", "refs/servo"]), "");
            world.nothing_is_left_to_do();
        },
    );
}

#[test]
fn what_cannot_be_removed_is_named_and_tried_again() {
    in_world("what_cannot_be_removed_is_named_and_tried_again", |world| {
        let id = world.session("01A", &world.project, None, &[]);
        // A history that cannot be read is not written over.
        let history = world.home.join(".servo/history");
        fs::write(&history, [0xff, b'\n']).expect("written");
        let left = world.delete(&world.look(&id));
        assert!(
            matches!(&left[..], [one] if one.contains("its prompts")),
            "{left:?}"
        );
        assert!(!world.there(&id));
        let again = finish(&world.store);
        assert!(
            matches!(&again[..], [one] if one.contains("tries again")),
            "{again:?}"
        );
        fs::write(&history, "fix 01A\nkeep\n").expect("written");
        assert_eq!(finish(&world.store), [""; 0]);
        assert_eq!(fs::read_to_string(&history).expect("read"), "keep\n");
        world.nothing_is_left_to_do();
    });
}

#[test]
fn a_hook_is_asked_about_the_worktree_and_can_keep_it() {
    in_world(
        "a_hook_is_asked_about_the_worktree_and_can_keep_it",
        |world| {
            let (goes, stays) = (world.worktree("goes"), world.worktree("stays"));
            world.hook("grep -q stays && { echo a demo runs there >&2; exit 2; }; exit 0");

            let id = world.session("01A", &goes, None, &[]);
            let seen = world.look(&id);
            assert_eq!(seen.stays, []);
            assert_eq!(world.delete(&seen), [""; 0]);
            assert!(!goes.exists());

            let id = world.session("01B", &stays, None, &[]);
            let gone = world.gone(&world.look(&id));
            assert!(!world.there(&id) && stays.exists());
            let place = stays.strip_prefix(&world.home).expect("in the home");
            let kept = Kept::new(format!("~/{}", place.display()), "a demo runs there");
            assert_eq!((gone.left, gone.kept), (vec![], vec![kept]));
            // It said no for good, so no later start asks it again.
            world.nothing_is_left_to_do();
        },
    );
}

#[test]
fn a_worktree_that_a_hook_writes_in_stays() {
    in_world("a_worktree_that_a_hook_writes_in_stays", |world| {
        let worktree = world.worktree("limiter");
        world.hook(&format!("echo d > {}/draft; exit 1", worktree.display()));
        let id = world.session("01A", &worktree, None, &[]);

        let gone = world.gone(&world.look(&id));

        assert!(worktree.join("draft").exists() && !world.there(&id));
        assert_eq!(gone.faults.len(), 1, "{gone:?}");
        world.nothing_is_left_to_do();
    });
}

/// To make room, a session goes only when no work of its own would be lost or forgotten.
#[test]
fn a_session_that_holds_work_is_not_deleted_for_space() {
    in_world(
        "a_session_that_holds_work_is_not_deleted_for_space",
        |world| {
            let given = Given::default();
            let plan = |id: &SessionId| {
                let host = ForSpace {
                    store: &world.store,
                    overrides: &given,
                };
                host.plan(contents(&world.store, id).expect("read"))
            };
            let holds = |id: &SessionId| match plan(id) {
                Plan::Holds(what) => what,
                Plan::Goes(going) => panic!("{going:?}"),
            };

            let clean = world.session("clean", &world.worktree("clean"), None, &[]);
            assert!(matches!(plan(&clean), Plan::Goes(going) if going.worktrees.len() == 1));
            // Nobody waits for a hook here, so what one has a say in stays.
            let config = world.home.join(".servo/config.json");
            let before = fs::read(&config).expect("read");
            world.hook("exit 0");
            assert!(matches!(plan(&clean), Plan::Goes(going) if going.worktrees.is_empty()));
            fs::write(&config, before).expect("written");
            // The work of the main checkout is not the session's.
            fs::write(world.project.join("note"), "mine").expect("written");
            let main = world.session("main", &world.project, None, &[]);
            assert!(matches!(plan(&main), Plan::Goes(_)));

            let draft = world.worktree("draft");
            fs::write(draft.join("note"), "not committed").expect("written");
            let dirty = world.session("dirty", &draft, None, &[]);
            let what = holds(&dirty);
            assert!(what.contains("uncommitted work: ~/"), "{what}");
            // One of two that work there can go, and the other then has it.
            let second = world.session("second", &draft, None, &[]);
            assert!(matches!(plan(&dirty), Plan::Goes(going) if going.worktrees.is_empty()));
            fs::remove_dir_all(world.store.dir(&dirty).expect("a plain id")).expect("gone");
            assert!(holds(&second).contains("uncommitted work"));

            // A worktree the person made is theirs to look after.
            let own = world.home.join("own");
            world.git(&[
                "worktree",
                "add",
                "-q",
                "-b",
                "own",
                own.to_str().expect("text"),
            ]);
            fs::write(own.join("note"), "mine").expect("written");
            let foreign = world.session("foreign", &own, None, &[]);
            assert!(matches!(plan(&foreign), Plan::Goes(going) if going.worktrees.is_empty()));

            // What an agent did that is on its branch alone, and where the only copy may be.
            let start = world.git(&["rev-parse", "HEAD"]);
            let work = world.uncommitted();
            world.agent_branch("agents/parser", &work);
            let parent = world.session(
                "parent",
                &world.project,
                None,
                &[world.queued("agents/parser", &start)],
            );
            assert_eq!(holds(&parent), "The branch agents/parser, not merged");
            let gone = json!({"type": "agent.queued", "id": "a1", "label": "", "spec": {
            "prompt": "go",
            "worktree": {"source": "/nowhere", "branch": "agents/x", "start": start}}});
            let unsure = world.session("unsure", &world.project, None, &[gone]);
            assert!(holds(&unsure).contains("only copy"));
        },
    );
}

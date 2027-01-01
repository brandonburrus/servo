//! What goes along when a session moves into a worktree for its first message, over real
//! git and the sessions of a home of the test's own.

use std::future::Future;
use std::time::{Duration, Instant};

use servo_agent_plugin_sdk::{Attachment, Input, PermissionMode, Placed};

use super::*;
use crate::tests::in_throwaway_home;
use crate::worktree::testing::{git_in, repository};

pub(crate) const SOON: Duration = Duration::from_secs(20);

/// Refuses while `refuse` is there, and answers once `hold` is gone.
const HOOK: &str = "if [ -e \"$1/refuse\" ]; then echo 'not now' >&2; exit 2; fi
touch \"$1/asked\"
while [ -e \"$1/hold\" ]; do sleep 0.02; done";

/// A home whose sessions get a worktree on their first message, with a project in it that
/// has something in it to branch from.
pub(crate) struct Moving {
    pub(crate) root: PathBuf,
    pub(crate) project: PathBuf,
    sessions: Manager,
    /// What the model was asked.
    pub(crate) asked: std::sync::mpsc::Receiver<serde_json::Value>,
}

impl Moving {
    pub(crate) fn at(root: &Path) -> Self {
        let project = root.join("project").canonicalize().expect("a folder");
        repository(&project, false);
        let (url, asked) = refusing_endpoint();
        let config = serde_json::json!({
            "model": {"default": "mock/scenario"},
            "providers": {"mock": {
                "base_url": url,
                "api_key_env": "PATH",
                "capabilities": {"reasoning": {"efforts": ["low", "high"]}}
            }},
            "session": {"auto_title": false},
            "worktree": {"auto": true, "root": root.join("trees")},
            "hooks": {"handlers": [{
                "event": "worktree_create",
                "type": "command",
                "command": "/bin/sh",
                "args": ["-c", HOOK, "sh", root.to_string_lossy()],
                "timeout_s": 30
            }]}
        });
        std::fs::write(root.join("home/.servo/config.json"), config.to_string()).expect("write");
        Self {
            root: root.to_path_buf(),
            project,
            sessions: manager(),
            asked,
        }
    }

    async fn new_session(&self) -> Arc<dyn SessionHandle> {
        let mut opts = CreateOpts::none().with_cwd(&self.project);
        opts.worktree = WorktreeChoice::Auto;
        self.sessions.create(opts).await.expect("it opens").session
    }

    pub(crate) fn mark(&self, name: &str) {
        std::fs::write(self.root.join(name), "").expect("write");
    }

    pub(crate) fn clear(&self, name: &str) {
        std::fs::remove_file(self.root.join(name)).expect("it was there");
    }

    /// The worktrees there are, as git knows them.
    pub(crate) fn worktrees(&self) -> usize {
        let listed = git_in(&self.project, &["worktree", "list", "--porcelain"]);
        listed.matches("worktree ").count() - 1
    }

    async fn moved(&self, session: &Arc<dyn SessionHandle>) -> Arc<dyn SessionHandle> {
        match self.sessions.before_first_send(session).await {
            Ok(Placed::Moved { opened, .. }) => {
                assert!(opened.warnings.is_empty(), "{:?}", opened.warnings);
                opened.session
            }
            other => panic!("it moves: {other:?}"),
        }
    }

    /// How many sessions are stored.
    pub(crate) fn stored(&self) -> usize {
        let sessions = std::fs::read_dir(self.root.join("home/.servo/sessions"));
        sessions.expect("a store").count()
    }

    async fn close(&self, session: Arc<dyn SessionHandle>) {
        let closed = self.sessions.close(session, EndReason::Completed).await;
        closed.expect("it ends");
    }
}

/// Run `body` in a home of its own.
fn moving<F: Future<Output = ()>>(test: &str, body: impl FnOnce(Moving) -> F) {
    let test = format!("manager::tests::moving::{test}");
    in_throwaway_home(&test, &[("SERVO_MODELS_DEV_URL", "")], |root| {
        crate::driving_runtime()
            .expect("a runtime")
            .block_on(body(Moving::at(root)));
    });
}

pub(crate) async fn eventually(what: &str, so: impl Fn() -> bool) {
    let give_up = Instant::now() + SOON;
    while !so() {
        assert!(Instant::now() < give_up, "{what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn log(session: &Arc<dyn SessionHandle>) -> String {
    let dir = session.dir().expect("a folder");
    std::fs::read_to_string(dir.join("events.jsonl")).unwrap_or_default()
}

/// A hook that was asked is in the log, and a session with a log can be given a name.
#[test]
fn what_the_owner_chose_before_the_first_message_goes_along() {
    moving(
        "what_the_owner_chose_before_the_first_message_goes_along",
        |home| async move {
            let session = home.new_session().await;
            home.mark("refuse");
            let refused = home.sessions.before_first_send(&session).await.unwrap_err();
            assert!(refused.to_string().contains("not now"), "{refused}");
            session.rename("tidy the shed").await.expect("it has a log");
            let manual = PermissionMode::Manual;
            session.set_permission_mode(manual).await.expect("chosen");
            session.set_reasoning(Some("high")).await.expect("chosen");

            home.clear("refuse");
            let moved = home.moved(&session).await;
            assert_ne!(moved.id(), session.id());
            assert_eq!(moved.title().as_deref(), Some("tidy the shed"));
            let mode = moved.permissions().await.expect("a report").mode;
            assert_eq!(mode, manual);
            assert_eq!(moved.reasoning().effort.as_deref(), Some("high"));
            assert_eq!(log(&moved), "", "nothing was said in it yet");

            moved.send(Input::new("where is it?")).await.expect("sent");
            let _ = moved.wait_idle().await;
            assert_eq!(moved.title().as_deref(), Some("tidy the shed"));
            let written = log(&moved);
            let first = |what: &str| written.find(what).unwrap_or_else(|| panic!("{written}"));
            assert!(first("session.created") < first("session.renamed"));
            assert!(first("session.renamed") < first("user.message"));
            assert!(written.contains(r#""title":"tidy the shed""#), "{written}");
            let left = session.dir().expect("a folder");
            assert!(left.join("events.jsonl").exists(), "the hook is in its log");
            home.close(session).await;
            assert!(!left.exists(), "all it had went along");
            home.close(moved).await;
            assert_eq!(home.stored(), 1);
        },
    );
}

#[test]
fn a_session_without_a_name_moves_without_one() {
    moving(
        "a_session_without_a_name_moves_without_one",
        |home| async move {
            let session = home.new_session().await;
            let moved = home.moved(&session).await;
            assert_eq!(moved.title(), None);
            moved.send(Input::new("where is it?")).await.expect("sent");
            let _ = moved.wait_idle().await;
            assert_eq!(moved.title().as_deref(), Some("where is it?"));
            assert!(!log(&moved).contains("session.renamed"));
            home.close(session).await;
            home.close(moved).await;
        },
    );
}

/// What somebody else sends while the worktree is being made goes to the session that is
/// in it, whole, and to no other.
#[test]
fn a_message_sent_while_a_session_moves_goes_along() {
    moving(
        "a_message_sent_while_a_session_moves_goes_along",
        |home| async move {
            let session = home.new_session().await;
            home.mark("hold");
            // It was typed where the session works, and git does not have it.
            std::fs::write(home.project.join("notes"), "remember the milk").expect("write");
            let picture = Attachment::new("shed.png", b"\x89PNG\r\n\x1a\nshed".to_vec());
            let message = Input::new("look at @notes")
                .with_expand(std::iter::once(8..14).collect())
                .with_attachments(vec![picture]);
            let (moved, sent) = tokio::join!(home.moved(&session), async {
                let asked = home.root.join("asked");
                eventually("the hook was asked", || asked.exists()).await;
                let sending = session.send(message);
                futures::pin_mut!(sending);
                let early = tokio::time::timeout(Duration::from_millis(300), &mut sending).await;
                assert!(early.is_err(), "it does not start here: {early:?}");
                home.clear("hold");
                sending.await
            });
            let turn = sent.expect("it was sent");
            let outcome = moved.wait_idle().await.expect("a turn ran");
            assert_eq!(outcome.turn_id, turn);
            assert_eq!(log(&moved).matches("user.message").count(), 1);
            assert!(!log(&session).contains("user.message"));
            let asked = home.asked.recv_timeout(SOON).expect("the model was asked");
            assert!(asked.to_string().contains("remember the milk"), "{asked}");
            assert!(asked.to_string().contains("iVBORw0KGgpzaGVk"), "{asked}");
            home.close(session).await;
            home.close(moved).await;
        },
    );
}

/// Nothing was decided, so the message is not held back any longer.
#[test]
fn a_message_sent_while_a_session_fails_to_move_goes_on_where_it_is() {
    moving(
        "a_message_sent_while_a_session_fails_to_move_goes_on_where_it_is",
        |home| async move {
            let session = home.new_session().await;
            home.mark("hold");
            // Where the worktrees would go.
            std::fs::write(home.root.join("trees"), "").expect("write");
            let (placed, sent) = tokio::join!(home.sessions.before_first_send(&session), async {
                let asked = home.root.join("asked");
                eventually("the hook was asked", || asked.exists()).await;
                let sending = session.send(Input::new("where is it?"));
                futures::pin_mut!(sending);
                let early = tokio::time::timeout(Duration::from_millis(100), &mut sending).await;
                assert!(early.is_err(), "{early:?}");
                home.clear("hold");
                sending.await
            });
            placed.expect_err("there is no room for a worktree");
            sent.expect("it was sent");
            let _ = session.wait_idle().await;
            assert_eq!(log(&session).matches("user.message").count(), 1);
            home.close(session).await;
        },
    );
}

/// Whoever serves the new session may be unable to, and then the old one is all there is.
#[test]
fn a_session_that_cannot_be_served_in_its_worktree_leaves_none() {
    moving(
        "a_session_that_cannot_be_served_in_its_worktree_leaves_none",
        |home| async move {
            let session = home.new_session().await;
            assert_eq!(home.stored(), 1);
            let mut there = None;
            let placed = home.sessions.place_once(&session, |opened| {
                there = opened.cwd();
                async { Err(Fail::new("no socket", "make room")) }
            });
            let Err(Unopened::Failed(fail)) = placed.await else {
                panic!("it is told why");
            };
            assert!(fail.to_string().contains("no socket"), "{fail}");
            assert!(!there.expect("a folder").exists());
            assert_eq!((home.worktrees(), home.stored()), (0, 1));
            let branches = git_in(&home.project, &["branch", "--list"]);
            assert_eq!(branches.lines().count(), 1, "{branches}");

            let moved = home.moved(&session).await;
            assert_eq!((home.worktrees(), home.stored()), (1, 2));
            home.close(session).await;
            home.close(moved).await;
        },
    );
}

#[test]
fn a_session_that_cannot_be_opened_in_its_worktree_leaves_none() {
    moving(
        "a_session_that_cannot_be_opened_in_its_worktree_leaves_none",
        |home| async move {
            let config = home.root.join("home/.servo/config.json");
            let good = std::fs::read(&config).expect("it is there");
            let session = home.new_session().await;
            home.mark("hold");
            let (placed, ()) = tokio::join!(home.sessions.before_first_send(&session), async {
                let asked = home.root.join("asked");
                eventually("the hook was asked", || asked.exists()).await;
                std::fs::write(&config, "{").expect("write");
                home.clear("hold");
            });
            placed.expect_err("the config cannot be read");
            assert_eq!(home.worktrees(), 0);
            std::fs::write(&config, good).expect("write");
            let moved = home.moved(&session).await;
            assert_eq!(home.worktrees(), 1);
            home.close(session).await;
            home.close(moved).await;
        },
    );
}

/// Only a session that moved leaves nothing behind.
#[test]
fn a_session_that_did_not_move_keeps_its_log() {
    moving(
        "a_session_that_did_not_move_keeps_its_log",
        |home| async move {
            let session = home.new_session().await;
            home.mark("refuse");
            let refused = home.sessions.before_first_send(&session).await;
            refused.expect_err("the hook refuses");
            home.close(session).await;
            assert_eq!(home.stored(), 1, "the hook is in its log");
        },
    );
}

/// Its turns and what it did are in the folder where it did them.
#[test]
fn a_session_that_has_begun_stays_with_all_it_holds() {
    moving(
        "a_session_that_has_begun_stays_with_all_it_holds",
        |home| async move {
            let session = home.new_session().await;
            session
                .send(Input::new("where is it?"))
                .await
                .expect("sent");
            for _ in 0..2 {
                let placed = home.sessions.before_first_send(&session).await;
                assert_eq!(kept(placed), None);
                let _ = session.wait_idle().await;
            }
            assert_eq!(home.worktrees(), 0);
            assert!(!home.root.join("asked").exists(), "no hook is asked");
            home.close(session).await;

            let session = home.new_session().await;
            session.run_shell("echo here").await.expect("it runs");
            eventually("it is over", || log(&session).contains("shell.finished")).await;
            assert_eq!(kept(home.sessions.before_first_send(&session).await), None);
            home.close(session).await;
        },
    );
}

#[test]
fn a_session_that_has_ended_is_not_moved() {
    moving("a_session_that_has_ended_is_not_moved", |home| async move {
        let session = home.new_session().await;
        home.close(Arc::clone(&session)).await;
        assert_eq!(kept(home.sessions.before_first_send(&session).await), None);
        assert_eq!(home.worktrees(), 0);
    });
}

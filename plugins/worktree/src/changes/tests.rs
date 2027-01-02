use std::path::Path;

use servo_agent_plugin_sdk::host::SessionState;
use servo_agent_plugin_sdk::{
    ChildSpec, EndReason, SessionId, SessionInfo, SessionRef, Sha256Hex, Spawned,
};

use super::*;
use crate::git::testing::{commit, repository, run};

struct Session {
    cwd: Option<PathBuf>,
    dir: PathBuf,
}

impl SessionRef for Session {
    fn id(&self) -> SessionId {
        SessionId::from("sess_1")
    }

    fn depth(&self) -> u8 {
        0
    }

    fn cwd(&self) -> Option<PathBuf> {
        self.cwd.clone()
    }

    fn dir(&self) -> Option<PathBuf> {
        Some(self.dir.clone())
    }
}

#[async_trait]
impl SessionOps for Session {
    async fn spawn(&self, _: ChildSpec) -> Result<Spawned> {
        Err(Error::Invalid("not here".to_owned()))
    }
}

/// A session in a repository on a branch of its own, with a change that is not committed.
fn session() -> (tempfile::TempDir, Session) {
    let temp = tempfile::tempdir().expect("temp");
    let repo = temp.path().join("proj");
    repository(&repo, false);
    run(&repo, &["switch", "--quiet", "-c", "fix/cents"]);
    commit(&repo, "one", "1\n", "add one");
    std::fs::write(repo.join("two"), "1\n2\n").expect("write");
    let session = Session {
        cwd: Some(repo),
        dir: temp.path().join("session"),
    };
    (temp, session)
}

fn commits() -> Commits {
    Commits { root: None }
}

async fn refusal(session: &Session, view: ChangeView) -> String {
    let refused = commits().files(session, &view).await;
    refused.expect_err("no such set").to_string()
}

#[tokio::test]
async fn each_view_says_what_it_compares() {
    let (_temp, session) = session();
    let source = commits();
    assert_eq!(
        source.views(&session).await,
        [ChangeView::Uncommitted, ChangeView::Branch]
    );
    let of = async |view| {
        let set = source.files(&session, &view).await.expect("a set");
        let paths: Vec<_> = set.files.iter().map(|file| file.path.clone()).collect();
        (set.about, paths)
    };
    assert_eq!(
        of(ChangeView::Uncommitted).await,
        (
            "Since the last commit, \u{201c}add one\u{201d}.".to_owned(),
            vec!["two".to_owned()]
        )
    );
    assert_eq!(
        of(ChangeView::Branch).await,
        (
            "Since fix/cents left main.".to_owned(),
            vec!["one".to_owned(), "two".to_owned()]
        )
    );

    let set = source.files(&session, &ChangeView::Uncommitted).await;
    let set = set.expect("a set");
    let root = set.root.as_ref().expect("the files are there");
    assert!(root.join(&set.files[0].path).is_file());
    assert!(matches!(
        source.hunks(&session, &set, 0, 3).await,
        Ok(FileDiff::Hunks { hunks }) if hunks[0].lines.len() == 2
    ));
    assert!(source.hunks(&session, &set, 1, 3).await.is_err());
    let content = |file, side| source.content(&session, &set, file, side);
    let after = content(0, ChangeSide::After).await.expect("content");
    assert_eq!(after, std::fs::read(root.join(&set.files[0].path)).unwrap());
    assert_ne!(
        content(0, ChangeSide::Before).await.expect("content"),
        after
    );
    assert!(content(1, ChangeSide::After).await.is_err());
}

#[tokio::test]
async fn without_another_branch_or_a_checkout_there_is_less_to_compare() {
    let (_temp, session) = session();
    let repo = session.cwd.clone().expect("a repository");
    run(&repo, &["branch", "-D", "main"]);
    assert_eq!(commits().views(&session).await, [ChangeView::Uncommitted]);
    let said = refusal(&session, ChangeView::Branch).await;
    assert!(said.contains("no other branch"), "{said}");

    let nowhere = Session {
        cwd: Some(session.dir.join("elsewhere")),
        ..session
    };
    assert!(commits().views(&nowhere).await.is_empty());
    assert!(!commits().has(&nowhere, &ChangeView::Uncommitted).await);
    let said = refusal(&nowhere, ChangeView::Uncommitted).await;
    assert!(said.contains("not in a git checkout"), "{said}");
}

#[tokio::test]
async fn the_views_of_other_sources_are_not_its_own() {
    let (_temp, session) = session();
    assert!(!commits().has(&session, &ChangeView::Turn).await);
    assert!(commits().has(&session, &ChangeView::agent("a1")).await);
    let said = refusal(&session, ChangeView::Turn).await;
    assert!(said.contains("no such view"), "{said}");
    let said = refusal(&session, ChangeView::agent("a1")).await;
    assert!(said.contains("no agent a1"), "{said}");
}

#[tokio::test]
async fn a_commit_is_compared_with_the_one_before_it() {
    let (_temp, session) = session();
    let repo = session.cwd.clone().expect("a repository");
    let id = |of: &str| run(&repo, &["rev-parse", of]).trim().to_owned();
    let (last, first) = (id("HEAD"), id("main"));
    let source = commits();
    assert!(source.has(&session, &ChangeView::commit(&last)).await);

    let view = ChangeView::commit(&last[..9]);
    let set = source.files(&session, &view).await.expect("a set");
    let short = &last[..7];
    assert_eq!(
        set.about,
        format!("What commit {short}, \u{201c}add one\u{201d}, changed.")
    );
    let paths: Vec<_> = set.files.iter().map(|file| &file.path).collect();
    assert_eq!(paths, ["one"], "what is not committed is no part of it");
    assert!(matches!(
        source.hunks(&session, &set, 0, 3).await,
        Ok(FileDiff::Hunks { hunks }) if hunks[0].lines.len() == 1
    ));

    let set = source.files(&session, &ChangeView::commit(&first)).await;
    let paths: Vec<_> = set
        .expect("a set")
        .files
        .into_iter()
        .map(|file| file.path)
        .collect();
    assert_eq!(paths, ["README"], "the first commit added everything");

    run(&repo, &["branch", "abcdef1"]);
    for no in ["deadbeef", "HEAD", "--all", "abcdef1", ""] {
        let said = refusal(&session, ChangeView::commit(no)).await;
        assert!(said.contains(&format!("there is no commit {no}")), "{said}");
    }
}

#[test]
fn each_state_has_a_sentence_of_its_own() {
    let detached = From::Branch {
        branch: None,
        default: "main".to_owned(),
    };
    for (from, said) in [
        (
            From::Nothing,
            "This repository has no commit yet, so every file is new.",
        ),
        (detached, "Since this checkout left main."),
        (
            From::Agent { there: true },
            "Agent csv works in its own copy. None of this is in your folder yet.",
        ),
        (
            From::Agent { there: false },
            "Agent csv's copy is gone. This is what it left on its branch.",
        ),
    ] {
        assert_eq!(about(&from, "csv"), said);
    }
}

/// The copies a comparison made of the files are nothing to keep.
#[tokio::test]
async fn the_end_of_the_session_takes_away_what_the_comparisons_kept() {
    let (_temp, session) = session();
    let kept = session.plugin_dir(ID).expect("a folder");
    commits()
        .files(&session, &ChangeView::Uncommitted)
        .await
        .expect("a set");
    assert!(holds_any(&kept), "a comparison keeps its files there");
    let state = SessionState::new();
    state.set_session_dir(session.dir());
    let ctx = state.ctx(&session.id(), Path::new("/"), ID);
    let info = SessionInfo::new(
        session.id(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        Sha256Hex::new("0"),
        None,
    );
    Tidy.call(SessionEndInput::new(info, EndReason::Completed), &ctx)
        .await
        .expect("tidies");
    assert!(!holds_any(&kept));
}

fn holds_any(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_some())
}

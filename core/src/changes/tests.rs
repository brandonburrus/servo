use std::path::PathBuf;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    ChangeCause, ChangeStatus, ChangedFile, ChildSpec, Registry, SessionId, SessionRef, Spawned,
};

use super::*;

/// A session that only has to exist to be asked about.
struct Nobody;

impl SessionRef for Nobody {
    fn id(&self) -> SessionId {
        SessionId::from("01J0000000000000000000000A")
    }

    fn depth(&self) -> u8 {
        0
    }

    fn cwd(&self) -> Option<PathBuf> {
        None
    }
}

#[async_trait]
impl SessionOps for Nobody {
    async fn spawn(&self, _: ChildSpec) -> Result<Spawned> {
        Err(Error::Other("nothing to spawn".to_owned()))
    }
}

/// A source that has `views`, and says what caused each file when it is told to.
#[derive(Default)]
struct Source {
    id: &'static str,
    views: Vec<ChangeView>,
    causes: Option<Vec<Option<Vec<ChangeCause>>>>,
    broken: bool,
}

#[async_trait]
impl ChangeSource for Source {
    fn id(&self) -> &str {
        self.id
    }

    async fn views(&self, _: &dyn SessionOps) -> Vec<ChangeView> {
        assert!(!self.broken, "the source is broken");
        self.views.clone()
    }

    async fn has(&self, _: &dyn SessionOps, view: &ChangeView) -> bool {
        assert!(!self.broken, "the source is broken");
        matches!(view, ChangeView::Agent { .. }) || self.views.contains(view)
    }

    async fn files(&self, _: &dyn SessionOps, view: &ChangeView) -> Result<ChangeSet> {
        let files = ["a", "b"].map(|path| ChangedFile::new(path, ChangeStatus::Modified));
        Ok(ChangeSet::new(view.clone(), self.id, files.to_vec()))
    }

    async fn hunks(
        &self,
        _: &dyn SessionOps,
        set: &ChangeSet,
        file: usize,
        _around: u32,
    ) -> Result<FileDiff> {
        assert_eq!(set.about, self.id, "a set goes back to who made it");
        assert_eq!(file, 1);
        Ok(FileDiff::Binary)
    }

    async fn causes(
        &self,
        _: &dyn SessionOps,
        paths: &[String],
    ) -> Option<Vec<Option<Vec<ChangeCause>>>> {
        assert!(!self.broken, "the source is broken");
        assert_eq!(paths, ["a", "b"]);
        self.causes.clone()
    }
}

fn sources(all: impl IntoIterator<Item = Source>) -> Vec<RegisteredChangeSource> {
    let mut registry = Registry::new("test");
    for source in all {
        registry.change_source(Arc::new(source));
    }
    registry.into_contributions().change_sources().to_vec()
}

fn commits() -> Source {
    Source {
        id: "commits",
        views: vec![ChangeView::Uncommitted, ChangeView::Branch],
        ..Source::default()
    }
}

fn turns(causes: Vec<Option<Vec<ChangeCause>>>) -> Source {
    Source {
        id: "turns",
        views: vec![ChangeView::Session, ChangeView::Turn],
        causes: Some(causes),
        ..Source::default()
    }
}

#[tokio::test]
async fn the_views_come_in_one_order_and_each_from_who_has_it() {
    let cause = ChangeCause::new("write it", 1, Some("call_1".to_owned()));
    let all = [commits(), turns(vec![Some(vec![cause.clone()]), None])];
    let changes = ChangeSources::new(&sources(all));
    assert_eq!(
        format!("{changes:?}"),
        r#"ChangeSources(["commits", "turns"])"#
    );
    assert_eq!(
        changes.views(&Nobody).await,
        [
            ChangeView::Turn,
            ChangeView::Uncommitted,
            ChangeView::Session,
            ChangeView::Branch
        ]
    );
    for (view, from) in [
        (ChangeView::Turn, "turns"),
        (ChangeView::Uncommitted, "commits"),
    ] {
        let set = changes.files(&Nobody, &view).await.expect("a set");
        assert_eq!(set.about, from);
        // Whoever compares the files, the one that knows says what changed them.
        assert_eq!(set.files[0].causes, Some(vec![cause.clone()]));
        assert_eq!(set.files[1].causes, None);
        assert_eq!(
            changes.hunks(&Nobody, &set, 1, 3).await.expect("a diff"),
            FileDiff::Binary
        );
        let missing = changes.hunks(&Nobody, &set, 2, 3).await.unwrap_err();
        assert!(missing.to_string().contains("no such file"), "{missing}");
    }
}

/// The commands of this session did not touch the files of an agent's own copy, even
/// those that have the same names. They did not make an old commit either.
#[tokio::test]
async fn an_agents_own_copy_and_a_commit_are_offered_nowhere_and_have_no_causes() {
    for view in [ChangeView::agent("a1"), ChangeView::commit("1c9c4a4")] {
        let causes = vec![Some(Vec::new()), Some(Vec::new())];
        let own = Source {
            views: vec![view.clone()],
            ..commits()
        };
        let changes = ChangeSources::new(&sources([own, turns(causes)]));
        let set = changes.files(&Nobody, &view).await.expect("a set");
        assert!(set.files.iter().all(|file| file.causes.is_none()));
    }
}

#[tokio::test]
async fn a_view_that_nobody_has_and_a_plugin_that_panics_cost_only_their_answer() {
    let broken = Source {
        id: "broken",
        broken: true,
        ..Source::default()
    };
    let changes = ChangeSources::new(&sources([broken, commits()]));
    assert_eq!(
        changes.views(&Nobody).await,
        [ChangeView::Uncommitted, ChangeView::Branch]
    );
    let set = changes.files(&Nobody, &ChangeView::Branch).await;
    assert_eq!(set.expect("a set").about, "commits");
    let refused = changes.files(&Nobody, &ChangeView::Turn).await.unwrap_err();
    assert!(refused.to_string().contains("not available"), "{refused}");
}

#[tokio::test]
async fn a_reload_replaces_the_sources_for_everyone_who_holds_them() {
    let changes = ChangeSources::new(&sources([commits()]));
    let held = changes.clone();
    changes.set(&[]);
    assert!(held.views(&Nobody).await.is_empty());
}

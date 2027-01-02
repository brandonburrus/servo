//! Reading what changed in the files, over a connection.

use servo_agent_core::ChangeSources;
use servo_agent_plugin_sdk::protocol::connection::{
    ReadChangeViews, ReadChangedContent, ReadChanges, ReadCommandChanges, ReadFileChanges,
};
use servo_agent_plugin_sdk::{
    ChangeSet, ChangeSide, ChangeSource, ChangeStatus, ChangeView, ChangedFile, FileDiff, Registry,
};

use super::*;

/// A source with two files, the second of which is binary.
struct Two;

#[async_trait]
impl ChangeSource for Two {
    fn id(&self) -> &str {
        "two"
    }

    async fn views(&self, _: &dyn SessionOps) -> Vec<ChangeView> {
        vec![ChangeView::Uncommitted]
    }

    async fn files(&self, _: &dyn SessionOps, view: &ChangeView) -> Result<ChangeSet> {
        let files = ["a", "b"].map(|path| ChangedFile::new(path, ChangeStatus::Added));
        Ok(ChangeSet::new(view.clone(), "since then", files.to_vec()))
    }

    async fn hunks(
        &self,
        _: &dyn SessionOps,
        set: &ChangeSet,
        file: usize,
        _around: u32,
    ) -> Result<FileDiff> {
        Ok(match set.files[file].path.as_str() {
            "b" => FileDiff::Binary,
            _ => FileDiff::TooLarge,
        })
    }

    async fn content(
        &self,
        _: &dyn SessionOps,
        set: &ChangeSet,
        file: usize,
        side: ChangeSide,
    ) -> Result<Vec<u8>> {
        // More than one answer holds.
        Ok(format!("{} {side:?} ", set.files[file].path)
            .repeat(400_000)
            .into_bytes())
    }

    async fn commands(&self, _: &dyn SessionOps, calls: &[String]) -> Result<Vec<ChangeSet>> {
        let set = |call: &String| ChangeSet::new(ChangeView::command(call), "by it", Vec::new());
        Ok(calls.iter().map(set).collect())
    }
}

#[tokio::test]
async fn a_surface_reads_the_views_the_files_and_one_file_while_a_turn_runs() {
    let mut registry = Registry::new("two");
    registry.change_source(Arc::new(Two));
    let sources = registry.into_contributions();
    let host = Host::with(Contributed {
        changes: ChangeSources::new(sources.change_sources()),
        ..Contributed::default()
    });
    let surface = host.join().await;
    surface.send("go").await;

    let views = surface.client.call(ReadChangeViews::default()).await;
    assert_eq!(views.expect("the views").views, [ChangeView::Uncommitted]);
    let set = surface
        .client
        .call(ReadChanges::new(ChangeView::Uncommitted))
        .await
        .expect("the files");
    assert_eq!(set.files.len(), 2);
    let second = set.only(1).expect("two files");
    let read = surface.client.call(ReadFileChanges::new(second)).await;
    assert_eq!(read.expect("the file"), FileDiff::Binary);

    let first = set.only(0).expect("two files");
    let asked = ReadChangedContent::new(first, ChangeSide::After, 0);
    let part = surface.client.call(asked).await.expect("its content");
    assert_eq!((part.bytes, part.next), (3_200_000, Some(2 * 1024 * 1024)));
    let last = set.only(1).expect("two files");
    let asked = ReadChangedContent::new(last, ChangeSide::Before, 2 * 1024 * 1024);
    let part = surface.client.call(asked).await.expect("the rest");
    assert_eq!((part.bytes, part.next), (3_600_000, None));

    let asked = ReadCommandChanges::new(vec!["call_1".to_owned()]);
    let sets = surface.client.call(asked).await.expect("the commands").sets;
    assert_eq!(sets[0].view, ChangeView::command("call_1"));

    let refused = surface
        .client
        .call(ReadChanges::new(ChangeView::Turn))
        .await
        .expect_err("nobody has it");
    assert!(refused.to_string().contains("not available"), "{refused}");
    let empty = ChangeSet::new(ChangeView::Uncommitted, "", Vec::new());
    let refused = surface.client.call(ReadFileChanges::new(empty)).await;
    assert!(refused.is_err());
}

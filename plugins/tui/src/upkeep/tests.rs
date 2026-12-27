use servo_agent_sdk::protocol::{ContextEdit, TurnReason};
use servo_agent_sdk::{ChangeSet, ChangeStatus, ChangedFile, Presentation, Rows};

use super::*;
use crate::agents::fake::FakeTree;
use crate::app::{Block, TurnEnd};
use crate::history::History;

/// A host that knows what one model is called.
struct Named;

impl SessionSurfaces for Named {
    fn model_names(&self, folder: &Path) -> ModelNames {
        assert_eq!(folder, Path::new("/work"));
        ModelNames::default().with_model("a/model", "A Model", true)
    }
}

fn surface() -> App {
    let mut app = App::new("a/model".to_owned(), History::at(None));
    app.workspace = "/work".into();
    app
}

fn turn(id: &str) -> Block {
    Block::Turn(TurnEnd {
        id: TurnId::from(id.to_owned()),
        reason: TurnReason::Completed,
        took: None,
        at: None,
        cost: None,
        messages: Vec::new(),
        lines: None,
        routed: None,
    })
}

/// The lines each turn on screen says it changed.
fn said(app: &App) -> Vec<Option<(u64, u64)>> {
    app.blocks
        .iter()
        .filter_map(|block| match block {
            Block::Turn(ended) => Some(ended.lines.map(|lines| (lines.added, lines.removed))),
            _ => None,
        })
        .collect()
}

/// Everything that is asked for now, taken in.
async fn settles(upkeep: &mut Upkeep, app: &mut App) {
    while let Ok(news) =
        tokio::time::timeout(std::time::Duration::from_secs(1), upkeep.next()).await
    {
        upkeep.heard(app, news);
    }
}

#[tokio::test]
async fn a_model_is_called_by_its_name_once_it_is_known() {
    let tree: Arc<dyn SessionHandle> = FakeTree::of([]);
    let surfaces: Arc<dyn SessionSurfaces> = Arc::new(Named);
    let mut app = surface();
    let mut upkeep = Upkeep::default();
    assert_eq!(app.names.model("a/model").1, "a/model");
    upkeep.follow(&mut app, &tree, Some(&surfaces));
    settles(&mut upkeep, &mut app).await;
    assert_eq!(app.names.model("a/model").1, "A Model");
}

/// Only the turn that just ended is one that the session can still compare.
#[tokio::test]
async fn a_turn_says_what_it_changed_once_it_ended_here() {
    let tree = FakeTree::of([]);
    let file = ChangedFile::new("a.rs", ChangeStatus::Modified).with_counts(18, 4);
    let set = ChangeSet::new(ChangeView::Turn, "", vec![file]);
    *tree.changes.lock().expect("not poisoned") = vec![(ChangeView::Turn, Ok((set, Vec::new())))];
    let session: Arc<dyn SessionHandle> = tree;
    let mut app = surface();
    app.push_block(turn("before"));
    let mut upkeep = Upkeep::default();
    upkeep.follow(&mut app, &session, None);
    settles(&mut upkeep, &mut app).await;
    assert_eq!(said(&app), [None], "it ended before this surface was there");

    app.push_block(turn("here"));
    upkeep.follow(&mut app, &session, None);
    settles(&mut upkeep, &mut app).await;
    assert_eq!(said(&app), [None, Some((18, 4))]);
}

#[test]
fn nothing_is_asked_that_no_line_shows() {
    let tree = FakeTree::of([]);
    let mut app = surface();
    let bare = Rows::default().with_titleline(servo_agent_sdk::Row::Parts {
        left: Vec::new(),
        center: Vec::new(),
        right: Vec::new(),
    });
    app.present(&Presentation::default().with_rows(bare));
    let session: Arc<dyn SessionHandle> = tree;
    let mut upkeep = Upkeep::default();
    upkeep.follow(&mut app, &session, None);
    assert!(upkeep.context.of.is_none());
    refresh_about(&mut app, &*session);
    assert_eq!(app.about, About::default());
}

/// The count is of the last request, so an edit after it makes it one of something else.
#[test]
fn a_count_from_before_an_edit_is_not_shown() {
    let mut info = ContextInfo::default();
    info.last_input_tokens = Some(42_000);
    info.limit = Some(200_000);
    assert_eq!(used(&info).used, Some(42_000));
    info.edits = vec![ContextEdit::summarize(vec!["msg_2".into()], "short")];
    assert_eq!(used(&info).used, None);
    assert_eq!(used(&info).window, Some(200_000));
    info.measured_edits = 1;
    assert_eq!(used(&info).used, Some(42_000));
}

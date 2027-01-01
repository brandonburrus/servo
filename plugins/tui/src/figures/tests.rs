use servo_agent_plugin_sdk::protocol::{CommittedPayload, MsgId, TurnId, TurnReason};
use servo_agent_plugin_sdk::{
    ChangeSet, ChangeStatus, ChangedFile, Presentation, Row, RowEntry, RowTemplate, Rows,
    SpendingCost, SpendingEntry, SpendingLimit, SpendingLimitKind, SpendingReport, SpendingSession,
};

use super::*;
use crate::agents::fake::{FakeTree, event, said};
use crate::app::Block;
use crate::history::History;

struct Surface {
    app: App,
    watch: Watch,
    tree: Arc<FakeTree>,
}

impl Surface {
    fn new() -> Self {
        Self {
            app: App::new("a/model".to_owned(), History::at(None)),
            watch: Watch::default(),
            tree: FakeTree::of([]),
        }
    }

    fn follow(&mut self) {
        let session = Arc::clone(&self.tree) as Arc<dyn SessionHandle>;
        self.watch.follow(&mut self.app, &session);
    }

    /// A pass of the loop, and whether an answer came of it before `within`.
    async fn pass(&mut self, within: Duration) -> bool {
        self.follow();
        let Ok(news) = tokio::time::timeout(within, self.watch.next()).await else {
            return false;
        };
        heard(&mut self.app, news);
        true
    }

    fn says(&self, costs: &[Option<u64>]) {
        *self.tree.spent.lock().unwrap() = Ok(Some(report(costs)));
    }
}

const SOON: Duration = Duration::from_millis(1);

fn report(costs: &[Option<u64>]) -> SpendingReport {
    let id = SessionId::new("tree");
    let entry = |cost: &Option<u64>| {
        let cost = cost.map(|cost| SpendingCost::new(cost, 0, 0, 0, 0));
        SpendingEntry::new(id.clone(), "a/model").with_cost(cost)
    };
    let mut report = SpendingReport::default();
    report.entries = costs.iter().map(entry).collect();
    report.sessions = vec![SpendingSession::new(id.clone())];
    let other = SessionId::new("agent");
    report.limits = vec![
        SpendingLimit::new(other, SpendingLimitKind::Cost, None, 7),
        SpendingLimit::new(id, SpendingLimitKind::Cost, None, 50),
    ];
    report
}

#[tokio::test(start_paused = true)]
async fn what_was_spent_is_asked_after_each_reply_and_no_more() {
    let mut surface = Surface::new();
    assert!(
        surface.pass(SOON).await,
        "a session that opens may have spent"
    );
    assert_eq!(surface.app.figures, Figures::default());
    surface.says(&[Some(3), Some(4)]);
    assert!(!surface.pass(AGAIN * 2).await, "nothing happened");
    surface.app.beats.spent += 1;
    assert!(surface.pass(SOON).await);
    assert_eq!(surface.app.figures.cost, Some(7));
    assert_eq!(surface.app.figures.cost_limit, Some(50));
}

#[tokio::test(start_paused = true)]
async fn a_part_of_the_cost_is_not_given_as_the_whole() {
    let mut surface = Surface::new();
    surface.says(&[Some(3), None]);
    surface.pass(SOON).await;
    assert_eq!(surface.app.figures.cost, None);
    assert_eq!(surface.app.figures.cost_limit, Some(50));
    let mut unread = report(&[Some(3)]);
    unread.unreadable = vec![SessionId::new("agent")];
    assert_eq!(unread.totals().cost, None);
    assert_eq!(
        report(&[Some(0)]).totals().cost,
        Some(0),
        "a price of zero is one"
    );
}

#[tokio::test(start_paused = true)]
async fn agents_at_work_are_asked_about_and_a_reply_does_not_wait_for_that() {
    let mut surface = Surface::new();
    surface.pass(SOON).await;
    surface.app.live_agents = 1;
    surface.says(&[Some(3)]);
    assert!(!surface.pass(SOON).await);
    assert!(surface.pass(AGAIN).await);
    assert_eq!(surface.app.figures.cost, Some(3));
    surface.says(&[Some(5)]);
    assert!(!surface.pass(SOON).await);
    surface.app.beats.spent += 1;
    assert!(surface.pass(SOON).await);
    assert_eq!(surface.app.figures.cost, Some(5));
}

#[tokio::test(start_paused = true)]
async fn lines_are_counted_only_for_a_line_that_shows_them() {
    let mut surface = Surface::new();
    let file = |path: &str| ChangedFile::new(path, ChangeStatus::Modified);
    let files = vec![
        file("a.rs").with_counts(4, 1),
        file("b.rs").with_counts(2, 3),
        file("c.png"),
    ];
    let set = ChangeSet::new(ChangeView::Session, "", files);
    *surface.tree.changes.lock().unwrap() = vec![(ChangeView::Session, Ok((set, Vec::new())))];
    surface.pass(SOON).await;
    surface.app.beats.worked += 1;
    assert!(!surface.pass(SOON).await);
    assert!(surface.tree.heard().is_empty());

    let left = RowEntry::Template(RowTemplate::parse("{diff.added}").unwrap());
    let shows = Row::Parts {
        left: vec![left],
        center: Vec::new(),
        right: Vec::new(),
    };
    let rows = Rows::default().with_titleline(shows);
    surface
        .app
        .present(&Presentation::default().with_rows(rows));
    assert!(surface.pass(SOON).await);
    let lines = Lines {
        added: 6,
        removed: 4,
        files: 3,
    };
    assert_eq!(surface.app.figures.lines, Some(lines));
    assert!(!surface.pass(SOON).await);
    // One that can no longer be told is not left standing.
    surface.tree.changes.lock().unwrap().clear();
    surface.app.beats.worked += 1;
    assert!(surface.pass(SOON).await);
    assert_eq!(surface.app.figures.lines, None);
}

#[tokio::test(start_paused = true)]
async fn another_session_starts_with_no_figures() {
    let mut surface = Surface::new();
    surface.says(&[Some(3)]);
    surface.pass(SOON).await;
    *surface.tree.id.lock().unwrap() = SessionId::new("other");
    surface.follow();
    assert_eq!(surface.app.figures, Figures::default());
}

/// The events of the turn `t<at>`, which answers the message `m<at>`.
fn turn(at: u64) -> [servo_agent_plugin_sdk::Event; 3] {
    let id = TurnId::from(format!("t{at}"));
    [
        said(at, "Go on"),
        event(
            at + 1,
            CommittedPayload::TurnStarted {
                turn_id: id.clone(),
            },
        ),
        event(
            at + 2,
            CommittedPayload::TurnFinished {
                turn_id: id,
                reason: TurnReason::Completed,
                stopped_by: None,
            },
        ),
    ]
}

fn turns(app: &App) -> Vec<Option<u64>> {
    app.blocks
        .iter()
        .filter_map(|block| match block {
            Block::Turn(ended) => Some(ended.cost),
            _ => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_turn_says_what_its_message_cost() {
    let mut surface = Surface::new();
    for event in [turn(1), turn(4), turn(7)].into_iter().flatten() {
        surface.app.event(event);
    }
    let of = |at: u64, cost: Option<u64>| {
        let mut entry = report(&[cost]).entries.remove(0);
        entry.message = Some(MsgId::from(format!("m{at}")));
        entry
    };
    let mut spent = report(&[]);
    spent.entries = vec![
        of(1, Some(3)),
        of(4, Some(5)),
        of(1, Some(4)),
        of(7, Some(1)),
        of(7, None),
    ];
    *surface.tree.spent.lock().unwrap() = Ok(Some(spent.clone()));
    assert!(surface.pass(SOON).await);
    assert_eq!(turns(&surface.app), [Some(7), Some(5), None]);

    // An agent goes on with the first one after its turn.
    spent.entries.push(of(1, Some(2)));
    *surface.tree.spent.lock().unwrap() = Ok(Some(spent.clone()));
    surface.app.beats.spent += 1;
    assert!(surface.pass(SOON).await);
    assert_eq!(turns(&surface.app), [Some(9), Some(5), None]);

    // With a log that cannot be read, no cost is known to be whole.
    spent.unreadable = vec![SessionId::new("agent")];
    *surface.tree.spent.lock().unwrap() = Ok(Some(spent));
    surface.app.beats.spent += 1;
    assert!(surface.pass(SOON).await);
    assert_eq!(turns(&surface.app), [None, None, None]);
}

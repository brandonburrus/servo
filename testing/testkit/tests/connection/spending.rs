//! Reading what a session spent, over a connection.

use servo_agent_core::SpendingSources;
use servo_agent_sdk::protocol::connection::{ReadSpending, ReadSpendingTotals};
use servo_agent_sdk::{
    MsgId, Registry, SpendingCost, SpendingEntry, SpendingLimit, SpendingLimitKind,
    SpendingMessage, SpendingReport, SpendingSession, SpendingSource, Usage,
};

use super::*;

struct Counts;

fn counted(id: SessionId) -> SpendingReport {
    let message = MsgId::from("msg_1");
    let mut report = SpendingReport::default();
    report.entries = vec![
        SpendingEntry::new(id.clone(), "openai/gpt-5")
            .with_message(Some(message.clone()))
            .with_requests(2)
            .with_usage(Usage::new(10, 2, Some(4), None))
            .with_cost(Some(SpendingCost::new(1, 2, 3, 4, -5))),
        SpendingEntry::new(id.clone(), "local/team").with_purpose(Some("review".to_owned())),
    ];
    let limit = SpendingLimit::new(id.clone(), SpendingLimitKind::Cost, None, 9);
    report.limits = vec![limit];
    report.sessions = vec![SpendingSession::new(id)];
    report.messages = vec![SpendingMessage::new(message, "Fix it")];
    report.unpriced_models = vec!["local/team".to_owned()];
    report
}

#[async_trait]
impl SpendingSource for Counts {
    fn id(&self) -> &str {
        "counts"
    }

    async fn report(&self, session: &dyn SessionOps) -> Result<SpendingReport> {
        Ok(counted(session.id()))
    }
}

#[tokio::test]
async fn a_surface_reads_what_was_spent_while_a_turn_runs() {
    let mut registry = Registry::new("counts");
    registry.spending_source(Arc::new(Counts));
    let sources = registry.into_contributions();
    let host = Host::with(Contributed {
        accounts: SpendingSources::new(sources.spending_sources()),
        ..Contributed::default()
    });
    let surface = host.join().await;
    surface.send("go").await;

    let spent = surface.client.call(ReadSpending::default()).await;
    let report = spent.expect("the report").report.expect("one that counts");
    assert_eq!(report, counted(report.sessions[0].id.clone()));

    // The sums alone. One model has no known price, so the whole is not known.
    let sums = surface.client.call(ReadSpendingTotals::default()).await;
    let sums = sums.expect("the sums").totals.expect("one that counts");
    assert_eq!((sums.cost, sums.cost_limit), (None, Some(9)));
    assert_eq!(sums.messages, [(MsgId::from("msg_1"), 10)].into());
}

#[tokio::test]
async fn with_nothing_that_keeps_count_a_surface_is_told_so() {
    let surface = Host::with(Contributed::default()).join().await;
    let spent = surface.client.call(ReadSpending::default()).await;
    assert_eq!(spent.expect("an answer").report, None);
    let sums = surface.client.call(ReadSpendingTotals::default()).await;
    assert_eq!(sums.expect("an answer").totals, None);
}

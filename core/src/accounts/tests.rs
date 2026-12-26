use async_trait::async_trait;
use servo_agent_sdk::{ChildSpec, Registry, SessionId, SessionRef, Spawned, SpendingSession};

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
}

#[async_trait]
impl SessionOps for Nobody {
    async fn spawn(&self, _: ChildSpec) -> Result<Spawned> {
        Err(Error::Other("nothing to spawn".to_owned()))
    }
}

struct Source {
    id: &'static str,
    broken: bool,
}

#[async_trait]
impl SpendingSource for Source {
    fn id(&self) -> &str {
        self.id
    }

    async fn report(&self, session: &dyn SessionOps) -> Result<SpendingReport> {
        assert!(!self.broken, "the source is broken");
        let mut report = SpendingReport::default();
        report
            .sessions
            .push(SpendingSession::new(session.id()).with_label(self.id.to_owned()));
        Ok(report)
    }
}

fn sources(all: impl IntoIterator<Item = Source>) -> Vec<RegisteredSpendingSource> {
    let mut registry = Registry::new("test");
    for source in all {
        registry.spending_source(Arc::new(source));
    }
    registry.into_contributions().spending_sources().to_vec()
}

fn named(id: &'static str) -> Source {
    Source { id, broken: false }
}

#[tokio::test]
async fn the_first_source_is_asked_until_a_reload_brings_others() {
    let cell = SpendingSources::new(&sources([named("logs"), named("other")]));
    let shared = cell.clone();
    let report = shared.report(&Nobody).await.unwrap().expect("a report");
    assert_eq!(report.sessions[0].label, "logs");
    assert_eq!(report.sessions[0].id, Nobody.id());
    assert_eq!(format!("{cell:?}"), r#"SpendingSources(Some("logs"))"#);

    cell.set(&sources([named("other")]));
    let report = shared.report(&Nobody).await.unwrap().expect("a report");
    assert_eq!(report.sessions[0].label, "other");

    cell.set(&[]);
    assert_eq!(shared.report(&Nobody).await.unwrap(), None);
}

#[tokio::test]
async fn a_source_that_panics_is_an_error_and_not_the_end_of_the_session() {
    let broken = Source {
        id: "logs",
        broken: true,
    };
    let cell = SpendingSources::new(&sources([broken]));
    let error = cell.report(&Nobody).await.unwrap_err();
    assert!(error.to_string().contains("keeps count failed"), "{error}");
}

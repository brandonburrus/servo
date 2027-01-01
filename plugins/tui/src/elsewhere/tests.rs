use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use futures::FutureExt as _;

use super::*;

/// A host that numbers its answers.
#[derive(Default)]
struct Host(AtomicUsize);

#[async_trait]
impl SessionControl for Host {
    async fn news(&self) -> Vec<String> {
        vec![format!("line {}", self.0.fetch_add(1, Ordering::SeqCst))]
    }
}

/// Each answer costs a read of every running session's file.
#[tokio::test(start_paused = true)]
async fn the_host_is_asked_every_five_seconds_and_no_more() {
    let host: Arc<dyn SessionControl> = Arc::new(Host::default());
    let mut elsewhere = Elsewhere::default();
    elsewhere.follow(Some(&host), SessionId::new("01A"));
    assert_eq!(elsewhere.landed().await.lines, ["line 0"]);

    tokio::time::advance(EVERY - Duration::from_millis(1)).await;
    elsewhere.follow(Some(&host), SessionId::new("01A"));
    assert!(!elsewhere.is_waiting(), "it is too early");
    tokio::time::advance(Duration::from_millis(1)).await;
    elsewhere.follow(Some(&host), SessionId::new("01A"));
    assert!(elsewhere.is_waiting());

    // An answer that is still out is waited for, however long it takes.
    tokio::time::advance(EVERY * 3).await;
    elsewhere.follow(Some(&host), SessionId::new("01A"));
    assert_eq!(elsewhere.landed().await.lines, ["line 1"]);
}

#[tokio::test(start_paused = true)]
async fn a_surface_whose_host_has_no_such_control_asks_nobody() {
    let mut elsewhere = Elsewhere::default();
    elsewhere.follow(None, SessionId::new("01A"));
    assert!(!elsewhere.is_waiting());
    assert_eq!(elsewhere.landed().now_or_never(), None);
}

use super::*;
use crate::testing::Fake;

/// A probe of no duration is how a command tells a running turn from an idle
/// session without waiting for either.
#[tokio::test]
async fn a_running_turn_is_told_apart_from_an_idle_session() {
    assert!(running(&*Fake::mid_turn()).await, "a turn is in flight");
    assert!(!running(&*Fake::ready()).await, "nothing is in flight");
}

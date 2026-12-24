use super::*;

async fn seen(did: impl FnOnce()) -> Seen {
    watch(async { did() }).await.1
}

#[tokio::test]
async fn a_command_that_did_something_did_its_work() {
    assert!(seen(done).await.did_its_work());
    assert!(seen(printed).await.did_its_work());
    let asked_then_did = seen(|| {
        asked();
        done();
    });
    assert!(asked_then_did.await.did_its_work());
}

#[tokio::test]
async fn a_command_that_refused_or_showed_nothing_did_not() {
    assert!(!seen(|| {}).await.did_its_work());
    let printed_then_refused = seen(|| {
        printed();
        refused();
    });
    assert!(!printed_then_refused.await.did_its_work());
    let asked_then_printed = seen(|| {
        asked();
        printed();
    });
    assert!(!asked_then_printed.await.did_its_work());
}

/// What is said outside a watched command, or after one, is not the next one's.
#[tokio::test]
async fn nothing_carries_from_one_command_to_the_next() {
    done();
    assert!(!seen(|| {}).await.did_its_work());
    assert!(!seen(floated).await.did_its_work());
    assert!(seen(floated).await.waits_for_an_answer());
    assert!(!seen(|| {}).await.waits_for_an_answer());
}

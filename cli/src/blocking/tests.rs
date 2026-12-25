use std::time::Duration;

use super::*;

/// A future that only a runtime with a timer can finish.
async fn answer() -> u32 {
    tokio::time::sleep(Duration::from_millis(1)).await;
    7
}

#[test]
fn a_command_with_no_runtime_gets_the_answer() {
    assert_eq!(block_on(answer()), 7);
}

/// A surface calls admin operations on a worker, and the rest of that worker's
/// queue must not wait for the plugins to register.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_worker_hands_its_other_tasks_away_while_it_waits() {
    let got = tokio::spawn(async {
        let (send, receive) = tokio::sync::oneshot::channel();
        let other = tokio::spawn(async move { send.send(7) });
        let got =
            block_on(async move { tokio::time::timeout(Duration::from_secs(10), receive).await });
        other.await.unwrap().unwrap();
        got
    })
    .await
    .unwrap();

    assert_eq!(got.expect("the other task ran").unwrap(), 7);
}

/// A test harness, or anything else on a runtime with one thread, has no worker
/// to hand its tasks to.
#[tokio::test]
async fn it_can_be_called_from_inside_a_current_thread_runtime() {
    assert_eq!(block_on(answer()), 7);
}

#[tokio::test(flavor = "multi_thread")]
async fn it_can_be_called_from_the_thread_driving_a_multi_threaded_runtime() {
    assert_eq!(block_on(answer()), 7);
}

#[tokio::test(flavor = "multi_thread")]
async fn it_can_be_called_from_the_blocking_pool() {
    let got = tokio::task::spawn_blocking(|| block_on(answer())).await;

    assert_eq!(got.unwrap(), 7);
}

/// The pool of a runtime with one thread, which goes on driving its other tasks.
#[tokio::test]
async fn it_can_be_called_from_the_blocking_pool_of_a_current_thread_runtime() {
    let got = tokio::task::spawn_blocking(|| block_on(answer())).await;

    assert_eq!(got.unwrap(), 7);
}

#[tokio::test]
#[should_panic(expected = "the plugin gave up")]
async fn a_panic_in_the_future_reaches_the_caller() {
    block_on(async { panic!("the plugin gave up") });
}

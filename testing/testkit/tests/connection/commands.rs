//! The progress line of a slash command, and commands that run on without a client.

use servo_agent_sdk::protocol::connection::{Progress, Running};
use tokio::sync::Notify;

use super::*;

const RUNNING: &str = "Compaction is running...";

/// A command that says it runs, as `/compact` does, waits for `go`, and says how it went.
fn compacting(go: &Arc<Notify>) -> Doing {
    let go = Arc::clone(go);
    Doing::new(move |services, _| {
        let go = Arc::clone(&go);
        Box::pin(async move {
            services.progress(NoticeKind::Compaction, RUNNING);
            go.notified().await;
            services.notice(NoticeKind::Compaction, "Compaction complete");
            Ok(())
        })
    })
}

/// What the client was told and has not read is not about the command.
fn only_state(surface: &mut Surface) {
    while let Some(Some(said)) = surface.from_host.next().now_or_never() {
        assert!(matches!(said, HostSaid::State(_)), "not for it: {said:?}");
    }
}

async fn running(host: &Host) -> Running {
    host.join().await.welcome.running
}

#[tokio::test]
async fn what_a_command_is_busy_with_is_told_to_the_client_that_ran_it() {
    let go = Arc::new(Notify::new());
    let host = Host::doing(compacting(&go));
    let mut other = host.join().await;
    let mut surface = host.join().await;
    let ended = surface.run();
    let Some(HostSaid::Progress(progress)) = surface.next().await else {
        panic!("it says it runs");
    };
    assert_eq!(progress, Progress::new(NoticeKind::Compaction, RUNNING));
    go.notify_one();
    let Some(HostSaid::Print(print)) = surface.next().await else {
        panic!("then how it went");
    };
    // Of the same kind, so it takes the place of the line.
    assert_eq!(print.notice, Some(NoticeKind::Compaction));
    assert_eq!(ended.await.unwrap(), Ok(SlashOutcome::Done));
    only_state(&mut surface);

    other
        .client
        .call(Interrupt::default())
        .await
        .expect("an answer behind anything said before it");
    only_state(&mut other);
}

#[tokio::test]
async fn a_command_that_is_cancelled_is_over_with_its_progress() {
    let go = Arc::new(Notify::new());
    let host = Host::doing(compacting(&go).cancellable());
    let mut surface = host.join().await;
    let ended = surface.run();
    assert!(matches!(surface.next().await, Some(HostSaid::Progress(_))));
    surface
        .client
        .call(CancelSlash::default())
        .await
        .expect("it stops");
    assert_eq!(ended.await.unwrap(), Ok(SlashOutcome::Cancelled));
    soon("it is no longer counted", async {
        while running(&host).await.slash > 0 {
            tokio::task::yield_now().await;
        }
    })
    .await;
}

#[tokio::test]
async fn a_command_whose_client_left_goes_on_and_is_counted_until_it_ends() {
    let go = Arc::new(Notify::new());
    let host = Host::doing(compacting(&go));
    assert_eq!(running(&host).await, Running::default());
    let mut surface = host.join().await;
    let _ended = surface.run();
    assert!(matches!(surface.next().await, Some(HostSaid::Progress(_))));
    drop(surface);
    let mut late = host.join().await;
    assert_eq!(late.welcome.running, Running::default().with_slash(1));

    go.notify_one();
    soon("it ends", async {
        while running(&host).await.slash > 0 {
            tokio::task::yield_now().await;
        }
    })
    .await;
    late.send("go").await;
    late.until(|told| Surface::phase(told) == Some(Phase::Working))
        .await;
}

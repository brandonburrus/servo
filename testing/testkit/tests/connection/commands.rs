//! The progress line of a slash command, and commands that run on without a client.

use servo_agent_plugin_sdk::protocol::connection::{Progress, Running};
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

/// As long as it takes git to remove a folder with much in it.
const LONG: Duration = Duration::from_secs(60);

/// A command that ends its session, as `/worktree rm` does, takes `long`, and says so.
fn removing(long: Duration) -> Doing {
    Doing::new(move |services, session| {
        Box::pin(async move {
            services
                .sessions()
                .close(session, EndReason::Completed)
                .await?;
            tokio::time::sleep(long).await;
            services.notice(NoticeKind::Feedback, "Removed");
            Ok(())
        })
    })
}

/// A host whose session `command` ends, and that serves its socket to the end.
async fn listening(command: Doing) -> (Host, Surface, JoinHandle<()>) {
    let host = Host::doing(command);
    let (_, socket) = socket_in_home();
    let listener = host.server.listen(&socket).expect("it listens");
    let surface = host.join().await;
    surface.open().await;
    (host, surface, tokio::spawn(listener.serve()))
}

#[tokio::test(start_paused = true)]
async fn a_command_reports_however_long_it_works_after_its_session_ended() {
    let (_host, mut surface, serving) = listening(removing(LONG)).await;
    let ended = surface.run();
    let said = loop {
        let said = tokio::time::timeout(LONG * 2, surface.from_host.next()).await;
        match said.expect("it is told in time") {
            Some(HostSaid::Print(print)) => break print,
            Some(_) => {}
            None => panic!("the host went before it was done"),
        }
    };
    assert_eq!(said.text, "Removed");
    assert_eq!(ended.await.unwrap(), Ok(SlashOutcome::Done));
    assert_eq!(surface.left.await.unwrap(), Left::Ended);
    serving.await.expect("the host is done then");
}

/// Its process ends with the host, and what it was about would be left half done.
#[tokio::test(start_paused = true)]
async fn a_host_waits_for_a_command_whose_client_left() {
    let (host, surface, serving) = listening(removing(LONG)).await;
    let _ended = surface.run();
    let mut told = host.server.attendance();
    drop(told.wait_for(|now| now.commands == 1).await);
    drop(surface);
    tokio::time::sleep(LONG / 2).await;
    assert!(host.session.activity().ended);
    assert!(!serving.is_finished(), "the command is still at work");
    serving.await.expect("it is over then");
    assert_eq!(host.server.attendance().borrow().commands, 0);
}

#[tokio::test(start_paused = true)]
async fn a_command_that_hangs_does_not_keep_the_host() {
    let (_host, surface, serving) = listening(removing(LONG * 60)).await;
    let ended = surface.run();
    let done = tokio::time::timeout(LONG * 10, serving).await;
    done.expect("it gives up").expect("it does not fail");
    assert_eq!(surface.left.await.unwrap(), Left::Ended);
    assert!(ended.await.unwrap().is_err(), "nobody can say how it went");
}

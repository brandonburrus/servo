//! How a session is ended by whoever keeps it: between two messages, or after the turn that
//! runs.

use servo_agent_sdk::{Input, PermissionAnswer, PermissionDecision, SessionDriver as _};

use super::permissions::asking;
use super::remote::{eventually, joined};
use super::scripted::{Scripted, tell};
use super::*;

impl Host {
    pub(super) fn closer(&self) -> &Closer {
        &self.owner.closer
    }

    /// Have it take nothing more in if it is empty, and hear whether it does.
    async fn shut(&self) -> bool {
        let session = Arc::clone(&self.session);
        let empty = move || session.standing().empty;
        soon("it answers", self.closer().shut_if(empty)).await
    }

    /// What the log says was typed and not sent.
    fn unsent(&self) -> Vec<String> {
        let mut waiting = Vec::new();
        for payload in self.sink.payloads() {
            match payload {
                EventPayload::MessageQueued { queue_id, text, .. } => {
                    waiting.push((queue_id, text));
                }
                EventPayload::UserMessage {
                    queue_id: Some(read),
                    ..
                } => waiting.retain(|(id, _)| *id != read),
                _ => {}
            }
        }
        waiting.into_iter().map(|(_, text)| text).collect()
    }
}

fn is_gone<T: std::fmt::Debug>(answer: Result<T>) {
    let why = answer.expect_err("nothing is taken in").to_string();
    assert!(why.contains("no longer running"), "{why}");
}

#[tokio::test]
async fn an_empty_session_takes_nothing_in_once_it_is_shut() {
    let host = Host::start();
    let mut surface = host.join().await;
    surface.open().await;
    surface.send("first").await;
    host.model.say(0, "one").await;
    surface.turn().await;
    host.session.wait_idle().await.expect("the turn is over");

    assert!(host.shut().await);
    is_gone(host.session.send(Input::new("late")).await);
    is_gone(host.session.steer(Input::new("later")).await);
    assert!(host.session.run_shell("touch late").await.is_err());
    assert!(!host.made("late"));
    let texts = host.unsent();
    assert!(texts.is_empty(), "it was not taken: {texts:?}");
    assert!(!host.session.activity().ended, "that is another step");

    let closed = host.closer().close(EndReason::Completed);
    soon("it ends", closed).await.expect("as it is asked to");
    assert!(host.session.activity().ended);
    assert!(host.shut().await, "it takes nothing in either");
}

#[tokio::test]
async fn a_session_at_work_is_not_shut() {
    let host = Host::start();
    let mut surface = host.join().await;
    surface.open().await;
    surface.send("first").await;
    host.model.reply(0).await;
    surface.send("second").await;
    assert!(!host.shut().await);
    host.model.say(0, "one").await;
    surface.turn().await;
    host.model.reply(1).await;
    assert!(!host.shut().await);
    host.model.say(1, "two").await;
    surface.turn().await;
    host.session.wait_idle().await.expect("the turn is over");

    // A command of the person's own is work too, though no turn runs.
    let go = host.cwd.join("go");
    let waits = format!("while [ ! -e {} ]; do sleep 0.05; done", go.display());
    host.session.run_shell(&waits).await.expect("it starts");
    assert!(!host.shut().await);
    std::fs::write(&go, "").unwrap();
    host.session.wait_idle().await.expect("it is over");
    assert!(host.shut().await);
}

/// Whoever is told that a message was taken finds it in the session, and a session that was
/// shut had none.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_is_taken_or_the_session_is_shut_and_never_both() {
    let (mut taken, mut shut) = (0, 0);
    for round in 0..100 {
        let host = Host::start();
        let session = Arc::clone(&host.session);
        let sending = tokio::spawn(async move {
            for _ in 0..round % 7 {
                tokio::task::yield_now().await;
            }
            session.send(Input::new("hello")).await
        });
        let closer = host.closer().clone();
        let empty = {
            let session = Arc::clone(&host.session);
            move || session.standing().empty
        };
        let shutting = tokio::spawn(async move {
            for _ in 0..round % 5 {
                tokio::task::yield_now().await;
            }
            closer.shut_if(empty).await
        });
        let sent = soon("it is answered", sending).await.unwrap();
        let empty = soon("it answers", shutting).await.unwrap();
        assert_ne!(sent.is_ok(), empty, "round {round}: {sent:?}");
        match sent {
            Ok(_) => {
                taken += 1;
                host.model.reply(0).await;
            }
            Err(_) => {
                shut += 1;
                assert_eq!(host.model.asked.lock().unwrap().len(), 0);
            }
        }
        let closed = host.closer().close(EndReason::Completed);
        soon("it ends", closed).await.expect("as it is asked to");
    }
    println!("{taken} messages were taken, and {shut} sessions shut");
    assert!(taken > 0 && shut > 0, "{taken} and {shut}: they never met");
}

#[tokio::test]
async fn nothing_starts_after_the_last_turn() {
    let host = Host::start();
    let surface = host.join().await;
    surface.open().await;
    surface.send("first").await;
    host.model.reply(0).await;
    surface.send("second").await;

    let mut last = host.closer().last_turn();
    let early = tokio::time::timeout(Duration::from_millis(100), last.over()).await;
    assert!(early.is_err(), "the turn still runs");
    host.model.say(0, "one").await;
    soon("the turn is over", last.over()).await;
    assert_eq!(host.model.seen.lock().unwrap().len(), 1);

    let closed = host.closer().close(EndReason::Completed);
    soon("it ends", closed).await.expect("as it is asked to");
    assert_eq!(host.model.seen.lock().unwrap().len(), 1);
    // Whoever sent it was told that it is safe, so whoever resumes the session finds it.
    assert_eq!(host.unsent(), ["second"]);
}

#[tokio::test]
async fn a_turn_that_is_not_the_last_after_all_is_followed_by_what_waited() {
    for after in [false, true] {
        let host = Host::start();
        let surface = host.join().await;
        surface.open().await;
        surface.send("first").await;
        host.model.reply(0).await;
        surface.send("second").await;
        let mut last = host.closer().last_turn();
        if after {
            host.model.say(0, "one").await;
            soon("the turn is over", last.over()).await;
            drop(last);
        } else {
            drop(last);
            host.model.say(0, "one").await;
        }
        host.model.say(1, "two").await;
        soon("both ran", host.session.wait_idle())
            .await
            .expect("the session goes on");
        assert!(host.unsent().is_empty());
    }
}

#[tokio::test]
async fn a_session_between_turns_has_had_its_last_one() {
    let host = Host::start();
    let mut last = host.closer().last_turn();
    soon("there is none", last.over()).await;
    let closed = host.closer().close(EndReason::Completed);
    soon("it ends", closed).await.expect("as it is asked to");

    let mut last = host.closer().last_turn();
    soon("there is no session", last.over()).await;
}

/// Nobody is there to answer, so whatever the turn asks is refused, and it goes on to its
/// end.
#[tokio::test]
async fn the_last_turn_is_refused_what_it_asks() {
    let host = asking(None);
    let mut surface = host.join().await;
    surface.open().await;
    surface.send("go").await;
    host.model.run(0, "touch waiting").await;
    surface.asked().await;

    let mut last = host.closer().last_turn();
    host.model.run(1, "touch later").await;
    host.model.say(2, "as you wish").await;
    let (decisions, _) = surface.settled().await;
    assert_eq!(decisions, [PermissionDecision::Deny; 2]);
    soon("the turn is over", last.over()).await;
    assert!(!host.made("waiting") && !host.made("later"));
    let told = format!("{:?}", host.model.seen.lock().unwrap()[2].messages);
    assert_eq!(
        told.matches("nobody is there to give it").count(),
        2,
        "{told}"
    );

    // Somebody is, once it is not the last after all.
    drop(last);
    surface.send("again").await;
    host.model.run(3, "touch made").await;
    let id = surface.asked().await;
    surface
        .answer(&id, PermissionAnswer::Once)
        .await
        .expect("it is asked");
    host.model.say(4, "made it").await;
    surface.settled().await;
    assert!(host.made("made"));
}

/// Every client hears it, and not only the one that asked for the end.
#[tokio::test]
async fn a_session_that_ends_with_a_short_log_says_so_to_every_client() {
    for whole in [true, false] {
        let host = Host::start();
        let (one, _one_left) = joined(&host).await;
        let (other, _other_left) = joined(&host).await;
        one.send("go".into()).await.expect("it is taken");
        host.model.reply(0).await;
        host.disk_full.store(!whole, Ordering::SeqCst);
        host.model.say(0, "yes").await;
        soon("the turn ends", one.wait_idle()).await.unwrap();
        let closed = host.closer().close(EndReason::Error);
        assert_eq!(soon("it ends", closed).await.is_ok(), whole);

        for session in [one, other] {
            eventually("it has ended", || session.activity().ended).await;
            let left = soon("it is left", session.leave()).await;
            assert_eq!(left.is_ok(), whole);
            if let Err(error) = left {
                let said = error.to_string();
                assert!(said.contains("log could not be written"), "{said}");
                assert!(said.contains("no storage space"), "{said}");
            }
        }
    }
}

/// Only the last thing that a host says before the end is about the end.
#[tokio::test]
async fn a_warning_from_before_the_end_is_not_what_was_wrong_with_it() {
    let warns = tell(
        "ui.warn",
        serde_json::json!({"session_id": "sess_scripted", "message": "careful", "hint": "look"}),
    );
    let is = |phase: &str| {
        let activity = serde_json::json!({"phase": phase});
        tell("state", serde_json::json!({"activity": activity}))
    };
    for (said, ended_well) in [
        (vec![warns.clone(), is("idle"), is("ended")], true),
        (vec![is("idle"), warns, is("ended")], false),
    ] {
        let (mut host, session) = Scripted::join().await;
        host.say(&said).await;
        drop(host);
        eventually("it has ended", || session.activity().ended).await;
        let left = soon("it is left", session.leave()).await;
        assert_eq!(left.is_ok(), ended_well, "{left:?}");
    }
}

/// A client that is gone: nothing can be written to it, which `tried` is told.
struct Gone {
    tried: Option<tokio::sync::oneshot::Sender<()>>,
}

impl tokio::io::AsyncWrite for Gone {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        _: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        self.tried.take().map(|tried| tried.send(()));
        std::task::Poll::Ready(Err(std::io::ErrorKind::BrokenPipe.into()))
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        self.poll_write(cx, &[]).map_ok(drop)
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

/// A host that hung finds out that its client is gone and what that client last asked for
/// at the same time.
#[tokio::test]
async fn what_a_client_asked_for_before_it_went_still_holds() {
    let host = Host::start();
    let (tried, failed) = tokio::sync::oneshot::channel();
    let (mut near, far) = tokio::io::duplex(1024);
    let gone = tokio::io::join(far, Gone { tried: Some(tried) });
    let server = host.server.clone();
    let left = tokio::spawn(async move { server.attach(gone).await });
    soon("it writes to the client", failed).await.expect("told");
    near.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"stop\",\"params\":{}}\n")
        .await
        .expect("it is read");
    drop(near);
    assert_eq!(
        soon("it is let go", left).await.expect("it ran"),
        Left::Lost
    );
    eventually("the session ends", || host.session.activity().ended).await;
}

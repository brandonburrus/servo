//! What decides the commands of a session in another process, and the answers to its
//! questions.

use servo_agent_core::connection::RemoteSession;
use servo_agent_plugin_sdk::{
    ApprovalBy, EventStream, PermissionAccess, PermissionAnswer, PermissionDecision, PermissionId,
    PermissionMode, PermissionPattern, PermissionVerdict, SessionDriver as _, Standing,
};

use super::permissions::{Config, Write, asking, commands};
use super::remote::{eventually, joined};
use super::scripted::{Scripted, tell};
use super::*;

/// What `session` says decides its commands, once that is what the host says.
async fn agree(session: &RemoteSession, host: &Host) {
    soon("they agree", async {
        while session.permissions().await.unwrap() != host.session.permissions().await.unwrap() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
}

/// The next permission question in `events`.
async fn asked(events: &mut EventStream) -> PermissionId {
    soon("it is asked", async {
        while let Some(item) = events.next().await {
            if let StreamItem::Event { event, .. } = item
                && let EventPayload::PermissionRequested { permission_id, .. } = event.payload
            {
                return permission_id;
            }
        }
        panic!("the stream ended");
    })
    .await
}

/// How the questions of the turn in `events` were settled, and what was warned of.
async fn settled(events: &mut EventStream) -> (Vec<PermissionDecision>, Vec<(String, String)>) {
    let (mut decisions, mut warnings) = (Vec::new(), Vec::new());
    for event in super::remote::read(events, 1).await {
        match event.payload {
            EventPayload::PermissionResolved { answer, by, .. } => {
                assert_eq!(by, ApprovalBy::User);
                decisions.push(answer);
            }
            EventPayload::Warning { message, hint, .. } => {
                assert_eq!(event.stamp, None, "it is not in the log");
                warnings.push((message, hint.expect("what to do about it")));
            }
            _ => {}
        }
    }
    (decisions, warnings)
}

#[tokio::test]
async fn the_mode_and_the_entries_are_the_hosts() {
    let host = asking(None);
    let (one, _left) = joined(&host).await;
    let (other, _left) = joined(&host).await;
    let report = one.permissions().await.expect("it says");
    assert_eq!(report, host.session.permissions().await.unwrap());
    assert_eq!(report.mode, PermissionMode::Manual);

    one.set_permission_mode(PermissionMode::All)
        .await
        .expect("it is taken");
    let report = one.permissions().await.expect("it says");
    assert_eq!(report.mode, PermissionMode::All, "told before it returns");
    assert_eq!(report, host.session.permissions().await.unwrap());
    agree(&other, &host).await;
}

/// A line is checked in the session, by what decides there now, and is not run.
#[tokio::test]
async fn a_line_is_checked_where_it_would_run() {
    let host = asking(None);
    let (session, _left) = joined(&host).await;
    let check = session
        .check_permissions("touch made")
        .await
        .expect("it says");
    assert_eq!(
        check,
        host.session.check_permissions("touch made").await.unwrap()
    );
    assert_eq!(check.verdict, PermissionVerdict::Ask);
    assert_eq!(check.parts.len(), 1);
    assert_eq!(check.parts[0].text, "touch made");
    assert!(!host.made("made"));

    session
        .set_permission_mode(PermissionMode::All)
        .await
        .expect("it is taken");
    let check = session
        .check_permissions("touch made")
        .await
        .expect("it says");
    assert_eq!(check.verdict, PermissionVerdict::Allow);
    assert!(!host.made("made"));
}

#[tokio::test]
async fn permissions_that_the_host_cannot_say_are_an_error() {
    let (mut host, session) = Scripted::join().await;
    invalid(session.permissions().await, "cannot report its permissions");
    host.say(&[tell("state", serde_json::json!({"jobs": ["job_1"]}))])
        .await;
    eventually("it is told", || {
        !session.background().unwrap().active_ids().is_empty()
    })
    .await;
    invalid(session.permissions().await, "cannot report its permissions");
}

/// An answer that adds entries is given with a way to write them. That is for a session
/// of this process: here it would write the same entries a second time.
async fn answer(
    session: &RemoteSession,
    id: &PermissionId,
    answer: PermissionAnswer,
) -> Result<()> {
    match answer {
        PermissionAnswer::Always(patterns) => {
            let write = async { panic!("the host is what writes the config") };
            session
                .resolve_permission_always(id, patterns, write.boxed())
                .await
        }
        answer => session.resolve_permission(id, answer).await,
    }
}

#[tokio::test]
async fn the_first_answer_counts_and_the_other_client_is_refused() {
    let touch = || commands(&["touch"]);
    for (given, recorded, entries) in [
        (PermissionAnswer::Once, PermissionDecision::Once, 0),
        (
            PermissionAnswer::Session(touch()),
            PermissionDecision::Session,
            0,
        ),
        (
            PermissionAnswer::Always(touch()),
            PermissionDecision::Always,
            1,
        ),
        (PermissionAnswer::deny(None), PermissionDecision::Deny, 0),
    ] {
        let config = Config::new(Write::Works);
        let host = asking(Some(Arc::clone(&config)));
        let (one, _left) = joined(&host).await;
        let (other, _left) = joined(&host).await;
        let mut events = one.subscribe(None).await.unwrap();
        let mut theirs = other.subscribe(None).await.unwrap();
        one.send("go".into()).await.unwrap();
        host.model.run(0, "touch made").await;
        let id = asked(&mut events).await;
        assert_eq!(asked(&mut theirs).await, id);

        answer(&one, &id, given.clone())
            .await
            .expect("nobody was quicker");
        for late in [given, PermissionAnswer::Once] {
            let late = soon("it is answered", answer(&other, &id, late)).await;
            invalid(late, "is pending");
        }
        host.model.say(1, "done").await;
        for events in [&mut events, &mut theirs] {
            assert_eq!(settled(events).await, (vec![recorded], Vec::new()));
        }
        assert_eq!(host.made("made"), recorded != PermissionDecision::Deny);
        assert_eq!(config.written().len(), entries, "{recorded:?}");
        agree(&one, &host).await;
        agree(&other, &host).await;
    }
}

/// Also when it is given without a way to write: nobody but the host could.
#[tokio::test]
async fn always_is_written_by_the_host_however_it_is_given() {
    let config = Config::new(Write::Works);
    let host = asking(Some(Arc::clone(&config)));
    let (session, _left) = joined(&host).await;
    let mut events = session.subscribe(None).await.unwrap();
    session.send("go".into()).await.unwrap();
    host.model.run(0, "touch made").await;
    let id = asked(&mut events).await;
    session
        .resolve_permission(&id, PermissionAnswer::Always(commands(&["touch"])))
        .await
        .expect("it is taken");
    assert_eq!(
        config.written(),
        [r#"permissions.commands."touch" = allow"#]
    );
}

#[tokio::test]
async fn a_client_is_told_why_its_answer_is_not_in_the_config() {
    let config = Config::new(Write::Fails("touch"));
    let host = asking(Some(Arc::clone(&config)));
    let (one, _left) = joined(&host).await;
    let (other, _left) = joined(&host).await;
    let mut events = one.subscribe(None).await.unwrap();
    let mut theirs = other.subscribe(None).await.unwrap();
    one.send("go".into()).await.unwrap();
    host.model.run(0, "touch made").await;
    let id = asked(&mut events).await;
    let always = PermissionAnswer::Always(commands(&["touch"]));
    answer(&one, &id, always).await.expect("it counts");
    host.model.say(1, "done").await;
    let (decisions, warnings) = settled(&mut events).await;
    assert_eq!(decisions, [PermissionDecision::Session]);
    let [(message, hint)] = &warnings[..] else {
        panic!("it is said once: {warnings:?}");
    };
    assert!(message.contains("only for this session"), "{message}");
    assert!(hint.contains("permissions.commands"), "{hint}");
    let theirs = settled(&mut theirs).await;
    assert_eq!(theirs, (vec![PermissionDecision::Session], Vec::new()));
    assert!(one.snapshot().await.unwrap().warnings.is_empty());
}

#[tokio::test]
async fn a_glob_the_question_does_not_ask_about_leaves_it_open() {
    let host = asking(Some(Config::new(Write::Works)));
    let (session, _left) = joined(&host).await;
    let mut events = session.subscribe(None).await.unwrap();
    session.send("go".into()).await.unwrap();
    host.model.run(0, "> made").await;
    let id = asked(&mut events).await;
    let read = || vec![PermissionPattern::file("made", PermissionAccess::Read)];
    for (given, why) in [
        (
            PermissionAnswer::Session(read()),
            "does not ask what the file glob",
        ),
        (PermissionAnswer::Always(read()), "would not settle"),
    ] {
        invalid(answer(&session, &id, given).await, why);
    }
    answer(&session, &id, PermissionAnswer::Once)
        .await
        .expect("it is still open");
}

#[tokio::test]
async fn a_session_stands_as_its_host_says() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    let same = |what: &'static str| {
        let (session, theirs) = (Arc::clone(&session), Arc::clone(&host.session));
        async move {
            eventually(what, || session.standing() == theirs.standing()).await;
            session.standing()
        }
    };
    let fresh = same("it is untouched").await;
    let done = Standing::default().with_finished(true).with_empty(true);
    assert_eq!(fresh, done);
    session.send("go".into()).await.unwrap();
    assert_eq!(
        session.standing(),
        Standing::default().with_used(true),
        "it is told before the send returns"
    );
    host.model.say(0, "done").await;
    soon("the turn ends", session.wait_idle()).await.unwrap();
    assert_eq!(same("the turn is over").await, done.with_used(true));
}

/// A host that says nothing of it, or nothing any more, is not taken for one that is done.
#[tokio::test]
async fn a_session_whose_host_cannot_say_claims_nothing() {
    let (mut host, session) = Scripted::join().await;
    assert_eq!(session.standing(), Standing::default());
    let standing = serde_json::json!({"finished": true, "empty": true});
    let activity = serde_json::json!({"phase": "idle", "standing": standing});
    host.say(&[tell("state", serde_json::json!({"activity": activity}))])
        .await;
    let done = Standing::default().with_finished(true).with_empty(true);
    eventually("it is told", || session.standing() == done).await;
    drop(host);
    eventually("it is lost", || session.activity().ended).await;
    assert_eq!(session.standing(), Standing::default());
}

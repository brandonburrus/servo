//! What reaches the host in the order it was given, and what is known once a call returns.

use servo_agent_core::connection::RemoteSession;
use servo_agent_plugin_sdk::{
    Attachment, Input, PermissionMode, SessionDriver as _, SessionRef as _,
};

use super::scripted::{Scripted, answer, tell};
use super::*;

/// A message whose file has to be with the host before the message can go.
fn with_file(text: &str) -> Input {
    Input::new(text).with_attachments(vec![Attachment::new("a.png", PNG.to_vec())])
}

/// Give `session` a message in the way `method` names, up to where it first has to wait.
fn given(session: &Arc<RemoteSession>, method: &str, message: Input) -> JoinHandle<Result<()>> {
    let (session, steers) = (Arc::clone(session), method == "steer");
    let mut giving = Box::pin(async move {
        match steers {
            true => session.steer(message).await.map(drop),
            false => session.send(message).await.map(drop),
        }
    });
    assert!(giving.as_mut().now_or_never().is_none());
    tokio::spawn(giving)
}

/// A file goes ahead of its message, and what is given meanwhile would be read first.
#[tokio::test]
async fn a_message_waits_for_the_files_of_the_one_before() {
    for [first, second] in [["send", "steer"], ["steer", "send"], ["steer", "steer"]] {
        let (mut host, session) = Scripted::join().await;
        let one = given(&session, first, with_file("with a file"));
        let other = given(&session, second, Input::new("behind it"));

        let attach = host.asked("attachment").await;
        let attached = serde_json::json!({"attachment_id": "file_1", "name": "a.png"});
        host.answer(&attach, attached).await;
        for (method, text, turn) in [
            (first, "with a file", "turn_1"),
            (second, "behind it", "turn_2"),
        ] {
            let message = host.asked(method).await;
            assert_eq!(message["params"]["text"], text, "{first}, {second}");
            let taken = match method {
                "steer" => serde_json::json!({"delivery": "queued", "turn_id": turn}),
                _ => serde_json::json!({"turn_id": turn}),
            };
            host.answer(&message, taken).await;
        }
        for given in [one, other] {
            soon("it is taken", given).await.unwrap().unwrap();
        }
    }
}

/// The host says what a call changed before it answers the call, so whoever made the call
/// finds the change made.
#[tokio::test]
async fn a_call_returns_once_all_that_was_said_before_its_answer_is_known() {
    let (mut host, session) = Scripted::join().await;
    let setting = tokio::spawn({
        let session = Arc::clone(&session);
        async move {
            session.set_permission_mode(PermissionMode::All).await?;
            Ok::<_, Error>(session.background().expect("its jobs").active_ids())
        }
    });
    let set = host.asked("set").await;
    // More than is taken in one go, and the answer right behind it.
    let mut said: Vec<_> = (1..=1000)
        .map(|job| tell("state", serde_json::json!({"jobs": [format!("job_{job}")]})))
        .collect();
    said.push(answer(&set, serde_json::json!({})));
    host.say(&said).await;

    let known = soon("it is answered", setting).await.unwrap().unwrap();
    assert_eq!(known.len(), 1);
    assert_eq!(known[0].to_string(), "job_1000");
}

use std::path::PathBuf;

use servo_agent_plugin_sdk::{SessionId, SessionRef as _};
use tokio::task::spawn_blocking;

use super::*;
use crate::args::{HelpTopic, Task};
use crate::host::tests::{at_home, eventually, running};
use crate::verbs;

fn sends(id: &SessionId, text: &str) -> SendArgs {
    SendArgs {
        id: id.to_string(),
        message: Task::Text(text.to_owned()),
        steer: false,
        attach: Vec::new(),
        from: None,
        wait: false,
    }
}

async fn send(args: SendArgs) -> Result<u8, Fail> {
    let verb = verbs::page(HelpTopic::SessionSend).expect("a command");
    let sent = spawn_blocking(move || run(args, verb, Vec::new()));
    sent.await.expect("it ends")
}

/// The model cannot be reached, so the first message is still at work as the others come.
#[test]
fn a_message_is_in_the_log_once_it_is_sent() {
    at_home(
        "sessions::sending::tests::a_message_is_in_the_log_once_it_is_sent",
        |root| async move {
            let id = running(&root, root.join("project")).await;
            let log = || {
                let path = format!("home/.servo/sessions/{id}/events.jsonl");
                std::fs::read_to_string(root.join(path)).unwrap_or_default()
            };
            for text in ["the first", "behind it", "for now"] {
                let args = SendArgs {
                    steer: text == "for now",
                    from: (text == "behind it").then(|| "acme/app#7".to_owned()),
                    ..sends(&id, text)
                };
                assert_eq!(send(args).await.expect("it is sent"), 0);
                let log = log();
                let line = log.lines().find(|line| line.contains(text));
                let line = line.unwrap_or_else(|| panic!("{text}: {log}"));
                assert_eq!(line.contains("acme/app#7"), text == "behind it", "{line}");
                assert_eq!(line.contains("steering"), text == "for now", "{line}");
            }

            let hosts = host::for_script().expect("a home");
            let session = hosts.running(&id).await.expect("a look").expect("it runs");
            let waited = tokio::spawn(send(SendArgs {
                wait: true,
                ..sends(&id, "the last of them")
            }));
            eventually("it is sent", || log().contains("the last of them")).await;
            session.stop().await.expect("it ends");
            let waited = waited.await.expect("it ends").expect("it is over");
            assert_eq!(waited, 3);
        },
    );
}

#[test]
fn nothing_is_sent_of_what_cannot_be_read() {
    at_home(
        "sessions::sending::tests::nothing_is_sent_of_what_cannot_be_read",
        |root| async move {
            let id = running(&root, root.join("project")).await;
            let nobody = SessionId::new("01JR0000000000000000000ZZZ");
            let refused = [
                (sends(&nobody, "go on"), "01JR0000000000000000000ZZZ"),
                (sends(&id, "  \n"), "the message is empty"),
                (
                    SendArgs {
                        attach: vec![PathBuf::from("not-there.png")],
                        ..sends(&id, "look")
                    },
                    "not-there.png",
                ),
            ];
            for (args, why) in refused {
                let refused = send(args).await.expect_err("it is refused").to_string();
                assert!(refused.contains(why), "{refused}");
            }
            let hosts = host::for_script().expect("a home");
            let session = hosts.running(&id).await.expect("a look").expect("it runs");
            assert!(!session.activity().busy, "nothing was sent");
            session.stop().await.expect("it ends");
        },
    );
}

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use super::*;
use crate::host::tests::at_home_with;
use crate::rpc::voicing::Voicing;

/// Says a word, how loud it is, and that word settled once it is told to stop.
const HELPER: &str = r#"#!/bin/sh
echo '{"say":"alive"}'
echo "held by $TERM_PROGRAM" >> "$SERVO_HOME/orders"
while read -r order; do
  echo "$order" >> "$SERVO_HOME/orders"
  case "$order" in
    *'"start"'*) n=${order#*\"recording\":}; n=${n%%,*}
      echo "{\"say\":\"level\",\"recording\":$n,\"level\":42}"
      echo "{\"say\":\"partial\",\"recording\":$n,\"text\":\"tidy\"}" ;;
    *'"stop"'*)
      echo "{\"say\":\"warning\",\"recording\":$n,\"message\":\"slow\",\"hint\":\"wait\"}"
      echo "{\"say\":\"settled\",\"recording\":$n,\"text\":\"Tidy.\"}"
      echo "{\"say\":\"over\",\"recording\":$n}" ;;
  esac
done
"#;

fn local() -> Value {
    let mut hello = hello(PROTOCOL);
    hello["local_voice"] = json!(true);
    hello
}

/// An app whose helper is [`HELPER`].
async fn listening(root: &Path) -> Other {
    listening_at(root, At::Process).await
}

async fn listening_at(root: &Path, at: At) -> Other {
    let helper = root.join("helper");
    std::fs::write(&helper, HELPER).expect("written");
    std::fs::set_permissions(&helper, PermissionsExt::from_mode(0o755)).expect("set");
    let home = root.join("home/.servo");
    let hosts = Hosts::new(home.clone(), program(root));
    let mut app = App::new(home, hosts, Given::default(), at);
    app.voicing = Voicing::new(Some(helper));
    let mut other = Other::silent(&Arc::new(app));
    other.call("hello", local()).await;
    other
}

/// Put files of the right size where `status` says that they are missing.
fn installed(root: &Path, status: &Value) {
    let models = root.join("home/.servo/models/voice");
    std::fs::create_dir_all(&models).expect("made");
    std::fs::write(models.join(".lock"), "").expect("written");
    for file in status["result"]["files"].as_array().expect("files") {
        let url = file["url"].as_str().expect("a url");
        let name = url.rsplit('/').next().expect("a name");
        match name.strip_suffix(".tar.gz") {
            Some(folder) => std::fs::create_dir(models.join(folder)).expect("made"),
            // It has holes, so it takes no room.
            None => std::fs::File::create(models.join(name))
                .and_then(|made| made.set_len(file["bytes"].as_u64().expect("a size")))
                .expect("made"),
        }
    }
}

/// What is told about the recording until it ends, or until `method` is.
async fn heard(other: &mut Other, method: &str) -> Vec<Value> {
    let mut told = Vec::new();
    loop {
        let said = other.hears().await.expect("it goes on");
        let is_last = said["method"] == method;
        if said["method"]
            .as_str()
            .is_some_and(|it| it.starts_with("voice."))
        {
            told.push(json!([said["method"], said["params"]]));
        }
        if is_last {
            return told;
        }
    }
}

#[test]
fn an_app_on_this_machine_listens_to_one_recording_after_another() {
    at_home(
        "rpc::tests::voicing::an_app_on_this_machine_listens_to_one_recording_after_another",
        |root| async move {
            let mut other = listening(&root).await;
            let status = other.call("voice.status", json!({})).await;
            assert_eq!(status["result"]["state"], "not_installed", "{status}");
            assert_eq!(status["result"]["files"].as_array().map(Vec::len), Some(2));
            let early = other.call("voice.start", json!({})).await;
            assert_eq!(early["error"]["data"]["code"], "not_available", "{early}");

            installed(&root, &status);
            let status = other.call("voice.status", json!({})).await;
            assert_eq!(status["result"], json!({"state": "ready"}), "{status}");

            let started = other.ask("voice.start", json!({})).await;
            let mut told = heard(&mut other, "voice.text").await;
            let again = other.call("voice.start", json!({})).await;
            assert_eq!(again["error"]["data"]["code"], "busy", "{again}");
            let kept = other.call("voice.remove", json!({})).await;
            assert_eq!(kept["error"]["data"]["code"], "busy", "{kept}");
            assert!(started > 0);
            other.ask("voice.stop", json!({})).await;
            told.extend(heard(&mut other, "voice.ended").await);
            assert_eq!(
                told,
                [
                    json!(["voice.level", {"level": 42}]),
                    json!(["voice.text", {"settled": "", "pending": "tidy"}]),
                    json!(["voice.warning", {"warning": {"message": "slow", "hint": "wait"}}]),
                    json!(["voice.text", {"settled": "Tidy.", "pending": ""}]),
                    json!(["voice.ended", {}]),
                ]
            );

            other.ask("voice.start", json!({})).await;
            heard(&mut other, "voice.text").await;
            other.ask("voice.cancel", json!({})).await;
            let told = heard(&mut other, "voice.ended").await;
            assert_eq!(told, [json!(["voice.ended", {}])]);

            let removed = other.call("voice.remove", json!({})).await;
            assert_eq!(removed["result"], json!({}), "{removed}");
            let status = other.call("voice.status", json!({})).await;
            assert_eq!(status["result"]["state"], "not_installed", "{status}");
            let orders = std::fs::read_to_string(root.join("home/.servo/orders"));
            let orders = orders.expect("read");
            assert!(orders.contains(r#""levels":true"#), "{orders}");
            assert!(orders.contains("held by Servo"), "{orders}");
        },
    );
}

#[test]
fn another_servo_that_listens_and_a_plugin_that_is_off_are_told_apart() {
    at_home(
        "rpc::tests::voicing::another_servo_that_listens_and_a_plugin_that_is_off_are_told_apart",
        |root| async move {
            let mut other = listening(&root).await;
            let status = other.call("voice.status", json!({})).await;
            installed(&root, &status);
            let place = root.join("home/.servo/models/voice/.in-use");
            let held = std::fs::File::create(place).expect("made");
            held.lock().expect("locked");
            let status = other.call("voice.status", json!({})).await;
            assert_eq!(status["result"]["state"], "in_use", "{status}");
            let refused = other.call("voice.start", json!({})).await;
            assert_eq!(refused["error"]["data"]["code"], "not_available");
            drop(held);
            let status = other.call("voice.status", json!({})).await;
            assert_eq!(status["result"]["state"], "ready", "{status}");

            let hold = json!({"key": "voice.record", "value": "hold"});
            other.call("config.set", hold).await;
            let status = other.call("voice.status", json!({})).await;
            let held = json!({"state": "ready", "holds": true});
            assert_eq!(status["result"], held, "{status}");

            let off = json!({"key": "voice.disabled", "value": true});
            let off = other.call("config.set", off).await;
            assert_eq!(off["result"]["changed"], true, "{off}");
            let status = other.call("voice.status", json!({})).await;
            assert_eq!(status["result"]["state"], "off", "{status}");
        },
    );
}

/// Every call is refused to an app that says `hello`.
async fn refused(root: &Path, hello: Value) {
    let mut other = Other::silent(&app(root));
    other.call("hello", hello).await;
    for call in ["status", "install", "remove", "start", "stop", "cancel"] {
        let refused = other.call(&format!("voice.{call}"), json!({})).await;
        let code = &refused["error"]["data"]["code"];
        assert_eq!(code, "not_available", "{call}: {refused}");
    }
}

#[test]
fn an_app_that_is_not_known_to_be_here_gets_no_microphone() {
    at_home(
        "rpc::tests::voicing::an_app_that_is_not_known_to_be_here_gets_no_microphone",
        |root| async move { refused(&root, hello(PROTOCOL)).await },
    );
}

#[test]
fn an_app_over_ssh_gets_no_microphone_whatever_it_says() {
    at_home_with(
        "rpc::tests::voicing::an_app_over_ssh_gets_no_microphone_whatever_it_says",
        &[("SSH_CONNECTION", "10.0.0.1 1 10.0.0.2 22")],
        |root| async move { refused(&root, local()).await },
    );
}

/// A page can be anywhere, so its word that it is here counts for nothing.
#[test]
fn a_page_of_a_browser_never_hears_the_microphone() {
    at_home(
        "rpc::tests::voicing::a_page_of_a_browser_never_hears_the_microphone",
        |root| async move {
            let mut other = listening_at(&root, At::Page).await;
            for method in ["voice.status", "voice.start", "voice.install"] {
                let refused = other.call(method, json!({})).await;
                let code = &refused["error"]["data"]["code"];
                assert_eq!(code, "not_available", "{method}: {refused}");
            }
        },
    );
}

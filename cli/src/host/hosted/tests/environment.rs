//! Commands reach the person where the last terminal is.

use std::path::PathBuf;

use servo_agent_core::connection::{Client, RemoteSession};
use servo_agent_plugin_sdk::protocol::connection::{ClientKind, Hello, SurfaceEnv};

use super::*;
use crate::host::SERVO_VERSION;
use crate::tests::in_throwaway_home;

/// Run `body` in a terminal on the screen "one", whose hosts are started on another one, as
/// if somebody else had started them.
fn on_a_screen<F: Future<Output = ()>>(test: &str, body: impl FnOnce(PathBuf, Hosted) -> F) {
    let test = format!("host::hosted::tests::environment::{test}");
    let env = [("SERVO_MODELS_DEV_URL", ""), ("DISPLAY", "one")];
    in_throwaway_home(&test, &env, |root| {
        let config = json!({
            "model": {"default": "mock/scenario"},
            "providers": {"mock": {
                "base_url": "https://api.example.test/v1", "api_key_env": "PATH",
            }},
            "sandbox": {"mode": "none", "env_allow": ["PATH", "HOME", "DISPLAY"]},
        });
        std::fs::write(root.join("home/.servo/config.json"), config.to_string()).expect("write");
        let terminal = hosted(root);
        let script = std::fs::read_to_string(root.join("servo")).expect("read");
        scripted(
            root,
            &format!("DISPLAY='the host'\nexport DISPLAY\n{script}"),
        );
        crate::driving_runtime()
            .expect("a runtime")
            .block_on(body(root.to_path_buf(), terminal));
    });
}

/// The screen that a command of `session` has.
async fn seen(root: &Path, session: &dyn SessionHandle) -> String {
    let file = root.join("project/seen");
    let _ = std::fs::remove_file(&file);
    let ran = session.run_shell("printf \"[$DISPLAY]\" > seen").await;
    ran.expect("it runs");
    let read = || std::fs::read_to_string(&file).unwrap_or_default();
    eventually("the command is done", || read().ends_with(']')).await;
    // It has no turn to report, and is idle again all the same.
    let _ = session.wait_idle().await;
    read()
}

/// Another terminal of the session, whose screen is `screen` if it has one.
async fn other(root: &Path, id: &SessionId, screen: Option<&str>) -> Arc<RemoteSession> {
    let host = files(root).find(id).expect("read").expect("it has a host");
    let env = SurfaceEnv::of(|name| screen.filter(|_| name == "DISPLAY").map(str::to_owned));
    let hello = Hello::new(ClientKind::Surface, SERVO_VERSION).with_env(Some(env));
    let connected = Client::connect(&host.socket, hello).await;
    let joined = RemoteSession::join(connected.expect("it is greeted")).await;
    joined.expect("it is joined")
}

#[test]
fn a_command_has_the_screen_of_the_terminal_that_came_last() {
    on_a_screen(
        "a_command_has_the_screen_of_the_terminal_that_came_last",
        |root, terminal| async move {
            let opened = terminal.create(new_in(&root)).await.expect("it opens");
            let session = opened.session;
            assert_eq!(seen(&root, &*session).await, "[one]");
            let two = other(&root, &session.id(), Some("two")).await;
            assert_eq!(seen(&root, &*session).await, "[two]");
            let without = other(&root, &session.id(), None).await;
            assert_eq!(seen(&root, &*session).await, "[]");
            without.leave().await.expect("it leaves");
            assert_eq!(seen(&root, &*session).await, "[two]");
            two.leave().await.expect("it leaves");
            assert_eq!(seen(&root, &*session).await, "[one]");

            // Nobody is there then, and a command of another client that is no surface has
            // what the host was started with.
            let id = session.id();
            let host = files(&root).find(&id).expect("read").expect("it has one");
            let left = terminal.leave(session, EndReason::Interrupted).await;
            left.expect("it is left");
            let hello = Hello::new(ClientKind::Script, SERVO_VERSION);
            let script = Client::connect(&host.socket, hello).await.expect("greeted");
            let script = RemoteSession::join(script).await.expect("it is joined");
            assert_eq!(seen(&root, &*script).await, "[the host]");
            script.stop().await.expect("it ends");
        },
    );
}

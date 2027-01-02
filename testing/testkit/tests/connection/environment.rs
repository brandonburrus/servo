//! What the commands of a session have of the environment of whoever is attached to it.

use serde_json::json;
use servo_agent_plugin_sdk::protocol::connection::SurfaceEnv;

use super::agents::Tree;
use super::remote::eventually;
use super::*;

fn screen(name: &'static str) -> Option<SurfaceEnv> {
    Some(SurfaceEnv::of(|var| {
        (var == "DISPLAY").then(|| name.to_owned())
    }))
}

/// A client that greets `host` as `kind`, and says that its environment is `env`.
pub(super) async fn greets(host: &Host, kind: ClientKind, env: Option<SurfaceEnv>) -> Surface {
    let (stream, left) = host.accept();
    let hello = Hello::new(kind, "1.2.3").with_env(env);
    let Ok(Connected::Ready {
        client,
        welcome,
        from_host,
    }) = Client::over(stream, hello).await
    else {
        panic!("both ends are this build");
    };
    Surface {
        client,
        welcome,
        from_host,
        left,
        state: State::default(),
    }
}

/// The screen that a command of the person has.
async fn seen(host: &Host) -> String {
    let said = || {
        let events = host.sink.committed();
        let finished = events.into_iter().filter_map(|event| match event.payload {
            EventPayload::ShellFinished { outcome, .. } => Some(outcome.output_inline),
            _ => None,
        });
        finished.collect::<Vec<_>>()
    };
    let before = said().len();
    let ran = host.session.run_shell("printf \"$DISPLAY\"").await;
    ran.expect("the session is idle");
    eventually("the command ends", || said().len() > before).await;
    soon("it is idle again", host.session.wait_idle())
        .await
        .ok();
    said().pop().expect("it said something")
}

#[tokio::test]
async fn a_command_reaches_the_person_at_the_surface_that_came_last() {
    let host = Host::start();
    assert_eq!(seen(&host).await, "the host's");
    let one = greets(&host, ClientKind::Surface, screen("one")).await;
    assert_eq!(seen(&host).await, "one");
    let two = greets(&host, ClientKind::Surface, screen("two")).await;
    assert_eq!(seen(&host).await, "two");

    // One goes in order and the other without a word, as a terminal that is killed.
    two.client.call(Leave::default()).await.expect("it leaves");
    assert_eq!(
        soon("it is gone", two.left).await.unwrap(),
        Left::Deliberately
    );
    assert_eq!(seen(&host).await, "one");
    drop((one.client, one.from_host));
    assert_eq!(soon("it is gone", one.left).await.unwrap(), Left::Lost);
    assert_eq!(seen(&host).await, "the host's");
}

/// It has no screen, so a command must not be sent to the one of somebody else.
#[tokio::test]
async fn a_variable_that_the_last_surface_does_not_have_is_unset() {
    let host = Host::start();
    let _one = greets(&host, ClientKind::Surface, screen("one")).await;
    let _two = greets(&host, ClientKind::Surface, Some(SurfaceEnv::default())).await;
    assert_eq!(seen(&host).await, "");
}

/// Nobody is at a preview or a script, and a surface that says nothing of its environment
/// may be of a version that does not know how.
#[tokio::test]
async fn only_a_surface_that_says_so_changes_what_commands_have() {
    let host = Host::start();
    let _preview = greets(&host, ClientKind::Preview, screen("a preview")).await;
    let _script = greets(&host, ClientKind::Script, screen("a script")).await;
    assert_eq!(seen(&host).await, "the host's");
    let _one = greets(&host, ClientKind::Surface, screen("one")).await;
    let _silent = greets(&host, ClientKind::Surface, None).await;
    let _script = greets(&host, ClientKind::Script, screen("a script")).await;
    assert_eq!(seen(&host).await, "one");
}

/// Not even a value that is refused is repeated, since the answer can end up in a log.
#[tokio::test]
async fn an_environment_that_cannot_be_used_is_refused_without_its_values() {
    let host = Host::start();
    let (stream, _left) = host.accept();
    let (read, mut write) = tokio::io::split(stream);
    let mut lines = BufReader::new(read).lines();
    let hello = json!({
        "jsonrpc": "2.0", "id": 1, "method": "hello",
        "params": {
            "protocol": 10, "version": "1", "client": "surface",
            "env": {"DISPLAY": ["a secret"]},
        },
    });
    let hello = format!("{hello}\n");
    write.write_all(hello.as_bytes()).await.expect("sent");
    let answer = soon("it answers", lines.next_line())
        .await
        .unwrap()
        .unwrap();
    assert!(
        answer.contains("DISPLAY") && answer.contains("error"),
        "{answer}"
    );
    assert!(!answer.contains("secret"), "{answer}");
    assert_eq!(seen(&host).await, "the host's");
}

/// The model's commands, and those of an agent that was already there when the surface came.
#[tokio::test]
async fn the_commands_of_the_model_and_of_its_agents_reach_the_person_too() {
    let tree = Tree::new();
    let agent = tree.agent("look with me", 0).await;
    let sent = tree.host.session.send("look around".into()).await;
    sent.expect("it is taken");
    // The `n`th commands of the two, which both of them are asked for.
    let seen = async |n: usize| {
        let mut seen = Vec::new();
        for (model, log) in [(&tree.host.model, &tree.top), (&agent.model, &agent.fanout)] {
            model.run(n, "printf \"$DISPLAY\"").await;
            model.reply(n + 1).await;
            let said = |event: Event| match event.payload {
                EventPayload::ToolFinished { outcome, .. } => Some(outcome.output_inline),
                _ => None,
            };
            seen.push(log.committed().into_iter().rev().find_map(said));
        }
        seen.into_iter()
            .map(Option::unwrap_or_default)
            .collect::<Vec<_>>()
    };
    assert_eq!(seen(0).await, ["the host's", "the host's"]);
    let one = greets(&tree.host, ClientKind::Surface, screen("one")).await;
    assert_eq!(seen(1).await, ["one", "one"]);
    drop((one.client, one.from_host));
    assert_eq!(soon("it is gone", one.left).await.unwrap(), Left::Lost);
    assert_eq!(seen(2).await, ["the host's", "the host's"]);
}

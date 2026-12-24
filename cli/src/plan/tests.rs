use super::*;
use servo_agent_core::DiscardEvents;
use servo_agent_sdk::{Command, CommandIo, CommandSpec, Invocation};

/// `servo` run inside the session asks it over the socket, whatever it hosts.
#[tokio::test]
async fn a_session_that_hosts_no_commands_still_opens_its_socket_and_links_servo() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bin = dir.path().join("bin");
    let dispatcher = build_dispatcher(
        &Socket::Start,
        None,
        Some(bin.clone()),
        &[],
        &Emitter::new(Arc::new(DiscardEvents)),
        None,
    )
    .expect("a dispatcher starts");

    assert!(dispatcher.socket().exists());
    assert_eq!(
        std::fs::read_link(bin.join(crate::plugins::program())).expect("a link"),
        std::env::current_exe().expect("this binary"),
    );
}

/// A command that waits for the owner's answer.
struct Asks;

#[async_trait::async_trait]
impl Command for Asks {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("ask", "Ask the owner.", "usage: ask")
    }

    fn requires_owner(&self) -> bool {
        true
    }

    async fn invoke(&self, _: Invocation, _: CommandIo) -> PluginResult<i32> {
        Ok(0)
    }
}

#[test]
fn a_copy_of_a_session_with_an_owner_is_refused_what_only_an_owner_answers() {
    let asks: Arc<dyn Command> = Arc::new(Asks);
    let offered = RegisteredCommand::from_command("core", 0, asks.spec(), asks);
    let role = |verbatim: Option<&str>| Role::Child {
        base: None,
        scope: Scope::Names(vec!["ask".to_owned()]),
        no_tools: false,
        agent: Some(AgentPrompt {
            verbatim: verbatim.map(str::to_owned),
            ..AgentPrompt::default()
        }),
    };

    let copy = role(Some("- ask: Ask the owner."));
    assert!(copy.lists_owner_commands());
    let [withheld] = copy
        .commands(vec![offered.clone()], false)
        .try_into()
        .expect("its prompt lists it");
    let code = crate::blocking::block_on(async {
        let io = CommandIo::new(tokio::io::sink(), tokio::io::sink());
        withheld
            .command()
            .invoke(Invocation::new(Vec::new(), ".".into()), io)
            .await
    });
    assert_eq!(code.expect("answered"), 2);

    // One with a prompt of its own is not told of it, so there is nothing to refuse.
    let fresh = role(None);
    assert!(!fresh.lists_owner_commands());
    assert!(fresh.commands(vec![offered], false).is_empty());
}

use super::*;
use servo_agent_core::{DiscardEvents, SessionStore};
use servo_agent_plugin_sdk::{Command, CommandIo, CommandSpec, Invocation};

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
            verbatim: verbatim.map(|text| (text.to_owned(), None)),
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

/// A reload settles again who is asked. An agent's session can be the one the owner has
/// open, and is asked about like any other then.
#[tokio::test]
async fn a_reload_goes_on_asking_in_a_session_that_a_surface_has_open() {
    let dir = tempfile::tempdir().expect("temp dir");
    let prepared = crate::assemble::tests::prepared(dir.path());
    let store = SessionStore::new(dir.path().join("store"));
    let cwd = dir.path().to_str().expect("a plain path");
    let open = store.create(crate::assemble::tests::new_session(cwd));
    let open = open.expect("a session");
    let role = Role::Child {
        base: None,
        scope: Scope::Names(Vec::new()),
        no_tools: false,
        agent: None,
    };
    let asks = |open_in_a_surface: bool| {
        let wired = wire(WireInput {
            prepared: &prepared,
            open: &open,
            workspace: cwd,
            emitter: &Emitter::new(Arc::new(DiscardEvents)),
            role: &role,
            handle: Arc::new(crate::manager::tests::Named(open.meta().id.clone())),
            existing: None,
            asks: open_in_a_surface,
            approve: None,
            headless: &Arc::new(Mutex::new(
                ApprovalReport::new(ApprovalPolicy::Never).with_asks(true),
            )),
            permissions: &SharedPermissions {
                hooks: Default::default(),
                held: Arc::new(Permissions::new(&prepared.config.permissions)),
                own: open_in_a_surface,
                above: None,
            },
            read_only: false,
            offline: Arc::default(),
            hold: Arc::default(),
        });
        wired.expect("it is wired again").approval.asks
    };
    assert!(asks(true));
    assert!(!asks(false), "an agent asks through the session above it");
}

/// A command that only a run of an automation has.
struct Notifies;

#[async_trait::async_trait]
impl Command for Notifies {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("notify", "Tell the owner.", "usage: notify")
    }

    fn automation_only(&self) -> bool {
        true
    }

    async fn invoke(&self, _: Invocation, _: CommandIo) -> PluginResult<i32> {
        Ok(0)
    }
}

/// A command that only a session opened for a review has.
struct Reviews;

#[async_trait::async_trait]
impl Command for Reviews {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("reflect", "Reword one.", "usage: reflect")
    }

    fn purpose(&self) -> Option<&str> {
        Some("review")
    }

    async fn invoke(&self, _: Invocation, _: CommandIo) -> PluginResult<i32> {
        Ok(0)
    }
}

#[test]
fn only_a_session_that_was_opened_for_it_has_a_command_with_a_purpose() {
    let reviews: Arc<dyn Command> = Arc::new(Reviews);
    let offered = RegisteredCommand::from_command("core", 0, reviews.spec(), reviews);
    let has = |purpose: Option<&str>| {
        let role = Role::Top {
            described: None,
            owner: true,
            run_as: None,
            limited: false,
            read_only: None,
            automation: false,
            purpose: purpose.map(str::to_owned),
            only_command: None,
        };
        role.commands(vec![offered.clone()], false).len()
    };
    let had = [Some("review"), Some("other"), None].map(has);
    assert_eq!(had, [1, 0, 0]);

    let agent = Role::Child {
        base: None,
        scope: Scope::Names(vec!["reflect".to_owned()]),
        no_tools: false,
        agent: None,
    };
    assert!(agent.commands(vec![offered], false).is_empty());
}

#[test]
fn a_session_with_one_command_has_no_other() {
    let commands: [Arc<dyn Command>; 2] = [Arc::new(Reviews), Arc::new(Notifies)];
    let offered = commands.map(|it| RegisteredCommand::from_command("core", 0, it.spec(), it));
    let role = |only: &str| Role::Top {
        described: None,
        owner: true,
        run_as: None,
        limited: false,
        read_only: None,
        automation: true,
        purpose: None,
        only_command: Some(only.to_owned()),
    };
    let has = |only: &str| names_of(&role(only).commands(offered.to_vec(), false));
    assert_eq!(has("notify"), ["notify"]);
    // One that it could not have otherwise is not there for it either.
    assert!(has("reflect").is_empty());
}

#[test]
fn only_a_session_that_an_automation_started_has_what_is_for_its_run() {
    let notifies: Arc<dyn Command> = Arc::new(Notifies);
    let offered = RegisteredCommand::from_command("core", 0, notifies.spec(), notifies);
    let top = |automation: bool| Role::Top {
        described: None,
        owner: false,
        run_as: None,
        limited: false,
        read_only: None,
        automation,
        purpose: None,
        only_command: None,
    };
    assert_eq!(top(true).commands(vec![offered.clone()], false).len(), 1);
    assert!(top(false).commands(vec![offered.clone()], false).is_empty());

    let agent = Role::Child {
        base: None,
        scope: Scope::Names(vec!["notify".to_owned()]),
        no_tools: false,
        agent: None,
    };
    assert!(agent.commands(vec![offered], false).is_empty());
}

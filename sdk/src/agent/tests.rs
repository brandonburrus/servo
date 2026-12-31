use serde_json::json;

use super::*;

fn told(agent: &Agent) -> DescribedAgent {
    agent.0.described().expect("it can be described")
}

fn agent() -> Agent {
    Agent::new("mock/one")
        .instructions("You help.")
        .api_key("secret")
}

#[test]
fn an_agent_has_a_little_and_a_loop_has_nothing() {
    let plain = told(&agent());
    assert_eq!(
        (plain.model.as_str(), plain.instructions.as_str()),
        ("mock/one", "You help.")
    );
    // A shell has programs to read a file with.
    let is_scratch = |agent: &DescribedAgent| {
        let shell = agent.shell.as_ref().expect("a shell");
        shell.workspace.is_none()
            && !shell.unsandboxed
            && !agent.settings.contains_key("permissions.mode")
    };
    assert_eq!(plain.commands, [""; 0]);
    assert!(is_scratch(&plain));
    let closed = told(&agent().without_shell());
    assert_eq!(closed.commands, [READ]);
    assert!(closed.shell.is_none());
    let bare = AgentLoop::new("mock/one").api_key("secret");
    assert!(is_scratch(&bare.0.described().expect("described")));
    let bare = bare.without_shell().0.described().expect("described");
    assert_eq!(bare.commands, [""; 0]);

    let full = agent()
        .skills("/skills")
        .on_question(|_| async { Reply::declined() })
        .shell(Shell::scratch())
        .permissions(PermissionMode::All);
    let full = told(&full);
    assert_eq!(full.commands, [SKILL, ASK_USER]);
    assert_eq!(full.skills, [PathBuf::from("/skills")]);
    assert_eq!(full.settings["permissions.mode"], json!("all"));
    assert!(full.shell.is_some());
}

#[test]
fn each_built_in_is_described() {
    let lone = AgentLoop::new("mock/one").api_key("secret").without_shell();
    let bare = lone.clone();
    let limits = Limits::new().requests(3);
    let full = lone
        .with(Memory::for_user("ada").remind(false))
        .with(
            Subagents::new().define(
                Subagent::new("reader", "Reads.", "You read.")
                    .model("mock/two")
                    .only(["read"])
                    .limits(limits)
                    .read_only(),
            ),
        )
        .with(Jobs::new())
        .with(
            Web::new()
                .allow_hosts(["a.example"])
                .search(SearchService::tavily("search-key")),
        )
        .with(Mcp::program("one", "server", ["--fast"]).env("TOKEN", "mcp-key"))
        .with(Mcp::http("two", "https://b.example/").header("Authorization", "mcp-key"))
        .with(ContextFiles::new());
    let told = full.0.described().expect("described");
    let memory = told.memory.as_ref().expect("a memory");
    assert_eq!(memory.user.as_deref(), Some("ada"));
    assert_eq!(told.settings["memory.remind"], json!(false));
    let below = &told.subagents[0];
    assert_eq!(below.model.as_deref(), Some("mock/two"));
    assert_eq!(below.commands.as_deref(), Some(&["read".to_owned()][..]));
    assert_eq!(below.limits.requests, Some(3));
    assert!(below.read_only);
    // A long page is saved, and nothing else could open it.
    assert_eq!(told.commands, [READ, "job"]);
    let web = told.web.as_ref().expect("the web");
    assert_eq!(
        web.allow_hosts.as_deref(),
        Some(&["a.example".to_owned()][..])
    );
    let names: Vec<&str> = told.mcp_servers.iter().map(|it| it.name.as_str()).collect();
    assert_eq!(names, ["one", "two"]);
    assert!(told.context_files);
    for shown in [format!("{full:?}"), format!("{told:?}")] {
        assert!(
            !shown.contains("search-key") && !shown.contains("mcp-key"),
            "{shown}"
        );
        assert!(!shown.contains("\"secret\""), "{shown}");
    }

    let shared = bare.with(Memory::shared()).0.described();
    let shared = shared.expect("described").memory.expect("a memory");
    assert_eq!(shared.user, None);
}

#[test]
fn a_key_comes_from_where_the_program_says() {
    let of = |agent: Agent| {
        agent
            .0
            .key()
            .map(|key| key.map(|key| key.reveal().to_owned()))
    };
    assert_eq!(of(agent()), Ok(Some("secret".to_owned())));
    // Cargo sets these for a test.
    let named = Agent::new("mock/one").api_key_env("CARGO_PKG_NAME");
    assert_eq!(of(named), Ok(Some("servo-agent-sdk".to_owned())));
    let missing = Agent::new("mock/one").api_key_env("NO_SUCH_VARIABLE_HERE");
    assert!(matches!(of(missing), Err(Error::Invalid(why)) if why.contains("NO_SUCH")));
    // A provider on this computer needs none, so that is no error of the agent's.
    assert_eq!(of(Agent::new("no-such-provider/one")), Ok(None));
}

#[test]
fn what_servo_needs_is_told_as_something_to_do() {
    let hint = |need: &Need| match needs(need) {
        Error::Refused { hint, .. } => hint,
        other => panic!("{other:?}"),
    };
    assert!(hint(&Need::Provider).contains("api_key"));
}

#[test]
fn a_reply_that_fits_no_choice_is_in_the_persons_own_words() {
    use crate::protocol::QuestionReply::{self, Answered, AnsweredChoices, Declined};
    let offered = ["red".to_owned(), "blue".to_owned()];
    let chosen = |choices: &[&str]| AnsweredChoices {
        choices: choices.iter().map(|&it| it.to_owned()).collect(),
        context: None,
    };
    let own = |text: &str| AnsweredChoices {
        choices: Vec::new(),
        context: Some(text.to_owned()),
    };
    let one = |reply: Reply| reply.wire(&offered, false);
    let many = |reply: Reply| reply.wire(&offered, true);
    let open = |reply: Reply| reply.wire(&[], false);
    let cases: [(QuestionReply, QuestionReply); 10] = [
        (one(Reply::text("red")), chosen(&["red"])),
        (one(Reply::text("green")), own("green")),
        (one(Reply::choices(["red", "red"])), chosen(&["red"])),
        (one(Reply::choices(["red", "blue"])), own("red, blue")),
        (one(Reply::choices(["green"])), own("green")),
        (
            many(Reply::choices(["red", "blue"])),
            chosen(&["red", "blue"]),
        ),
        (many(Reply::choices([""; 0])), Declined),
        (open(Reply::choices(["red"])), Answered("red".to_owned())),
        (open(Reply::text(" ")), Declined),
        (one(Reply::declined()), Declined),
    ];
    for (at, (got, wanted)) in cases.into_iter().enumerate() {
        assert_eq!(got, wanted, "case {at}");
    }
}

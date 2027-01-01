use serde_json::json;

use super::*;

fn told(agent: &Agent) -> DescribedAgent {
    agent.0.described().expect("it can be described")
}

fn agent() -> Agent {
    Agent::new("shop")
        .model("mock/one")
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
        agent.shell.workspace.is_none()
            && !agent.shell.unsandboxed
            && !agent.settings.contains_key("permissions.mode")
    };
    assert_eq!(plain.commands, [""; 0]);
    assert!(is_scratch(&plain));
    let bare = AgentLoop::new("shop").model("mock/one").api_key("secret");
    let bare = bare.0.described().expect("described");
    assert!(is_scratch(&bare));
    assert_eq!(bare.commands, [""; 0]);

    let full = agent()
        .skills("/skills")
        .on_question(|_| async { Reply::declined() })
        .shell(Shell::scratch().allow_hosts(["a.example"]))
        .permissions(PermissionMode::All);
    let full = told(&full);
    assert_eq!(full.commands, [SKILL, ASK_USER]);
    assert_eq!(full.skills, [PathBuf::from("/skills")]);
    assert_eq!(full.settings["permissions.mode"], json!("all"));
    assert_eq!(full.shell.allow_hosts, ["a.example"]);
}

#[test]
fn each_built_in_is_described() {
    let lone = AgentLoop::new("shop").model("mock/one").api_key("secret");
    let bare = lone.clone();
    let limits = Limits::new().requests(3);
    let web = || {
        let web = Web::new().allow_hosts(["a.example"]);
        web.search(SearchService::tavily("search-key"))
    };
    let full = lone
        .tool(Memory::for_user("ada").remind(false))
        .agent(
            Agent::new("reader")
                .about("Reads.")
                .instructions("You read.")
                .model("mock/two")
                .tool(web())
                .limits(limits)
                .shell(Shell::scratch().read_only()),
        )
        .tool(Jobs::new())
        .tool(web())
        .tool(Mcp::program("one", "server", ["--fast"]).env("TOKEN", "mcp-key"))
        .tool(Mcp::http("two", "https://b.example/").header("Authorization", "mcp-key"))
        .tool(ContextFiles::new());
    let told = full.0.described().expect("described");
    let memory = told.memory.as_ref().expect("a memory");
    assert_eq!(memory.user.as_deref(), Some("ada"));
    assert_eq!(told.settings["memory.remind"], json!(false));
    let below = &told.subagents[0];
    assert_eq!(below.model.as_deref(), Some("mock/two"));
    assert_eq!(
        below.commands.as_deref(),
        Some(&["fetch".to_owned(), "search".to_owned()][..])
    );
    assert_eq!(below.limits.requests, Some(3));
    assert!(below.read_only);
    assert_eq!(told.only_below, [""; 0], "both have them");
    assert_eq!(told.commands, ["job"]);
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

    let shared = bare.tool(Memory::shared()).0.described();
    let shared = shared.expect("described").memory.expect("a memory");
    assert_eq!(shared.user, None);
}

fn mine(name: &str) -> Tool {
    Tool::new(name, "Mine.", |(): ()| async { Ok::<_, String>("mine") })
}

#[test]
fn what_an_agent_below_has_of_its_own_is_only_for_it() {
    let (shared, own) = (mine("shared"), mine("own"));
    let below = |name: &str| {
        let agent = Agent::new(name).about("Helps.").instructions("You help.");
        agent.tools([shared.clone(), own.clone()]).tool(Jobs::new())
    };
    let above = agent().tool(shared.clone());
    let told = told(&above.agents([below("one"), below("two")]));
    let names: Vec<&str> = told.tools.iter().map(|it| it.name.as_str()).collect();
    assert_eq!(names, ["shared", "own"]);
    assert_eq!(told.only_below, ["own", "job"]);
    for one in &told.subagents {
        let has = one.commands.clone().expect("a list");
        assert_eq!(has, ["shared", "own", "job"]);
        assert_eq!((one.model.as_ref(), one.limits.requests), (None, None));
    }
}

#[test]
fn what_would_not_hold_below_is_an_error() {
    let above = || {
        let agent = agent().tool(mine("own")).tool(Web::new());
        agent.shell(Shell::workspace("/")).setting("a.b", 1)
    };
    let below = || {
        Agent::new("helper")
            .about("Helps.")
            .instructions("You help.")
    };
    let fine = below()
        .setting("a.b", 1)
        .api_key("secret")
        .tool(Web::new())
        .shell(Shell::workspace("/").read_only());
    assert!(above().agent(fine).0.described().is_ok());
    for (agent, what) in [
        (below().agent(below()), "agents"),
        (below().hooks(Hooks::new().run_end(|_| async {})), "hooks"),
        (
            below().on_permission(|_| async { Decision::Allow }),
            "on_permission",
        ),
        (
            below().on_question(|_| async { Reply::declined() }),
            "on_question",
        ),
        (below().api_key("other"), "a key"),
        (below().setting("a.b", 2), "settings"),
        (below().permissions(PermissionMode::All), "settings"),
        (below().shell(Shell::scratch()), "a shell"),
        (below().home("/other"), "a home"),
        (below().servo("/other"), "a servo"),
        (below().skills("/skills"), "skills"),
        (below().tool(mine("own")), "another tool own"),
        (below().tool(Memory::shared()), "a memory"),
        (
            below().tool(Mcp::http("My Shop", "https://b.example/")),
            "lower-case",
        ),
        (below().tool(ContextFiles::new()), "context files"),
        (below().tool(Web::new().allow_hosts(["a.example"])), "Web"),
        (
            below().limits(Limits::new().time(std::time::Duration::from_secs(1))),
            "a limit of time",
        ),
    ] {
        let error = above().agent(agent).0.described().map(drop);
        let error = error.expect_err(what).to_string();
        assert!(error.contains("helper") && error.contains(what), "{error}");
    }
    let without_model = Agent::new("shop").0.described().map(drop);
    assert!(matches!(without_model, Err(Error::Invalid(why)) if why.contains("no model")));
}

#[test]
fn a_run_used_what_the_session_did_since_the_last() {
    use servo_agent_protocol::{SpendingCost, SpendingEntry, SpendingReport};
    let entry = |requests, input, cost: Option<u64>| {
        let mut entry =
            SpendingEntry::new(SessionId::new("one"), "mock/one").with_requests(requests);
        entry.usage.input_tokens = input;
        entry.cost = cost.map(|cost| SpendingCost::new(cost, 0, 0, 0, 0));
        entry
    };
    let report = |entries| {
        let mut report = SpendingReport::default();
        report.entries = entries;
        result::Spent::of(&report)
    };
    let one = report(vec![entry(2, 100, Some(5_000_000))]);
    let two = report(vec![entry(3, 150, Some(7_500_000)), entry(1, 9, Some(0))]);
    let used = two.since(one);
    assert_eq!((used.requests, used.input_tokens), (2, 59));
    assert_eq!(used.cost_micros, Some(3), "never less than it was");
    let unpriced = report(vec![entry(3, 150, Some(7_500_000)), entry(1, 9, None)]);
    assert_eq!(unpriced.since(one).cost_micros, None);
    let next = report(vec![entry(4, 200, Some(8_500_000)), entry(1, 9, None)]);
    assert_eq!(next.since(unpriced).cost_micros, Some(1));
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
    let named = Agent::new("shop")
        .model("mock/one")
        .api_key_env("CARGO_PKG_NAME");
    assert_eq!(of(named), Ok(Some("servo-agent-sdk".to_owned())));
    let missing = Agent::new("shop")
        .model("mock/one")
        .api_key_env("NO_SUCH_VARIABLE_HERE");
    assert!(matches!(of(missing), Err(Error::Invalid(why)) if why.contains("NO_SUCH")));
    // A provider on this computer needs none, so that is no error of the agent's.
    assert_eq!(
        of(Agent::new("shop").model("no-such-provider/one")),
        Ok(None)
    );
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
    use servo_agent_protocol::QuestionReply::{self, Answered, AnsweredChoices, Declined};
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

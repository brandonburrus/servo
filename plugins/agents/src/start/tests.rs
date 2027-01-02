use serde_json::json;
use servo_agent_plugin_sdk::AgentWorkspace;
use servo_agent_plugin_sdk::ProgramPlace;

use super::*;
use crate::testing::{agents, definition, fake, with_programs};

/// The options `args` are, each value taken from the next argument when it is not
/// written after an `=`.
fn options(args: &[&str]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        options.take(arg, || args.next().map(|arg| (*arg).to_owned()))?;
    }
    options.check()?;
    Ok(options)
}

fn refusal(result: Result<ChildSpec>) -> String {
    match result {
        Err(Error::Invalid(said)) => said,
        other => panic!("{other:?} is not a refusal"),
    }
}

#[test]
fn every_option_is_read_in_both_spellings() {
    let spaced = options(&[
        "--agent",
        "reviewer",
        "--name",
        "first look",
        "--model",
        "a/b",
        "--effort",
        "high",
        "--read-only",
        "--max-requests",
        "3",
        "--max-tokens",
        "900",
        "--max-cost",
        "0.5",
    ])
    .unwrap();
    let joined = options(&[
        "--agent=reviewer",
        "--name=first look",
        "--model=a/b",
        "--effort=high",
        "--read-only",
        "--max-requests=3",
        "--max-tokens=900",
        "--max-cost=0.5",
    ])
    .unwrap();
    assert_eq!(spaced, joined);
    assert_eq!(spaced.agent.as_deref(), Some("reviewer"));
    assert_eq!(spaced.name.as_deref(), Some("first look"));
    assert_eq!(spaced.model.as_deref(), Some("a/b"));
    assert_eq!(spaced.effort, Some(ReasoningEffort::parse("high").unwrap()));
    assert!(spaced.read_only && !spaced.worktree && !spaced.fork);
    assert_eq!(spaced.limits.requests, Some(3));
    assert_eq!(spaced.limits.tokens, Some(900));
    assert_eq!(spaced.limits.cost_micros, Some(500_000));
    assert!(options(&["--worktree"]).unwrap().worktree);
    assert!(options(&["--fork"]).unwrap().fork);
}

#[test]
fn an_option_that_cannot_be_read_says_which_and_why() {
    for (args, said) in [
        (vec!["--bogus"], "unknown option --bogus"),
        (vec!["--name"], "--name needs a value"),
        (vec!["--name="], "--name needs a value"),
        (
            vec!["--name", "a\nb"],
            "--name cannot contain control characters",
        ),
        (
            vec!["--agent=a", "--agent=b"],
            "--agent may be given only once",
        ),
        (vec!["--worktree=fix"], "--worktree takes no value"),
        (
            vec!["--effort", "very high"],
            "reasoning effort very high must be a single token without spaces",
        ),
        (
            vec!["--max-requests", "0"],
            "--max-requests is 0, which is not a whole number of at least 1",
        ),
        (
            vec!["--max-tokens=1k"],
            "--max-tokens is 1k, which is not a whole number of at least 1",
        ),
        (
            vec!["--max-cost=-1"],
            "--max-cost is -1, which is not an amount of US dollars above 0",
        ),
        (
            vec!["--max-cost=inf"],
            "--max-cost is inf, which is not an amount of US dollars above 0",
        ),
    ] {
        assert_eq!(options(&args).unwrap_err(), said, "{args:?}");
    }
}

#[test]
fn options_that_contradict_each_other_are_refused() {
    for with in ["--agent=a", "--model=a/b", "--effort=low"] {
        let said = options(&["--fork", with]).unwrap_err();
        assert!(said.starts_with("--fork keeps"), "{said}");
    }
    assert!(options(&["--fork", "--read-only", "--name=x"]).is_ok());
    assert_eq!(
        options(&["--worktree", "--read-only"]).unwrap_err(),
        "--worktree cannot be combined with --read-only"
    );
}

#[test]
fn an_agent_with_no_options_gets_the_settings_and_its_parents_commands() {
    let agents = agents(
        json!({"max_depth": 3, "max_running": 5, "limits": {"requests": 9}}),
        Vec::new(),
    );
    let spec = agents
        .spec(&fake(0), Options::default(), "look".to_owned())
        .unwrap();
    assert_eq!(spec.task, "look");
    assert_eq!(spec.max_depth, 3);
    assert_eq!(spec.max_running, Some(5));
    assert_eq!(spec.limits.requests, Some(9));
    assert_eq!(spec.commands, CommandFilter::All);
    assert_eq!(spec.label, None);
    assert_eq!(spec.definition, None);
    assert_eq!(spec.model, None);
    assert!(!spec.fork && spec.workspace == AgentWorkspace::Given && !spec.read_only);
    assert!(!spec.allow_unenforced_read_only);
}

#[test]
fn a_definition_sets_the_agent_up() {
    let mut reviewer = definition("reviewer");
    reviewer.model = Some("a/b".to_owned());
    reviewer.effort = Some(ReasoningEffort::parse("low").unwrap());
    reviewer.commands = Some(vec!["mcp-*".to_owned()]);
    reviewer.read_only = true;
    reviewer.skills = vec!["review".to_owned()];
    let agents = agents(json!({"allow_unenforced_read_only": true}), vec![reviewer]);
    let spec = agents
        .spec(
            &fake(0),
            options(&["--agent=reviewer"]).unwrap(),
            "look".to_owned(),
        )
        .unwrap();
    assert_eq!(spec.instructions.as_deref(), Some("Work as reviewer."));
    assert_eq!(spec.skills, ["review"]);
    assert_eq!(spec.model.as_deref(), Some("a/b"));
    assert_eq!(
        spec.effort.as_ref().map(ReasoningEffort::as_str),
        Some("low")
    );
    assert_eq!(
        spec.commands,
        CommandFilter::Globs(vec!["mcp-*".to_owned()])
    );
    assert!(spec.read_only && spec.allow_unenforced_read_only);
    let recorded = spec.definition.unwrap();
    assert_eq!(recorded.name, "reviewer");
    assert_eq!(recorded.sha256.as_str(), "abc");
}

#[test]
fn an_option_wins_over_the_definition_and_the_definition_over_the_settings() {
    let mut worker = definition("worker");
    worker.model = Some("a/b".to_owned());
    worker.effort = Some(ReasoningEffort::parse("low").unwrap());
    worker.limits.requests = Some(20);
    worker.limits.tokens = Some(200);
    let agents = agents(
        json!({"limits": {"requests": 30, "tokens": 300, "cost": 3}}),
        vec![worker],
    );
    let spec = agents
        .spec(
            &fake(0),
            options(&[
                "--agent=worker",
                "--model=c/d",
                "--effort=high",
                "--max-requests=10",
                "--worktree",
                "--name=mine",
            ])
            .unwrap(),
            "work".to_owned(),
        )
        .unwrap();
    assert_eq!(spec.model.as_deref(), Some("c/d"));
    assert_eq!(
        spec.effort.as_ref().map(ReasoningEffort::as_str),
        Some("high")
    );
    assert_eq!(spec.limits.requests, Some(10));
    assert_eq!(spec.limits.tokens, Some(200));
    assert_eq!(spec.limits.cost_micros, Some(3_000_000));
    assert_eq!(spec.workspace, AgentWorkspace::Own);
    assert_eq!(spec.label.as_deref(), Some("mine"));
}

#[test]
fn a_short_model_name_is_looked_up_and_never_guessed() {
    let mut helper = definition("helper");
    helper.model = Some("sonnet".to_owned());
    let known = agents(
        json!({"models": {"sonnet": "anthropic/claude-sonnet-5-6"}}),
        vec![helper.clone()],
    );
    assert_eq!(
        known.defined("helper", None).unwrap().model.as_deref(),
        Some("anthropic/claude-sonnet-5-6")
    );
    let unknown = agents(json!({}), vec![helper]);
    assert_eq!(
        refusal(unknown.defined("helper", None)),
        "the agent definition helper asks for the model sonnet, which has no provider; set \
         agents.models.sonnet to a provider/model"
    );
    // A model named by hand is asked, so what the definition says does not matter.
    let named = unknown.defined("helper", Some("a/b".to_owned())).unwrap();
    assert_eq!(named.model.as_deref(), Some("a/b"));
}

#[test]
fn a_file_that_is_no_definition_says_so_when_it_is_asked_for() {
    let mut some = agents(json!({}), vec![definition("one")]);
    some.catalog.ignored = vec![crate::catalog::Ignored {
        path: "/agents/typo.md".into(),
        problem: "read_only must be true or false".to_owned(),
        name: None,
    }];
    assert_eq!(
        refusal(some.defined("typo", None)),
        "/agents/typo.md is not an agent definition: read_only must be true or false"
    );
}

#[test]
fn an_unknown_definition_is_refused_with_the_ones_there_are() {
    let some = agents(json!({}), vec![definition("one"), definition("two")]);
    assert_eq!(
        refusal(some.defined("three", None)),
        "no agent definition is called three; there is one, two"
    );
    assert_eq!(
        refusal(agents(json!({}), Vec::new()).defined("three", None)),
        "no agent definition is called three, and there are no others"
    );
    // The model reads this too, and hears of a program only when the user names it.
    assert_eq!(
        refusal(with_programs(Some(ProgramPlace::Folder)).defined("three", None)),
        "no agent definition is called three; there is reviewer"
    );
}

#[test]
fn an_agent_at_the_depth_limit_is_not_offered_the_command() {
    let mut globbed = definition("globbed");
    globbed.commands = Some(vec!["*".to_owned()]);
    let agents = agents(json!({"max_depth": 2}), vec![globbed]);
    let commands = |depth: u8, args: &[&str]| {
        agents
            .spec(&fake(depth), options(args).unwrap(), "t".to_owned())
            .unwrap()
            .commands
    };
    assert!(commands(0, &[]).allows("agent"));
    assert!(commands(0, &["--agent=globbed"]).allows("agent"));
    for args in [&[][..], &["--agent=globbed"]] {
        let commands = commands(1, args);
        assert!(!commands.allows("agent"), "{args:?}");
        assert!(commands.allows("skill"), "{args:?}");
    }
    // Its prompt is a copy that lists the command, so it is refused when it calls.
    assert!(commands(1, &["--fork"]).allows("agent"));
}

#[test]
fn a_session_at_the_depth_limit_cannot_start_one() {
    let start = |settings, depth| {
        agents(settings, Vec::new()).spec(&fake(depth), Options::default(), "t".to_owned())
    };
    assert_eq!(
        refusal(start(json!({}), 2)),
        "this session is 2 below the top one and agents.max_depth is 2, so it cannot start an \
         agent"
    );
    assert!(refusal(start(json!({"max_depth": 0}), 0)).contains("agents.max_depth is 0"));
    // The deepest a session can be, where one more would not fit in the count.
    assert!(start(json!({"max_depth": 255}), 255).is_err());
    assert!(start(json!({"max_depth": 255}), 254).is_ok());
}

#[test]
fn a_read_only_agent_gets_no_worktree_however_each_was_asked_for() {
    let mut isolated = definition("isolated");
    isolated.worktree = true;
    let agents = agents(json!({}), vec![isolated]);
    let said = "a read-only agent cannot have a worktree";
    let both = options(&["--agent=isolated", "--read-only"]).unwrap();
    let both = agents.spec(&fake(0), both, "t".to_owned()).unwrap();
    assert!(both.check_agent().unwrap_err().to_string().contains(said));
}

#[test]
fn the_caution_starts_past_the_setting_and_counts_the_ones_still_queued() {
    let agents = agents(json!({}), Vec::new());
    assert_eq!(agents.caution(AgentLoad::new(4, 0)), None);
    assert_eq!(
        agents.caution(AgentLoad::new(4, 1)).as_deref(),
        Some("5 agents are running or queued; each adds its own context and cost")
    );
}

#[test]
fn a_program_is_started_as_itself_and_core_decides_on_the_options() {
    let agents = with_programs(None);
    let given = options(&["--agent", "codex", "--effort", "high", "--name", "look"]).unwrap();
    let spec = agents.spec(&fake(0), given, "go".to_owned()).unwrap();
    assert_eq!(spec.program, Some(AgentProgram::Codex));
    assert_eq!(spec.definition, None);
    assert_eq!(spec.label.as_deref(), Some("look"));
    assert!(spec.effort.is_some(), "it is refused there and not dropped");
    assert_eq!(spec.limits, SpendLimits::default());
}

#[test]
fn a_definition_of_the_same_name_stands_before_a_program() {
    let found = FoundPrograms::new(vec![FoundProgram::new(
        AgentProgram::Codex,
        Some("/bin/sh".into()),
        None,
    )]);
    let folder = tempfile::tempdir().unwrap();
    let load = |settings| {
        let host = servo_agent_plugin_sdk::HostContext::new()
            .with_servo_home(folder.path())
            .with_extension(found.clone());
        Agents::load(&crate::testing::config(settings, host)).unwrap()
    };
    assert!(load(json!({})).program("codex").is_some());
    assert!(
        load(json!({})).program("claude-code").is_none(),
        "it is not installed"
    );
    let host = servo_agent_plugin_sdk::HostContext::new()
        .with_servo_home(folder.path())
        .with_extension(found.clone());
    let config = crate::testing::config(json!({}), host);
    let listed = crate::writing::defined(&config, &[]).unwrap().programs;
    let [codex] = listed.as_slice() else {
        panic!("an app is not told of it: {listed:?}");
    };
    assert_eq!(codex.name, AgentProgram::Codex);
    assert_eq!(
        codex.description,
        "Your own Codex, with its own sign-in and plan"
    );
    let gone = load(json!({ "programs": { "codex": { "path": "/nowhere/codex" } } }));
    assert!(
        gone.program("codex").is_none(),
        "the one that was set is gone"
    );
    let off = load(json!({ "programs": { "codex": { "disabled": true } } }));
    assert!(off.program("codex").is_none());
    let why = refusal(off.defined("codex", None));
    assert!(why.contains("the user turned Codex off"), "{why}");

    std::fs::create_dir(folder.path().join("agents")).unwrap();
    let text = "---\nname: codex\ndescription: Mine.\n---\nHello.\n";
    std::fs::write(folder.path().join("agents/codex.md"), text).unwrap();
    let own = load(json!({}));
    assert!(own.program("codex").is_none());
    assert!(own.defined("codex", None).is_ok());
}

/// A step has a result of its own form, and `servo run --agent` a session.
#[test]
fn a_program_is_no_definition_for_a_run_or_a_step() {
    let why = refusal(with_programs(None).defined("codex", None));
    assert!(why.contains("another program"), "{why}");
    let step = StepAgent::new().with_definition(Some("claude-code".to_owned()));
    let why = refusal(with_programs(None).for_step(&step));
    assert!(why.contains("another program"), "{why}");
}

fn in_code(settings: serde_json::Value, defined: &[DescribedSubagent]) -> Agents {
    let config = crate::testing::config(settings, servo_agent_plugin_sdk::HostContext::new());
    Agents::defined_in_code(&config, defined).unwrap()
}

#[test]
fn an_agent_of_a_program_starts_as_it_is_defined_and_no_other_does() {
    let mut limits = SpendLimits::default();
    limits.requests = Some(5);
    let writer = DescribedSubagent::new("writer", "Writes.", "You write.")
        .with_model(Some("a/b".to_owned()))
        .with_commands(Some(vec!["read".to_owned()]))
        .with_limits(limits)
        .with_read_only(true);
    let reader = DescribedSubagent::new("reader", "Reads.", "You read.");
    let agents = in_code(json!({}), &[writer, reader]);
    let spec = |args: &[&str]| agents.spec(&fake(0), options(args).unwrap(), "go".to_owned());

    let started = spec(&[
        "--agent",
        "writer",
        "--max-requests",
        "9",
        "--max-tokens",
        "7",
    ])
    .unwrap();
    assert_eq!(started.system_prompt.as_deref(), Some("You write."));
    assert_eq!(started.instructions, None);
    assert_eq!(started.model.as_deref(), Some("a/b"));
    assert_eq!(started.limits.requests, Some(5), "it cannot be raised");
    assert_eq!(started.limits.tokens, Some(7));
    assert!(started.read_only);
    let CommandFilter::Globs(commands) = &started.commands else {
        panic!("{:?}", started.commands);
    };
    assert_eq!(commands, &["read", "!agent"], "it starts none itself");
    let lower = spec(&["--agent=writer", "--max-requests=2"]).unwrap();
    assert_eq!(lower.limits.requests, Some(2));

    for (args, why) in [
        (
            &["--name", "x"][..],
            "needs --agent with one of reader, writer",
        ),
        (&["--agent", "critic"], "there is reader, writer"),
        (&["--agent", "codex"], "there is reader, writer"),
        (&["--agent", "writer", "--model", "c/d"], "no --model here"),
        (
            &["--agent", "writer", "--effort", "high"],
            "no --effort here",
        ),
        (&["--agent", "writer", "--worktree"], "no --worktree here"),
        (&["--agent", "writer", "--read-only"], "no --read-only here"),
        (&["--fork"], "no --fork here"),
    ] {
        let said = refusal(spec(args));
        assert!(said.contains(why), "{args:?}: {said}");
    }
    let below = agents.spec(
        &fake(1),
        options(&["--agent=reader"]).unwrap(),
        "go".to_owned(),
    );
    assert!(refusal(below).contains("cannot start an agent"));
}

#[test]
fn agents_of_a_program_can_start_others_when_it_says_so() {
    let reader = DescribedSubagent::new("reader", "Reads.", "You read.");
    let agents = in_code(json!({"max_depth": 2}), &[reader]);
    let options = options(&["--agent=reader"]).unwrap();
    let spec = agents.spec(&fake(0), options, "go".to_owned()).unwrap();
    assert_eq!(spec.commands, CommandFilter::All);
}

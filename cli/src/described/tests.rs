use std::path::PathBuf;

use servo_agent_plugin_sdk::protocol::connection::ServerReached;
use servo_agent_plugin_sdk::protocol::rpc::{
    DescribedMemory, DescribedShell, DescribedSubagent, SecretKey,
};

use super::*;

fn agent() -> DescribedAgent {
    DescribedAgent::new("anthropic/some-model", "You help.").with_key(Some(SecretKey::new("key")))
}

fn why(agent: &DescribedAgent) -> String {
    let fail = check(agent).expect_err("it cannot be built");
    fail.message().to_owned()
}

/// What the config of `agent` says of `key`, the last word on it.
fn setting(agent: &DescribedAgent, key: &str) -> Option<Value> {
    let key: Vec<&str> = key.split('.').collect();
    let settings = settings(agent).expect("they can be read");
    let set = settings.into_iter().rev().find(|set| set.key == key);
    set.map(|set| set.value)
}

fn shell() -> DescribedShell {
    DescribedShell::new().with_unsandboxed(true)
}

#[test]
fn only_what_is_on_the_list_is_there() {
    let bare = Offered::of(&GivenAgent::new(agent()));
    assert!(!bare.has("skill") && !bare.has("agent") && !bare.has("wake") && !bare.has("mcp-x"));
    assert!(bare.has_sandbox());

    let web = DescribedWeb::new().with_search(Some(DescribedSearch::Exa {
        key: SecretKey::new("key"),
    }));
    let reached = ServerReached::Http {
        url: "https://a.example/".to_owned(),
        headers: Default::default(),
    };
    let full = agent()
        .with_commands(vec!["job".to_owned(), "skill".to_owned()])
        .with_shell(shell())
        .with_memory(Some(DescribedMemory::new(None)))
        .with_subagents(vec![DescribedSubagent::new(
            "reader",
            "Reads.",
            "You read.",
        )])
        .with_web(Some(web))
        .with_mcp_servers(vec![GivenServer::new("shop", reached)])
        .with_tools(vec![DescribedTool::new("find-order", "Find one.")]);
    assert!(check(&full).is_ok());
    let offered = Offered::of(&GivenAgent::new(full.clone()));
    for name in [
        "job",
        "skill",
        "wake",
        "memory",
        "agent",
        "fetch",
        "search",
        "mcp-shop",
        "find-order",
    ] {
        assert!(offered.has(name), "{name}");
    }
    assert!(!offered.has("read") && !offered.has("workflow"));
    assert!(!offered.has_sandbox());
    assert_eq!(
        secrets(&GivenAgent::new(full.clone())).as_deref(),
        Some("key")
    );

    let is_off = |agent: &DescribedAgent, id: &str| {
        setting(agent, &format!("{id}.disabled")) == Some(json!(true))
    };
    for id in ["agents", "jobs", "memory", "search", "mcp"] {
        assert!(is_off(&agent(), id) && !is_off(&full, id), "{id}");
    }
    for id in ["hooks", "reflection", "workflows", "github"] {
        assert!(is_off(&full, id), "{id}");
    }
}

#[test]
fn a_setting_of_the_program_changes_nothing_that_holds_the_agent() {
    let agent = agent().with_settings(
        serde_json::from_value(json!({
            "sandbox.mode": "none",
            "sandbox.network": {"mode": "open"},
            "hooks.disabled": false,
            "session.on_disconnect": "detach",
            "permissions.mode": "all",
        }))
        .expect("an object"),
    );
    assert_eq!(setting(&agent, "hooks.disabled"), Some(json!(true)));
    assert_eq!(
        setting(&agent, "session.on_disconnect"),
        Some(json!("stop"))
    );
    let network = setting(&agent, "sandbox.network").expect("it is set");
    assert_eq!(network["mode"], "off");
    // This one is the program's to say.
    assert_eq!(setting(&agent, "permissions.mode"), Some(json!("all")));
}

/// Where a sandbox holds the shell to a folder of the session, there is nothing to ask about.
#[test]
fn only_a_scratch_shell_runs_everything_at_once() {
    let mode = |shell: DescribedShell| {
        let agent = agent().with_shell(shell);
        setting(&agent, "permissions.mode").expect("it is set")
    };
    let scratch = DescribedShell::new();
    let workspace = scratch.clone().with_workspace(Some("/work".into()));
    assert_eq!(mode(scratch), "all");
    assert_eq!(mode(workspace), "manual");
    assert_eq!(mode(shell()), "manual");
    let told = json!({"permissions.mode": "manual"});
    let agent = agent()
        .with_shell(DescribedShell::new())
        .with_settings(serde_json::from_value(told).expect("an object"));
    assert_eq!(setting(&agent, "permissions.mode"), Some(json!("manual")));
}

#[test]
fn a_key_is_looked_up_where_no_process_has_it() {
    let agent = agent().with_key(Some(SecretKey::new("secret")));
    let named = setting(&agent, "providers.anthropic.api_key_env");
    assert_eq!(named, Some(json!(KEY)));
    assert!(!format!("{agent:?}").contains("secret"));
}

#[test]
fn what_cannot_be_built_says_why() {
    let tool = |name: &str| DescribedTool::new(name, "Mine.");
    let input = |schema: Value| {
        let schema = schema.as_object().expect("an object").clone();
        agent().with_tools(vec![tool("mine").with_input(schema)])
    };
    let below = |name: &str| DescribedSubagent::new(name, "Reads.", "You read.");
    for (agent, wanted) in [
        (DescribedAgent::new("", ""), "has no model"),
        (
            DescribedAgent::new("nobody/some-model", ""),
            "does not know the provider nobody",
        ),
        (
            agent().with_commands(vec!["workflow".to_owned()]),
            "cannot have the command workflow",
        ),
        (
            agent().with_commands(vec!["memory".to_owned()]),
            "cannot have the command memory",
        ),
        (agent().with_context_files(true), "without a workspace"),
        (
            agent().with_context_files(true).with_shell(shell()),
            "without a workspace",
        ),
        (
            agent().with_skills(vec![PathBuf::from("/missing")]),
            "no folder /missing",
        ),
        (
            agent().with_tools(vec![tool("Bad name")]),
            "cannot be named",
        ),
        (
            agent()
                .with_commands(vec!["skill".to_owned()])
                .with_tools(vec![tool("skill")]),
            "one of Servo's commands",
        ),
        (
            agent().with_tools(vec![tool("wake")]),
            "one of Servo's commands",
        ),
        (
            agent().with_shell(shell()).with_tools(vec![tool("time")]),
            "the shell of the agent has a time",
        ),
        (
            agent().with_tools(vec![tool("one"), tool("one")]),
            "two tools named one",
        ),
        (
            agent().with_tools(vec![DescribedTool::new("one", " ")]),
            "does not say",
        ),
        (
            agent().with_tools(vec![
                tool("one").with_subtools(vec![tool("two").with_subtools(vec![tool("three")])]),
            ]),
            "subtools of its own",
        ),
        (
            agent().with_tools((0..=TOOLS_MOST).map(|at| tool(&format!("t{at}"))).collect()),
            "more than 128 tools",
        ),
        (
            input(json!({"type": "string"})),
            "not the schema of an object",
        ),
        (
            input(json!({"type": "object", "properties": {"json": {}}})),
            "named json",
        ),
        (
            agent().with_subagents(vec![below("reader"), below("reader")]),
            "two agents named reader",
        ),
        (
            agent().with_subagents(vec![below("reader").with_model(Some("plain".to_owned()))]),
            "has no provider",
        ),
        (
            agent().with_subagents(vec![below("reader").with_model(Some("other/m".to_owned()))]),
            "runs on other",
        ),
    ] {
        let said = why(&agent);
        assert!(said.contains(wanted), "{said}");
    }
    let one = agent().with_subagents(vec![
        below("reader").with_model(Some("anthropic/m".to_owned())),
    ]);
    assert!(check(&one).is_ok());
    // A name of Servo's is free while the agent does not have that command.
    assert!(check(&agent().with_tools(vec![tool("memory")])).is_ok());
}

#[test]
fn what_only_an_agent_below_has_is_not_offered_above_it() {
    let only = |names: &[&str]| {
        let names = names.iter().map(|&name| name.to_owned()).collect();
        let tools = ["find-order", "hours"].map(|name| DescribedTool::new(name, "Mine."));
        let agent = agent().with_tools(tools.to_vec());
        agent.with_only_below(names)
    };
    let told = only(&["find-order"]);
    assert!(check(&told).is_ok());
    let offered = Offered::of(&GivenAgent::new(told));
    assert!(offered.has("hours") && !offered.has_below("hours"));
    assert!(!offered.has("find-order") && offered.has_below("find-order"));
    assert!(!offered.has_below("memory"));
    for name in ["memory", "mcp-shop"] {
        let refused = why(&only(&[name]));
        assert!(refused.contains("no command"), "{refused}");
    }
}

#[test]
fn a_provider_that_servo_knows_needs_nothing_said_of_it() {
    let has_preset = |agent: &DescribedAgent| {
        let settings = settings(agent).expect("they can be read");
        settings
            .iter()
            .any(|one| one.key == ["providers", "anthropic", "preset"])
    };
    assert!(has_preset(&agent()));
    let refused = why(&agent().with_key(None));
    assert!(refused.contains("no key for Anthropic"), "{refused}");
    let elsewhere = json!({"providers.anthropic.base_url": "http://127.0.0.1:1"});
    let elsewhere = elsewhere.as_object().expect("an object").clone();
    assert!(!has_preset(&agent().with_settings(elsewhere)));
}

/// Whoever writes in the workspace could have it lead anywhere, and the next session reads what
/// is there.
#[test]
fn a_folder_of_skills_is_not_reached_through_a_link_that_the_agent_can_change() {
    let place = tempfile::tempdir().expect("a folder");
    let at = |path: &str| place.path().join(path);
    for folder in ["work/own", "beside/skills"] {
        std::fs::create_dir_all(at(folder)).expect("made");
    }
    for (link, to) in [
        ("work/linked", "../beside/skills"),
        ("work/up", "../beside"),
        ("through", "work/linked"),
        ("outside", "beside/skills"),
    ] {
        std::os::unix::fs::symlink(to, at(link)).expect("a link");
    }
    let shell = DescribedShell::new().with_workspace(Some(at("work")));
    let of = |shell: &DescribedShell, folder: &str| shell::check_skills(shell, &[at(folder)]);
    for folder in ["work/linked", "work/up/skills", "through"] {
        let refused = of(&shell, folder).expect_err(folder);
        assert!(refused.message().contains("through a link"), "{folder}");
        assert!(of(&shell.clone().with_read_only(true), folder).is_ok());
    }
    for folder in ["work/own", "beside/skills", "outside"] {
        assert!(of(&shell, folder).is_ok(), "{folder}");
    }
}

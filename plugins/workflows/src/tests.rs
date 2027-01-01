use std::path::Path;

use futures::FutureExt as _;
use servo_agent_plugin_sdk::{HostContext, PromptEnv};

use super::*;
use crate::testing::write;

const TEXT: &str = "---\nname: NAME\ndescription: Do it\n---\n\n# Do\n\nDo it.\n";

fn workflow(shelf: &Path, name: &str) {
    let text = TEXT.replace("NAME", name);
    write(&shelf.join(name).join("WORKFLOW.md"), &text);
}

fn registered(at: &Path, trusted: bool) -> servo_agent_plugin_sdk::Contributions {
    let host = HostContext::new()
        .with_project(at.join("project"), trusted)
        .with_servo_home(at.join("home"));
    let config = PluginConfig::default().with_host(host);
    let mut registry = Registry::new(ID);
    let done = plugin().register(&mut registry, &config).now_or_never();
    done.expect("it waits on nothing").unwrap();
    registry.into_contributions()
}

#[test]
fn each_workflow_is_a_command_and_a_line_of_the_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project/.servo/workflows");
    let home = dir.path().join("home/workflows");
    workflow(&project, "review");
    workflow(&project, "steps");
    workflow(&home, "review");
    workflow(&home, "tidy");
    write(&home.join("odd/WORKFLOW.md"), "nothing");

    let there = registered(dir.path(), true);
    let names = |of: &servo_agent_plugin_sdk::Contributions| {
        let commands = of.slash_commands().iter();
        let names = commands.map(|command| command.item().name().to_owned());
        names.collect::<Vec<_>>()
    };
    assert_eq!(names(&there), ["review", "steps", "tidy", "workflows"]);
    let warnings: Vec<_> = there
        .warnings()
        .iter()
        .map(|it| &*it.warning.message)
        .collect();
    assert_eq!(
        warnings,
        [
            "these workflows do not work: odd",
            "your own workflows of these names give way to the project's: review",
        ]
    );
    let block = |env: &PromptEnv| {
        let prompt = there.prompts()[0].item().render(env);
        prompt.now_or_never().expect("it waits on nothing")
    };
    let env = PromptEnv::new("linux", "x86_64", "/work");
    let found = block(&env).expect("a block");
    let entries = found.entries.expect("a line for each");
    let named = entries
        .iter()
        .map(|it| (it.kind.as_str(), it.name.as_str()));
    let named: Vec<_> = named.collect();
    assert_eq!(
        named,
        [
            ("workflow", "review"),
            ("workflow", "steps"),
            ("workflow", "tidy")
        ]
    );
    let text = found.text;
    assert!(
        text.ends_with("- review: Do it\n- steps: Do it\n- tidy: Do it"),
        "{text}"
    );
    assert!(block(&env.clone().with_step(true)).is_none());
    assert!(block(&env.with_commands(vec!["agent".to_owned()])).is_none());

    // Nothing of a project that is not trusted is read.
    let there = registered(dir.path(), false);
    assert_eq!(names(&there), ["review", "tidy", "workflows"]);
    let warning = &there.warnings()[0].warning.message;
    assert!(
        warning.starts_with("2 workflow(s) of this project were not read"),
        "{warning}"
    );
}

#[test]
fn it_takes_no_settings() {
    let settings = serde_json::json!({ "limit": 3 });
    let config = PluginConfig::new(settings.as_object().cloned().unwrap());
    let mut registry = Registry::new(ID);
    let done = plugin().register(&mut registry, &config).now_or_never();
    assert!(done.expect("it waits on nothing").is_err());
    assert_eq!(plugin().manifest().id, "workflows");
    assert!(plugin().config_schema().is_some());
}

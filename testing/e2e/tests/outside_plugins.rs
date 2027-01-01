//! Plugins that are programs of their own, through the real binary and a real Node.

#![cfg(unix)]

use serde_json::json;
use servo_agent_e2e::common::agents::{
    Workspace, printed, runs, says, stderr, to, told, wait_until,
};
use servo_agent_e2e::common::mock::Mock;

const DEPLOYS: &str = r#"
import { defineTool, joinSession, PluginError } from "servo-agent-plugin-sdk";

interface Asked { service: string; replicas?: number }

const status = defineTool<Asked>("deploys", {
  about: "Show what runs where\nAsk it before a deployment.",
  input: {
    type: "object",
    properties: { service: { type: "string" }, replicas: { type: "integer" } },
    required: ["service"],
  },
  async run({ service, replicas = 1 }) {
    console.log("this is for nobody");
    if (service === "gone") throw new PluginError("there is no service gone");
    const count = ((await session.store.project.get<number>("count")) ?? 0) + 1;
    await session.store.project.set("count", count);
    const ran = await session.shell.run("pwd", { about: "see where it is" });
    return { service, replicas, count, ran: ran.exitCode };
  },
});

const session = await joinSession({
  about: "What is deployed",
  prompt: "Deployments of this company are on Fridays.",
  tools: [status],
  hooks: {
    toolBefore({ line }) {
      if (line.includes("rm -rf")) return { refuse: "nothing is removed here" };
      if (line === "echo old") return { line: "echo new" };
      if (line === "echo broken") throw new Error("no idea");
    },
    toolAfter({ text }) {
      if (text.includes("hunter2")) return { text: text.replaceAll("hunter2", "[hidden]") };
    },
  },
  commands: {
    deploy: {
      about: "Deploy a service",
      usage: "[service]",
      async run(args, { ui }) {
        const service = args || (await ui.pick("Which service?", ["api", "web"]));
        await session.status.set(`deploying ${service}`);
        await session.send(`Deploy ${service}.`, { cause: "/deploy" });
        return `Asked for **${service}**.`;
      },
    },
    crash: { about: "End the program", run: () => process.exit(3) },
  },
});
"#;

fn workspace() -> Workspace {
    let work = Workspace::new();
    work.configure(&json!({
        "sandbox": {"mode": "none"},
        "session": {"auto_title": false},
    }));
    work
}

/// The folder of a plugin that is `text`, outside the project.
fn plugin(work: &Workspace, name: &str, text: &str) -> String {
    let folder = work.home.join("plugins").join(name);
    std::fs::create_dir_all(&folder).expect("a folder for the plugin");
    std::fs::write(folder.join("plugin.ts"), text).expect("the plugin is written");
    folder.to_string_lossy().into_owned()
}

#[test]
fn tools_hooks_and_the_prompt_of_a_plugin_are_there_in_a_run() {
    let work = workspace();
    let folder = plugin(&work, "deploys", DEPLOYS);
    let mock = Mock::start(vec![
        // JavaScript takes the character in it for the end of a line.
        runs("deploys --service 'a\u{2028}pi' --replicas 3"),
        runs("deploys --service gone"),
        runs("deploys"),
        runs("rm -rf build"),
        runs("echo old"),
        runs("echo broken"),
        runs("echo hunter2"),
        runs("deploys --service web | grep count"),
        says("done"),
    ]);
    work.succeeds(&mock, &["run", "--plugin", &folder, "look"]);
    let asked = mock.requests();
    let prompt = told(&asked[0], "system").concat();
    assert!(prompt.contains("on Fridays"), "{prompt}");
    assert!(prompt.contains("Show what runs where"), "{prompt}");
    let told = told(&asked[8], "tool");
    assert!(told[0].contains("\"replicas\": 3"), "{told:#?}");
    assert!(told[0].contains("\"ran\": 0"), "{told:#?}");
    assert!(told[1].contains("there is no service gone"), "{told:#?}");
    assert!(told[2].contains("service"), "{told:#?}");
    assert!(told[3].contains("nothing is removed here"), "{told:#?}");
    assert!(told[4].contains("new"), "{told:#?}");
    assert!(!told[5].starts_with("broken"), "{told:#?}");
    assert!(told[6].contains("[hidden]"), "{told:#?}");
    assert!(told[7].contains("\"count\": 2"), "{told:#?}");
}

#[test]
fn a_slash_command_picks_shows_a_status_and_starts_a_turn() {
    let work = workspace();
    let folder = plugin(&work, "deploys", DEPLOYS);
    let mock = Mock::start(vec![says("deployed it")]);
    let mut terminal = work.terminal(&mock, &["--plugin", &folder]);
    terminal.enter("/deploy");
    terminal.wait_for("Which service?");
    terminal.press("\x1b[B");
    terminal.press("\r");
    terminal.wait_for("Asked for web.");
    terminal.wait_for("deployed it");
    terminal.wait_for("deploying web");
    let user = mock.requests()[0].to_string();
    assert!(user.contains("Deploy web."), "{user}");
}

#[test]
fn the_next_session_of_the_terminal_has_the_plugin_too() {
    let work = workspace();
    let folder = plugin(&work, "deploys", DEPLOYS);
    let mock = Mock::start(vec![
        says("the first"),
        runs("deploys --service api"),
        says("the second"),
    ]);
    let mut terminal = work.terminal(&mock, &["--plugin", &folder]);
    terminal.enter("hello");
    terminal.wait_for("the first");
    terminal.enter("/new");
    terminal.enter("go");
    terminal.wait_for("the second");
    let told = told(&mock.requests()[2], "tool").concat();
    assert!(told.contains("\"count\": 1"), "{told}");
}

/// It comes back by itself, unless what it is changed while the session went on.
#[test]
fn a_plugin_that_ends_is_started_again_when_it_is_the_same() {
    let work = workspace();
    let folder = plugin(&work, "deploys", DEPLOYS);
    let file = work.home.join("plugins/deploys/plugin.ts");
    let mock = Mock::start(vec![
        runs("deploys --service api"),
        says("it works"),
        runs("echo fine"),
        says("it is refused"),
    ]);
    let mut terminal = work.terminal(&mock, &["--plugin", &folder]);
    terminal.enter("/crash");
    terminal.wait_for("the plugin deploys ended");
    std::thread::sleep(std::time::Duration::from_secs(1));
    terminal.enter("go");
    terminal.wait_for("it works");
    let first = told(&mock.requests()[1], "tool").concat();
    assert!(first.contains("\"count\": 1"), "{first}");

    std::fs::write(&file, format!("{DEPLOYS}\n// changed")).expect("the plugin changes");
    terminal.enter("/crash");
    terminal.wait_for("Its files changed since");
    terminal.enter("again");
    terminal.wait_for("it is refused");
    let told = told(&mock.requests()[3], "tool");
    let last = told.last().expect("an answer");
    assert!(last.contains("the plugin deploys is not there"), "{last}");
}

#[test]
fn an_agent_of_the_session_shares_the_program() {
    let work = workspace();
    let text = r#"
import { appendFileSync } from "node:fs";
import { joinSession } from "servo-agent-plugin-sdk";
appendFileSync(new URL("starts", import.meta.url), "x");
await joinSession({ tools: [{ name: "whoami-here", about: "Say it", run: () => "the plugin" }] });
"#;
    let folder = plugin(&work, "one", text);
    let mock = Mock::start(vec![
        to("start one", runs("agent start 'ask it'")),
        to("ask it", runs("whoami-here")),
        to("ask it", says("the agent is done")),
        to("start one", says("waiting")),
        to("start one", says("all done")),
    ]);
    work.succeeds(&mock, &["run", "--plugin", &folder, "start one"]);
    assert!(printed(&mock, "ask it").contains("the plugin"));
    let starts = work.home.join("plugins/one/starts");
    assert_eq!(std::fs::read_to_string(starts).expect("it started"), "x");
}

#[test]
fn what_cannot_be_a_plugin_is_refused_with_its_reason() {
    let work = workspace();
    let mock = Mock::start(Vec::new());
    let refused = |folder: &str| {
        let output = work.servo(&mock, &["run", "--plugin", folder, "go"]);
        assert!(!output.status.success(), "{output:?}");
        stderr(&output)
    };
    let missing = refused("nowhere");
    assert!(missing.contains("cannot be loaded"), "{missing}");
    let taken = refused(&plugin(&work, "goals", DEPLOYS));
    assert!(taken.contains("a plugin named goals already"), "{taken}");
    let silent = refused(&plugin(&work, "silent", "console.error('not today');"));
    assert!(silent.contains("not today"), "{silent}");
}

/// Its program runs outside the sandbox, so a command can't have one started.
#[test]
fn a_command_of_the_model_cannot_add_a_plugin() {
    let work = workspace();
    let folder = plugin(&work, "deploys", DEPLOYS);
    let mock = Mock::start(vec![
        runs(&format!("servo run --plugin {folder} go")),
        says("no"),
    ]);
    work.succeeds(&mock, &["run", "go"]);
    wait_until("both requests came", || mock.received() == 2);
    let told = told(&mock.requests()[1], "tool").concat();
    assert!(told.contains("--plugin is not available"), "{told}");
}

/// Every example of the guide starts and adds what it says.
#[test]
fn the_examples_of_the_guide_start() {
    let guide = include_str!("../../../docs/content/latest/reference/harness-plugins.mdx");
    let examples: Vec<String> = guide
        .split("```ts\n")
        .skip(1)
        .map(|rest| rest.split("```").next().expect("its end").to_owned())
        .collect();
    assert!(examples.len() >= 3, "{examples:?}");
    let work = workspace();
    for (number, example) in examples.iter().enumerate() {
        let text = match example.contains("import ") {
            true => example.clone(),
            false => {
                format!("import {{ joinSession }} from \"servo-agent-plugin-sdk\";\n{example}")
            }
        };
        let folder = plugin(&work, &format!("example-{number}"), &text);
        let mock = Mock::start(vec![says("hello")]);
        work.succeeds(&mock, &["run", "--plugin", &folder, "hi"]);
    }
}

#[test]
fn an_installed_plugin_is_in_every_session_and_held_to_what_was_shown() {
    let work = workspace();
    let folder = plugin(&work, "deploys", DEPLOYS);
    let about = std::path::Path::new(&folder).join("package.json");
    let package = json!({
        "name": "deploys", "version": "1.0.0", "type": "module", "main": "plugin.ts",
        "servo": {"uses": ["turns", "shell"], "adds": {}},
    });
    std::fs::write(&about, package.to_string()).expect("the package is written");

    let mock = Mock::start(vec![says("without it")]);
    let wrong = work
        .run(&mock, &["plugin", "check", &folder])
        .output()
        .expect("servo starts");
    assert_eq!(wrong.status.code(), Some(1), "{}", stderr(&wrong));
    work.succeeds(&mock, &["plugin", "add", &folder, "--yes"]);
    // It adds more than its `package.json` said, so the session goes on without it.
    let without = work.succeeds(&mock, &["run", "look"]);
    assert!(stderr(&without).contains("deploys"), "{}", stderr(&without));
    let prompt = told(&mock.requests()[0], "system").concat();
    assert!(!prompt.contains("on Fridays"), "{prompt}");

    work.succeeds(&mock, &["plugin", "rm", "deploys", "--yes"]);
    work.succeeds(&mock, &["plugin", "check", &folder, "--write"]);
    work.succeeds(&mock, &["plugin", "check", &folder]);
    let shown = work.succeeds(&mock, &["plugin", "add", &folder, "--yes"]);
    let shown = format!("{}{}", printed(&shown), stderr(&shown));
    assert!(shown.contains("It runs as you"), "{shown}");
    let mock = Mock::start(vec![runs("deploys --service api"), says("done")]);
    work.succeeds(&mock, &["run", "look"]);
    let asked = mock.requests();
    let prompt = told(&asked[0], "system").concat();
    assert!(prompt.contains("on Fridays"), "{prompt}");
    let told = told(&asked[1], "tool");
    assert!(told[0].contains("\"ran\": 0"), "{told:#?}");
}

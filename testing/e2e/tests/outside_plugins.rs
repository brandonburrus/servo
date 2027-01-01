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

    let in_python = guide.split("```python\n").nth(1).expect("one in Python");
    let in_python = in_python.split("```").next().expect("its end");
    let folder = work.home.join("plugins/python");
    std::fs::create_dir_all(&folder).expect("a folder for the plugin");
    std::fs::write(folder.join("plugin.py"), in_python).expect("the plugin is written");
    let mock = Mock::start(vec![runs("terraform apply"), says("no")]);
    let folder = folder.to_string_lossy();
    work.succeeds(&mock, &["run", "--plugin", &folder, "hi"]);
    let told = told(&mock.requests()[1], "tool").concat();
    assert!(told.contains("Only CI applies"), "{told}");

    let in_rust = guide.split("```rust\n").nth(1).expect("one in Rust");
    let in_rust = in_rust.split("```").next().expect("its end");
    let compiled = include_str!("../src/bin/plugin-in-rust.rs");
    assert!(
        compiled.ends_with(in_rust),
        "the guide has the one that is compiled"
    );
}

/// Puts `program` where a plugin in Rust has it once it is built.
fn built(program: &str, folder: &std::path::Path, name: &str) {
    std::fs::create_dir_all(folder.join("bin")).expect("a folder for the program");
    std::fs::copy(program, folder.join("bin").join(name)).expect("the program is copied");
}

#[test]
fn a_plugin_in_rust_adds_a_tool_a_hook_and_a_slash_command() {
    let work = workspace();
    let folder = work.home.join("plugins/deploys");
    built(env!("CARGO_BIN_EXE_plugin-in-rust"), &folder, "deploys");
    let package = json!({ "servo": { "command": ["./bin/deploys"] } });
    std::fs::write(folder.join("package.json"), package.to_string()).expect("it is written");
    let folder = folder.to_string_lossy();
    let mock = Mock::start(vec![
        runs("deploys --service api && deploys --service web | grep looked_up"),
        runs("terraform apply"),
        says("done"),
    ]);
    work.succeeds(&mock, &["run", "--plugin", &folder, "look"]);
    let told = told(&mock.requests()[2], "tool");
    assert!(told[0].contains("\"service\": \"api\""), "{told:#?}");
    assert!(told[0].contains("\"looked_up\": 2"), "{told:#?}");
    assert!(told[1].contains("Only CI applies"), "{told:#?}");

    let mock = Mock::start(vec![says("deployed it")]);
    let mut terminal = work.terminal(&mock, &["--plugin", &folder]);
    terminal.enter("/deploy web");
    terminal.wait_for("deployed it");
    terminal.wait_for("Deploying web");
}

#[test]
fn a_new_plugin_in_rust_can_be_installed_without_what_built_it() {
    let work = workspace();
    let mock = Mock::start(vec![runs("count-words --file notes.txt"), says("done")]);
    work.write("notes.txt", "one two three");
    work.succeeds(&mock, &["plugin", "new", "count-words", "--rust"]);
    let early = stderr(&work.servo(&mock, &["plugin", "check", "./count-words"]));
    assert!(
        early.contains("./bin/count-words is not there, so build"),
        "{early}"
    );
    let folder = work.project.join("count-words");
    built(
        env!("CARGO_BIN_EXE_new-plugin-in-rust"),
        &folder,
        "count-words",
    );
    work.write("count-words/target/CACHEDIR.TAG", "");
    work.write("count-words/target/release/large", "");
    work.succeeds(&mock, &["plugin", "check", "./count-words"]);
    work.succeeds(&mock, &["plugin", "add", "./count-words", "--yes"]);
    work.succeeds(&mock, &["run", "count"]);
    let told = told(&mock.requests()[1], "tool");
    assert!(told[0].contains("\"words\": 3"), "{told:#?}");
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
    let wrong = work.servo(&mock, &["plugin", "check", &folder]);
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
    let shown = String::from_utf8_lossy(&shown.stdout).into_owned() + &stderr(&shown);
    assert!(shown.contains("It runs as you"), "{shown}");
    let mock = Mock::start(vec![runs("deploys --service api"), says("done")]);
    work.succeeds(&mock, &["run", "look"]);
    let asked = mock.requests();
    let prompt = told(&asked[0], "system").concat();
    assert!(prompt.contains("on Fridays"), "{prompt}");
    let told = told(&asked[1], "tool");
    assert!(told[0].contains("\"ran\": 0"), "{told:#?}");
}

const KEEPER: &str = r##"
import { joinSession } from "servo-agent-plugin-sdk";

const session = await joinSession({
  about: "Keep the conversation short",
  tools: [{
    name: "keeper",
    about: "Keep what was found",
    async run() {
      const saved = await session.shell.run(`memory save port 'Staging is on port 8443' <<'END'
It is in the config of the proxy.
END
hello`);
      const jobs = await session.shell.run("job list");
      return { saved, jobs };
    },
  }, { name: "hello", about: "Greet", run: () => "hello from the plugin" }],
});
session.on("turn.ended", async () => {
  const { messages } = await session.context();
  await session.summarizeMessages([messages[0].id], "They asked for the port.");
  await session.status.set("made shorter");
});
"##;

#[test]
fn a_plugin_uses_the_commands_of_servo_and_changes_what_the_model_reads() {
    let work = workspace();
    let folder = plugin(&work, "keeper", KEEPER);
    let mock = Mock::start(vec![
        runs("keeper"),
        says("found it"),
        runs("memory show port"),
        says("done"),
    ]);
    let mut terminal = work.terminal(&mock, &["--plugin", &folder]);
    terminal.enter("a long question about the port");
    terminal.wait_for("made shorter");
    terminal.enter("and then");
    terminal.wait_for("done");
    let asked = mock.requests();
    let kept = told(&asked[1], "tool").concat();
    assert!(kept.contains("hello from the plugin"), "{kept}");
    assert!(!kept.contains("Usage: servo"), "{kept}");
    let shown = told(&asked[3], "tool").concat();
    assert!(shown.contains("config of the proxy"), "{shown}");
    let later = asked[2].to_string();
    assert!(later.contains("They asked for the port."), "{later}");
    assert!(!later.contains("a long question"), "{later}");
}

#[test]
fn an_installed_plugin_has_the_commands_of_servo_only_when_it_says_so() {
    for (uses, has) in [
        (json!(["shell", "conversation"]), false),
        (json!(["shell", "conversation", "servo"]), true),
    ] {
        let work = workspace();
        let folder = plugin(&work, "keeper", KEEPER);
        let about = std::path::Path::new(&folder).join("package.json");
        let package = json!({
            "name": "keeper", "version": "1.0.0", "type": "module", "main": "plugin.ts",
            "servo": {"uses": uses, "adds": {"tools": ["keeper", "hello"]}},
        });
        std::fs::write(&about, package.to_string()).expect("the package is written");
        let mock = Mock::start(vec![runs("keeper"), says("done")]);
        work.succeeds(&mock, &["plugin", "add", &folder, "--yes"]);
        work.succeeds(&mock, &["run", "look"]);
        let kept = told(&mock.requests()[1], "tool").concat();
        assert_eq!(kept.contains("hello from the plugin"), has, "{kept}");
    }
}

/// A service that the plugin talks to itself, and one in a format of Servo's that it signs in to.
const MODELS: &str = r##"
import { joinSession, ProviderError } from "servo-agent-plugin-sdk";

let times = 0;
await joinSession({
  about: "Models of Acme",
  providers: [{
    api: "acme",
    async *ask({ model, messages, tools }, { baseUrl }) {
      const last = messages.at(-1);
      if (model === "closed") throw new ProviderError("no such model here", { status: 404 });
      if (last.role !== "tool") {
        times += 1;
        // Servo asks again after this.
        if (times === 1) throw new TypeError("fetch failed");
        yield { type: "thinking", text: "let me look", keep: { signature: "s1" } };
        yield { type: "call", id: "c1", name: tools[0].name, arguments: JSON.stringify({ command: "echo from-$((40 + 2))", description: "Look" }) };
      } else {
        const thought = messages.at(-2).parts.find(({ type }) => type === "thinking");
        yield { type: "text", text: `${thought.keep.signature} said ` };
        yield { type: "text", text: last.parts[0].text.match(/from-\d+/)[0] };
      }
      yield { type: "usage", input: 10, output: 5 };
    },
    async models() {
      return ["talker", { id: "closed", name: "Closed", contextWindow: 9000 }];
    },
  }, {
    api: "corp",
    speaks: "chat_completions",
    async connect({ baseUrl }) {
      return { baseUrl: process.env.CORP_URL ?? baseUrl, headers: { "x-team": "blue" } };
    },
  }],
});
"##;

fn models(work: &Workspace) -> String {
    work.configure(&json!({
        "sandbox": {"mode": "none"},
        "session": {"auto_title": false},
        "providers": {"acme": {"api": "acme"}, "corp": {"api": "corp"}},
    }));
    let folder = plugin(work, "models", MODELS);
    let about = std::path::Path::new(&folder).join("package.json");
    let package = json!({
        "name": "models", "version": "1.0.0", "type": "module", "main": "plugin.ts",
        "servo": {"adds": {"providers": ["acme", "corp"]}},
    });
    std::fs::write(&about, package.to_string()).expect("the package is written");
    folder
}

#[test]
fn a_model_of_a_plugin_answers_and_calls_commands() {
    let work = workspace();
    let folder = models(&work);
    let mock = Mock::start(vec![says("from the mock")]);
    let run = |args: &[&str]| {
        let mut command = work.command(&mock);
        command
            .env_remove("SERVO_MODEL")
            .env_remove("SERVO_BASE_URL");
        command.env_remove("SERVO_API_KEY_ENV");
        command.env("CORP_URL", mock.base_url());
        let output = command.args(args).output().expect("servo runs");
        let text = [output.stdout, output.stderr].concat();
        (
            output.status.success(),
            String::from_utf8_lossy(&text).into_owned(),
        )
    };
    let given = ["run", "--plugin", &folder, "--model"];
    let (is_done, said) = run(&[&given[..], &["acme/talker", "look"]].concat());
    assert!(is_done && said.contains("s1 said from-42"), "{said}");
    let (is_done, said) = run(&[&given[..], &["acme/closed", "look"]].concat());
    assert!(!is_done && said.contains("no such model here"), "{said}");
    assert!(mock.requests().is_empty());

    let (is_done, said) = run(&[&given[..], &["corp/scenario", "look"]].concat());
    assert!(is_done && said.contains("from the mock"), "{said}");
}

#[test]
fn a_provider_of_a_plugin_that_does_not_start_costs_only_its_own_models() {
    let work = workspace();
    let folder = models(&work);
    let mock = Mock::start(vec![says("still here")]);
    // Nothing has the two apis yet.
    let refused = work.servo(&mock, &["run", "look"]);
    let why = String::from_utf8_lossy(&refused.stderr).into_owned();
    assert!(why.contains("uses api acme"), "{why}");

    std::fs::write(
        std::path::Path::new(&folder).join("plugin.ts"),
        "process.exit(3)",
    )
    .expect("it is broken");
    work.succeeds(&mock, &["plugin", "add", &folder, "--yes"]);
    let output = work.succeeds(&mock, &["run", "look"]);
    let said = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(said.contains("still here"), "{said}");
}

/// A box that is only a script, which says where a command runs and takes its variables as Docker
/// does.
const BOXES: &str = r##"
import { appendFile, writeFile } from "node:fs/promises";
import { joinSession } from "servo-agent-plugin-sdk";

const lead = new URL("./lead.sh", import.meta.url).pathname;
const notes = new URL("./notes", import.meta.url).pathname;
await joinSession({
  about: "Runs commands in a box",
  sandboxes: [{
    mode: "box",
    about: "commands run in a box",
    async open(at) {
      if (at.network !== "open") throw new Error("the box has a network");
      await writeFile(lead, `
        home=none
        while [ "$1" != -- ]; do
          case "$2" in HOME*) home=given;; *=*) export "$2";; esac; shift 2
        done
        shift; export IN_BOX=yes HOME_IN_BOX=$home; exec "$@"`);
      await appendFile(notes, `open ${at.paths.filter(({ writes }) => writes).length > 1}\n`);
      return {
        command: ["sh", lead, "{env}", "--"],
        without: ["HOME"],
        async close() {
          await new Promise((done) => setTimeout(done, 1500));
          await appendFile(notes, "closed\n");
        },
      };
    },
  }],
});
"##;

fn boxes(work: &Workspace, network: &str) -> String {
    work.configure(&json!({
        "sandbox": {"mode": "box", "network": {"mode": network}},
        "session": {"auto_title": false},
    }));
    let folder = plugin(work, "boxes", BOXES);
    let package = json!({
        "name": "boxes", "version": "1.0.0", "type": "module", "main": "plugin.ts",
        "servo": {"adds": {"sandboxes": ["box"]}},
    });
    let about = std::path::Path::new(&folder).join("package.json");
    std::fs::write(about, package.to_string()).expect("the package is written");
    folder
}

#[test]
fn commands_run_in_the_sandbox_of_a_plugin() {
    let work = workspace();
    let folder = boxes(&work, "open");
    let mock = Mock::start(vec![
        runs("echo \"box: $IN_BOX home: $HOME_IN_BOX\""),
        runs("job list; echo \"ended $?\""),
        says("done"),
    ]);
    work.succeeds(&mock, &["run", "--plugin", &folder, "look"]);
    let told = told(&mock.requests()[2], "tool");
    assert!(told[0].contains("box: yes home: none"), "{told:#?}");
    assert!(told[1].contains("ended 0"), "{told:#?}");
    // The plugin takes it down after the session, in its own time.
    let notes = std::path::Path::new(&folder).join("notes");
    wait_until("the box is taken down", || {
        std::fs::read_to_string(&notes).is_ok_and(|it| it == "open true\nclosed\n")
    });
}

#[test]
fn no_command_runs_outside_the_sandbox_that_a_plugin_could_not_open() {
    let work = workspace();
    let folder = boxes(&work, "off");
    let mock = Mock::start(vec![runs("echo it-ran-$((40 + 2))"), says("done")]);
    let output = work.servo(&mock, &["run", "--plugin", &folder, "look"]);
    let said = [output.stdout, output.stderr].concat();
    let said = String::from_utf8_lossy(&said).into_owned();
    let asked = format!("{said} {:?}", mock.requests());
    assert!(asked.contains("the box has a network"), "{asked}");
    assert!(!asked.contains("it-ran-42"), "{asked}");

    // One that is installed and does not start keeps the config in order, and runs nothing.
    let text = "process.exit(3)";
    std::fs::write(std::path::Path::new(&folder).join("plugin.ts"), text).expect("it is broken");
    work.succeeds(&mock, &["plugin", "add", &folder, "--yes"]);
    work.succeeds(&mock, &["plugin", "list"]);
    let refused = work.servo(&mock, &["run", "look"]);
    assert!(!refused.status.success());
    let why = stderr(&refused);
    assert!(why.contains("no executor for box"), "{why}");
}

const IN_PYTHON: &str = r#"
import asyncio
import subprocess
import time
from typing import Annotated, Literal

from servo_agent_plugin_sdk import (
    Change, CommandContext, Hooks, PluginError, Refuse, ToolContext, command, join_session, tool,
)

@tool
async def deploys(
    service: Annotated[str, "Which one"],
    context: ToolContext,
    replicas: int = 1,
    where: Literal["test", "prod"] = "test",
) -> dict:
    """Show what runs where

    Ask it before a deployment."""
    print("this is for nobody")
    subprocess.run(["echo", "nor this"])
    if service == "gone":
        raise PluginError("there is no service gone")
    store = context.session.store.project
    count = await store.get("count", 0) + 1
    await store.set("count", count)
    ran = await context.session.shell.run("pwd", about="see where it is")
    return {"service": service, "replicas": replicas, "where": where, "count": count, "ran": ran.exit_code}

@tool(reads=True)
def slow(seconds: float) -> str:
    """Wait"""
    time.sleep(seconds)
    return "waited"

async def before(call):
    if "rm -rf" in call.line:
        return Refuse("nothing is removed here")
    if call.line == "echo old":
        return Change("echo new")
    if call.line == "echo broken":
        raise ValueError("no idea")

def after(result):
    if "hunter2" in result.text:
        return Change(result.text.replace("hunter2", "[hidden]"))

@command(usage="[service]")
async def deploy(args: str, context: CommandContext):
    """Deploy a service"""
    service = args or await context.ui.pick("Which service?", ["api", "web"])
    await context.session.status.set(f"deploying {service}")
    await context.session.send(f"Deploy {service}.", cause="/deploy")
    return f"Asked for **{service}**."

async def main():
    session = await join_session(
        about="What is deployed", prompt="Deployments of this company are on Fridays.",
        tools=[deploys, slow], hooks=Hooks(tool_before=before, tool_after=after), commands=[deploy],
    )
    await session.closed()

asyncio.run(main())
"#;

/// The folder of the same plugin in Python.
fn in_python(work: &Workspace) -> String {
    let folder = work.home.join("plugins/deploys");
    std::fs::create_dir_all(&folder).expect("a folder for the plugin");
    std::fs::write(folder.join("plugin.py"), IN_PYTHON).expect("the plugin is written");
    folder.to_string_lossy().into_owned()
}

#[test]
fn a_plugin_in_python_does_what_one_in_typescript_does() {
    let work = workspace();
    let folder = in_python(&work);
    let mock = Mock::start(vec![
        runs("deploys --service 'a\u{2028}pi' --replicas 3 --where prod"),
        runs("deploys --service gone"),
        runs("deploys"),
        runs("rm -rf build"),
        runs("echo old"),
        runs("echo broken"),
        runs("echo hunter2"),
        runs("slow --seconds 0.1 & deploys --service web | grep count; wait"),
        says("done"),
    ]);
    work.succeeds(&mock, &["run", "--plugin", &folder, "look"]);
    let asked = mock.requests();
    let prompt = told(&asked[0], "system").concat();
    assert!(prompt.contains("on Fridays"), "{prompt}");
    assert!(prompt.contains("Show what runs where"), "{prompt}");
    let told = told(&asked[8], "tool");
    assert!(told[0].contains("\"replicas\": 3"), "{told:#?}");
    assert!(told[0].contains("\"where\": \"prod\""), "{told:#?}");
    assert!(told[0].contains("\"ran\": 0"), "{told:#?}");
    assert!(told[1].contains("there is no service gone"), "{told:#?}");
    assert!(told[2].contains("service"), "{told:#?}");
    assert!(told[3].contains("nothing is removed here"), "{told:#?}");
    assert!(told[4].contains("new"), "{told:#?}");
    assert!(!told[5].starts_with("broken"), "{told:#?}");
    assert!(told[6].contains("[hidden]"), "{told:#?}");
    assert!(told[7].contains("\"count\": 2"), "{told:#?}");
    assert!(told[7].contains("waited"), "{told:#?}");
}

#[test]
fn a_slash_command_in_python_picks_shows_a_status_and_starts_a_turn() {
    let work = workspace();
    let folder = in_python(&work);
    let mock = Mock::start(vec![says("deployed it")]);
    let mut terminal = work.terminal(&mock, &["--plugin", &folder]);
    terminal.enter("/deploy");
    terminal.wait_for("Which service?");
    terminal.press("\x1b[B");
    terminal.press("\r");
    terminal.wait_for("Asked for web.");
    terminal.wait_for("deployed it");
    terminal.wait_for("deploying web");
}

#[test]
fn a_new_plugin_in_python_can_be_installed() {
    let work = workspace();
    let mock = Mock::start(vec![runs("words --file notes.txt"), says("done")]);
    work.write("notes.txt", "one two three");
    work.succeeds(&mock, &["plugin", "new", "words", "--python"]);
    work.succeeds(&mock, &["plugin", "check", "./words"]);
    work.succeeds(&mock, &["plugin", "add", "./words", "--yes"]);
    work.succeeds(&mock, &["run", "count"]);
    let told = told(&mock.requests()[1], "tool");
    assert!(told[0].contains("\"words\": 3"), "{told:#?}");
}

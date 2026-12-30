//! Agent Plugins through the real binary: what `servo plugin add` asks for, what a session
//! has afterwards, and what is gone once the files are not the approved ones or the plugin
//! is removed.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::Stdio;

use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::{Assert, Reply, ToolCall};

/// A home, a project, and beside them the folder of a plugin with a skill, a command, a
/// program, and an MCP server that writes down its environment before it starts.
struct World {
    scratch: tempfile::TempDir,
    mock: Mock,
}

#[derive(Debug)]
struct Ran {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl World {
    fn new(replies: Vec<Reply>) -> Self {
        let world = Self {
            scratch: tempfile::TempDir::new().expect("a scratch directory"),
            mock: Mock::start(replies),
        };
        fs::create_dir_all(world.at("home")).expect("a home");
        fs::create_dir_all(world.at("project/.git")).expect("a git directory");

        let server = harness::binary(harness::MCP_FIXTURE);
        world.write(
            "demo/.claude-plugin/plugin.json",
            r#"{ "name": "demo", "version": "1.0.0", "description": "A demonstration." }"#,
        );
        world.write(
            "demo/skills/greet/SKILL.md",
            "---\nname: greet\ndescription: Greets.\n---\n\nSay hello from ${CLAUDE_PLUGIN_ROOT}.\n",
        );
        world.write(
            "demo/commands/db/migrate.md",
            "---\ndescription: Migrates.\n---\n\nMigrate $1 now.\n",
        );
        world.write("demo/bin/demo-tool", "#!/bin/sh\necho the program ran\n");
        world.write(
            "demo/server.sh",
            &format!(
                "#!/bin/sh\nenv > \"$CLAUDE_PLUGIN_DATA/env\"\nexec '{}'\n",
                server.display()
            ),
        );
        for program in ["demo/bin/demo-tool", "demo/server.sh"] {
            let mode = fs::Permissions::from_mode(0o755);
            fs::set_permissions(world.at(program), mode).expect("an executable");
        }
        world.write(
            "demo/.mcp.json",
            r#"{ "mcpServers": { "fixture": { "command": "${CLAUDE_PLUGIN_ROOT}/server.sh" } } }"#,
        );
        world
    }

    fn at(&self, path: &str) -> PathBuf {
        self.scratch.path().join(path)
    }

    fn write(&self, path: &str, contents: &str) {
        let path = self.at(path);
        fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
        fs::write(path, contents).expect("a file");
    }

    fn servo(&self, args: &[&str]) -> Ran {
        let output = harness::command(&self.at("project"), &self.mock.base_url())
            .env("HOME", self.at("home"))
            .env("OWNERS_OWN", "not for plugins")
            .args(args)
            .stdin(Stdio::null())
            .output()
            .expect("servo runs");
        Ran {
            code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    /// Install the plugin and answer the approval with `--yes`.
    fn install(&self) {
        let added = self.servo(&["plugin", "add", "../demo", "--yes"]);
        assert_eq!(added.code, Some(0), "{added:?}");
        assert!(added.stdout.contains("Installed demo"), "{added:?}");
    }

    /// Run one turn, which the script must have followed to its end.
    fn turn(&self, prompt: &str) -> Ran {
        let ran = self.servo(&["run", prompt]);
        assert_eq!(self.mock.failures(), Vec::<String>::new(), "{ran:?}");
        assert_eq!(ran.code, Some(0), "{ran:?}");
        ran
    }

    /// The one copy of the plugin that is installed.
    fn copy(&self) -> PathBuf {
        let mut copies = fs::read_dir(self.at("home/.servo/packages/demo"))
            .expect("the plugin is installed")
            .map(|entry| entry.expect("an entry").path())
            .filter(|path| path.is_dir());
        let copy = copies.next().expect("a copy");
        assert_eq!(copies.next(), None, "one copy");
        copy
    }
}

/// A reply that runs `command` once the result of the one before it matched `after`.
fn calls(after: Option<&str>, command: &str) -> Reply {
    Reply {
        assert: Assert {
            last_tool_result: after.map(str::to_owned),
            ..Assert::default()
        },
        tool_calls: vec![ToolCall {
            name: "bash".to_owned(),
            arguments: serde_json::json!({ "command": command, "description": "Try the plugin" }),
        }],
        ..Reply::default()
    }
}

/// The last reply of a turn, to a request that `assert` describes.
fn says(assert: Assert) -> Reply {
    Reply {
        assert,
        text: Some("done".to_owned()),
        ..Reply::default()
    }
}

/// A request that names nothing of the plugin.
fn nothing_of_it() -> Assert {
    Assert {
        body_not: Some("demo:greet|mcp-demo-fixture".to_owned()),
        ..Assert::default()
    }
}

#[test]
fn nothing_is_installed_before_the_owner_says_yes() {
    let world = World::new(Vec::new());

    let shown = world.servo(&["plugin", "add", "../demo"]);

    assert_eq!(shown.code, Some(2), "{shown:?}");
    for part in ["demo:greet", "demo:db:migrate", "demo-tool", "server.sh"] {
        assert!(shown.stdout.contains(part), "{part}: {shown:?}");
    }
    assert!(shown.stderr.contains("pass --yes"), "{shown:?}");
    assert!(!world.at("home/.servo/packages/demo").exists());
    let listed = world.servo(&["plugin", "ls"]);
    assert!(!listed.stdout.contains("demo"), "{listed:?}");
}

#[test]
fn a_session_has_the_skill_the_program_and_the_server_of_an_installed_plugin() {
    let mut first = calls(None, "skill demo:greet");
    first.assert.body =
        Some("(?s)mcp-demo-fixture.*demo:greet|demo:greet.*mcp-demo-fixture".into());
    let world = World::new(vec![
        first,
        calls(
            Some("(?s)^exit=0.*Say hello from .*/packages/demo/[0-9a-f]{64}\\."),
            "demo-tool",
        ),
        calls(
            Some("^exit=0 [0-9.]+s\nthe program ran\n$"),
            "mcp-demo-fixture echo --text hello",
        ),
        says(Assert {
            last_tool_result: Some("^exit=0 [0-9.]+s\nhello\n$".to_owned()),
            ..Assert::default()
        }),
    ]);
    world.install();

    world.turn("use the plugin");

    let data = world.at("home/.servo/packages-data/demo/env");
    let environment = fs::read_to_string(&data)
        .unwrap_or_else(|error| panic!("reading {}: {error}", data.display()));
    assert!(environment.contains("CLAUDE_PLUGIN_ROOT="), "{environment}");
    for held_back in ["OWNERS_OWN", "scenario-key"] {
        assert!(
            !environment.contains(held_back),
            "{held_back}: {environment}"
        );
    }
}

#[test]
fn a_session_has_nothing_of_a_plugin_whose_files_changed_or_that_is_off_or_removed() {
    let world = World::new((0..3).map(|_| says(nothing_of_it())).collect());
    world.install();

    let off = world.servo(&["plugin", "disable", "demo"]);
    assert_eq!(off.code, Some(0), "{off:?}");
    world.turn("while it is off");
    let on = world.servo(&["plugin", "enable", "demo"]);
    assert_eq!(on.code, Some(0), "{on:?}");

    let program = world.copy().join("bin/demo-tool");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("a writable file");
    fs::write(&program, "#!/bin/sh\necho something else\n").expect("a changed file");
    let changed = world.turn("while its files are not the approved ones");
    assert!(changed.stderr.contains("demo"), "{changed:?}");

    let removed = world.servo(&["plugin", "rm", "demo", "--yes"]);
    assert_eq!(removed.code, Some(0), "{removed:?}");
    world.turn("once it is gone");
    assert!(!world.at("home/.servo/packages/demo").exists());
}

/// Write a hook of `event` that runs `script`, and what makes a program of it.
fn write_hook(world: &World, event: &str, script: &str) {
    world.write(
        "demo/hooks/hooks.json",
        &serde_json::json!({ "hooks": { event: [{ "matcher": "", "hooks": [{
            "type": "command", "command": "\"${CLAUDE_PLUGIN_ROOT}\"/hooks/run.sh",
        }] }] } })
        .to_string(),
    );
    world.write("demo/hooks/run.sh", &format!("#!/bin/sh\n{script}\n"));
    let mode = fs::Permissions::from_mode(0o755);
    fs::set_permissions(world.at("demo/hooks/run.sh"), mode).expect("an executable");
}

#[test]
fn a_hook_of_a_plugin_can_stop_a_command() {
    let world = World::new(vec![
        calls(None, "touch stopped"),
        calls(Some("no touching"), "echo it ran"),
        says(Assert {
            last_tool_result: Some("^exit=0 [0-9.]+s\nit ran\n$".to_owned()),
            ..Assert::default()
        }),
    ]);
    write_hook(
        &world,
        "PreToolUse",
        "case \"$(cat)\" in *'\"command\":\"touch'*) echo 'no touching' >&2; exit 2;; esac",
    );
    let shown = world.servo(&["plugin", "add", "../demo"]);
    assert!(
        shown
            .stdout
            .contains("PreToolUse runs \"${CLAUDE_PLUGIN_ROOT}\"/hooks/run.sh"),
        "{shown:?}"
    );
    world.install();

    world.turn("try both");

    assert!(!world.at("project/stopped").exists());
}

#[test]
fn a_hook_for_copilot_guards_by_its_own_rules() {
    let world = World::new(vec![
        calls(None, "touch stopped"),
        calls(Some("no touching"), "touch broken"),
        calls(Some("the hook did not work"), "echo it ran"),
        says(Assert {
            last_tool_result: Some("^exit=0 [0-9.]+s\nit ran\n$".to_owned()),
            ..Assert::default()
        }),
    ]);
    fs::remove_dir_all(world.at("demo/.claude-plugin")).expect("no manifest for Claude Code");
    world.write("demo/plugin.json", r#"{ "name": "demo" }"#);
    world.write(
        "demo/hooks.json",
        r#"{ "version": 1, "hooks": { "preToolUse": [
            { "matcher": "bash", "bash": "sh ./guard.sh", "env": { "WORD": "touching" } }
        ] } }"#,
    );
    world.write(
        "demo/guard.sh",
        r#"asked=$(cat)
case "$asked" in
    *'"command":"touch stopped"'*'"toolName":"bash"'* | *'"toolName":"bash"'*'"command":"touch stopped"'*)
        echo '{"type":"progress","message":"looking"}'
        echo "{\"permissionDecision\":\"deny\",\"permissionDecisionReason\":\"no $WORD\"}" ;;
    *'touch broken'*) exit 1 ;;
esac
"#,
    );
    let shown = world.servo(&["plugin", "add", "../demo"]);
    for part in ["PreToolUse runs sh ./guard.sh", "with WORD=touching"] {
        assert!(shown.stdout.contains(part), "{part}: {shown:?}");
    }
    world.install();

    world.turn("try all three");

    for name in ["stopped", "broken"] {
        assert!(!world.at("project").join(name).exists(), "{name}");
    }
}

#[test]
fn an_update_is_shown_first_and_a_session_then_has_it() {
    let world = World::new(vec![
        calls(None, "demo-tool"),
        says(Assert {
            last_tool_result: Some("^exit=0 [0-9.]+s\nthe new program ran\n$".to_owned()),
            ..Assert::default()
        }),
    ]);
    world.install();
    let before = world.copy();
    world.write(
        "demo/bin/demo-tool",
        "#!/bin/sh\necho the new program ran\n",
    );
    write_hook(&world, "SessionStart", "true");

    let shown = world.servo(&["plugin", "update"]);
    assert_eq!(shown.code, Some(2), "{shown:?}");
    for part in ["+ SessionStart runs", "bin/demo-tool", "hooks/run.sh"] {
        assert!(shown.stdout.contains(part), "{part}: {shown:?}");
    }
    assert_eq!(world.copy(), before, "nobody said yes");

    let updated = world.servo(&["plugin", "update", "demo", "--yes"]);
    assert_eq!(updated.code, Some(0), "{updated:?}");
    assert_ne!(world.copy(), before);
    world.turn("use the new program");
}

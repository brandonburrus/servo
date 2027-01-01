use std::fs;

use serde_json::json;
use servo_agent_plugin_sdk::packages::{PackageDialect, PackageEvent, PackageTransport};
use tempfile::TempDir;

use super::super::testing::write;
use super::super::{Candidate, Found, PackageOverride, Source, find};
use super::*;

struct World {
    dir: TempDir,
    config: PackagesConfig,
}

impl World {
    fn new(files: &[(&str, &str)]) -> Self {
        let world = Self {
            dir: tempfile::tempdir().unwrap(),
            config: PackagesConfig::default(),
        };
        write(&world.dir.path().join("demo"), files);
        world.candidate().install().unwrap();
        world
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn candidate(&self) -> Candidate {
        let source = Source::Folder(self.dir.path().join("demo"));
        match find(&self.home(), &source, None).unwrap() {
            Found::Package(candidate) => *candidate,
            Found::List(_) => panic!("a list"),
        }
    }

    fn load(&self) -> Packages {
        load(&self.home(), &self.config, Path::new("/project"))
    }

    fn state(&self) -> State {
        states(&self.home(), &self.config).unwrap().remove(0).state
    }

    fn copy(&self) -> PathBuf {
        let installed = record::installed(&self.home()).unwrap().remove(0);
        Places::new(&self.home()).copy(&installed.name, &installed.digest)
    }

    fn grant(&mut self, grants: &[(&str, Grant)]) {
        let env = grants
            .iter()
            .map(|(name, grant)| ((*name).to_owned(), grant.clone()));
        let given = PackageOverride {
            disabled: false,
            env: env.collect(),
            ..PackageOverride::default()
        };
        self.config.overrides.insert("demo".to_owned(), given);
    }
}

#[test]
fn nothing_is_read_where_nothing_was_installed() {
    let dir = tempfile::tempdir().unwrap();
    let packages = load(dir.path(), &PackagesConfig::default(), Path::new("/"));
    assert_eq!(packages, Packages::default());
    assert!(
        fs::read_dir(dir.path()).unwrap().next().is_none(),
        "and nothing was made"
    );
}

#[test]
fn a_package_whose_files_changed_is_off() {
    let world = World::new(&[("skills/a/SKILL.md", "a"), ("lib/x.js", "1")]);
    assert_eq!(world.state(), State::On);
    write(&world.copy(), &[("node_modules/left/behind.js", "")]);
    assert_eq!(
        world.load().list.len(),
        1,
        "what programs leave behind does not count"
    );

    write(&world.copy(), &[("lib/x.js", "2")]);
    let packages = world.load();
    assert!(packages.list.is_empty());
    let warning = &packages.warnings[0];
    assert!(
        warning.problem.contains("not the ones you approved"),
        "{warning:?}"
    );
    assert!(warning.hint.contains("servo plugin rm demo"), "{warning:?}");
    assert_eq!(world.state(), State::Changed);

    fs::remove_dir_all(world.copy()).unwrap();
    assert!(world.load().warnings[0].problem.contains("files are gone"));
}

#[test]
fn only_a_copy_that_was_loaded_is_in_use() {
    let world = World::new(&[("skills/a/SKILL.md", "a")]);
    assert_eq!(world.state(), State::On);
    let copy = world.copy();
    super::super::remove(&world.home(), "demo", false).unwrap();
    assert!(!copy.exists(), "a list of them holds none");

    // The approved files can be put back in place of those that changed.
    world.candidate().install().unwrap();
    write(&copy, &[("skills/a/SKILL.md", "b")]);
    assert!(world.load().list.is_empty());
    super::super::remove(&world.home(), "demo", false).unwrap();
    assert!(!copy.exists(), "nor does a copy that was refused");
    world.candidate().install().unwrap();
    assert_eq!(world.load().list.len(), 1);
    super::super::remove(&world.home(), "demo", false).unwrap();
    assert!(copy.exists());
}

#[test]
fn a_package_that_is_turned_off_loads_nothing() {
    let mut world = World::new(&[("skills/a/SKILL.md", "a")]);
    let off = PackageOverride {
        disabled: true,
        ..PackageOverride::default()
    };
    world.config.overrides.insert("demo".to_owned(), off);
    assert_eq!(world.load(), Packages::default());
    assert_eq!(world.state(), State::Off);
}

#[test]
fn a_part_that_was_never_shown_stays_off() {
    let world = World::new(&[
        ("skills/a/SKILL.md", "a"),
        (".mcp.json", r#"{"s":{"command":"x"}}"#),
    ]);
    // As a Servo that did not know MCP servers would have recorded it.
    let path = world.home().join("packages/packages.json");
    let mut record: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let approved = record["packages"][0]["approved"].as_array_mut().unwrap();
    approved.retain(|part| part["kind"] != "mcp");
    fs::write(&path, record.to_string()).unwrap();

    let packages = world.load();
    assert_eq!(packages.list[0].skills.len(), 1);
    assert!(packages.list[0].servers.is_empty());
    assert!(packages.warnings[0].problem.contains("never shown"));
    assert_eq!(world.state(), State::PartlyApproved(1));
}

/// The server `name` as it would start, or why it does not.
fn server(world: &World, name: &str) -> Result<PackageTransport, PackageWarning> {
    let packages = world.load();
    let mut servers = packages.list[0].servers.iter();
    let server = servers.find(|server| server.name == name).unwrap();
    server.transport.clone()
}

#[test]
fn a_program_gets_its_folders_and_what_was_granted() {
    let servers = json!({ "s": {
        "command": "./bin/${KIND}",
        "args": ["${CLAUDE_PLUGIN_ROOT}/x", "a${KEY}b", "${MODE:-fast}", "$HOME ${not a name}"],
        "env": {
            "PORT": "9",
            "PLUGIN_ROOT": "/elsewhere",
            "WHERE": "${CLAUDE_PROJECT_DIR}",
        },
        "cwd": "${CLAUDE_PLUGIN_DATA}",
    } });
    let mut world = World::new(&[(".mcp.json", &servers.to_string())]);
    world.config = PackagesConfig::default();
    let error = server(&world, "s").unwrap_err();
    assert!(
        error.problem.contains("needs the variable KIND"),
        "{error:?}"
    );
    assert!(error.hint.contains("overrides.demo.env.KIND"), "{error:?}");

    world.grant(&[
        ("KIND", Grant::Value("run".to_owned())),
        ("KEY", Grant::Secret("pat".to_owned())),
        ("PORT", Grant::Value("1".to_owned())),
        ("HERE", Grant::Env("THERE".to_owned())),
    ]);
    let PackageTransport::Stdio {
        program,
        args,
        env,
        cwd,
    } = server(&world, "s").unwrap()
    else {
        panic!("it is a program");
    };
    let root = world.copy();
    let data = world.home().join("packages-data/demo");
    assert_eq!(
        program.to_string(),
        root.join("bin/run").display().to_string()
    );
    let args: Vec<String> = args.iter().map(ToString::to_string).collect();
    let first = root.join("x").display().to_string();
    assert_eq!(
        args,
        [&*first, "a(secret pat)b", "fast", "$HOME ${not a name}"]
    );
    assert_eq!(cwd, data);
    let env: BTreeMap<String, String> = env
        .into_iter()
        .map(|(name, value)| (name, value.to_string()))
        .collect();
    assert_eq!(env["PORT"], "1", "what the owner gives counts");
    assert_eq!(env["WHERE"], "/project");
    assert_eq!(env["HERE"], "${THERE}");
    assert_eq!(env["KEY"], "(secret pat)");
    assert_eq!(env["PLUGIN_ROOT"], env["CLAUDE_PLUGIN_ROOT"]);
    assert_eq!(env["CLAUDE_PLUGIN_DATA"], data.display().to_string());
    assert!(data.is_dir());
}

#[test]
fn an_address_is_checked_once_it_is_filled_in() {
    let servers = json!({ "s": {
        "type": "http", "url": "${URL}/mcp", "headers": { "Authorization": "Bearer ${KEY}" },
    } });
    let mut world = World::new(&[(".mcp.json", &servers.to_string())]);
    let key = ("KEY", Grant::Secret("pat".to_owned()));
    world.grant(&[
        ("URL", Grant::Value("http://x.org".to_owned())),
        key.clone(),
    ]);
    assert!(
        server(&world, "s")
            .unwrap_err()
            .problem
            .contains("not https")
    );
    world.grant(&[("URL", Grant::Value("https://x.org".to_owned())), key]);
    let PackageTransport::Http { url, headers, sse } = server(&world, "s").unwrap() else {
        panic!("it is an address");
    };
    assert_eq!(
        (url.to_string().as_str(), sse),
        ("https://x.org/mcp", false)
    );
    assert_eq!(headers[0].1.to_string(), "Bearer (secret pat)");
}

#[test]
fn the_standard_fills_in_its_two_folders_and_nothing_else() {
    let schema = |file: &str| format!("https://agent-plugins.org/schemas/1.1.0/{file}.schema.json");
    let manifest = json!({ "$schema": schema("plugin"), "name": "demo" }).to_string();
    let servers = json!({ "$schema": schema("mcp"), "mcpServers": {
        "s": { "type": "stdio", "command": "node", "args": ["${PLUGIN_ROOT}/a", "${TOKEN}"], "cwd": "./sub" },
        "h": { "type": "sse", "url": "https://x.org/${PLUGIN_ROOT}" },
    } });
    let world = World::new(&[
        ("plugin.json", &manifest),
        ("mcp.json", &servers.to_string()),
    ]);
    let PackageTransport::Stdio {
        program,
        args,
        env,
        cwd,
    } = server(&world, "s").unwrap()
    else {
        panic!("it is a program");
    };
    assert_eq!(program.to_string(), "node");
    assert_eq!(
        args[0].to_string(),
        world.copy().join("a").display().to_string()
    );
    assert_eq!(args[1].to_string(), "${TOKEN}");
    assert_eq!(cwd, world.copy().join("sub"));
    assert!(!env.iter().any(|(name, _)| name.starts_with("CLAUDE")));
    let PackageTransport::Http { url, .. } = server(&world, "h").unwrap() else {
        panic!("it is an address");
    };
    assert_eq!(url.to_string(), "https://x.org/${PLUGIN_ROOT}");
}

#[test]
fn every_part_is_handed_on_with_its_place() {
    let world = World::new(&[
        ("SKILL.md", "root"),
        ("agents/a.md", "---\ndescription: d\n---\n"),
        ("commands/c.md", "---\ndescription: does c\n---\nC"),
        (".claude-plugin/plugin.json", r#"{"name":"demo"}"#),
        ("bin/tool*", ""),
        (
            ".mcp.json",
            r#"{"s":{"command":"x","args":["${A}","${B:-}"]}}"#,
        ),
    ]);
    let packages = world.load();
    let package = &packages.list[0];
    let root = world.copy();
    assert_eq!(package.root, root);
    assert_eq!(package.skills[0].dir, root);
    assert_eq!(package.agents[0].file, root.join("agents/a.md"));
    assert_eq!(package.commands[0].description.as_deref(), Some("does c"));
    assert_eq!(
        package.commands[0].text,
        PackageText::File(root.join("commands/c.md"))
    );
    assert_eq!(package.programs, Some(root.join("bin")));
    let contents = world.candidate();
    let missing = missing_variables(contents.contents(), &world.config);
    assert_eq!(missing, ["A".to_owned()].into());
}

#[test]
fn a_hook_gets_its_folders_and_what_was_granted() {
    let hooks = json!({ "Stop": [{ "hooks": [
        { "type": "command", "command": "\"${CLAUDE_PLUGIN_ROOT}\"/a \"${CLAUDE_PROJECT_DIR}\" ${KEY}" },
        { "type": "command", "command": "${CLAUDE_PLUGIN_ROOT}/b", "args": ["${CLAUDE_PROJECT_DIR}", "${KEY}"], "timeout": 5 },
    ] }] });
    let mut world = World::new(&[("hooks/hooks.json", &hooks.to_string())]);
    world.grant(&[("KEY", Grant::Secret("pat".to_owned()))]);
    let packages = world.load();
    let hooks = &packages.list[0].hooks;
    let root = world.copy().display().to_string();
    assert_eq!(
        hooks[0].program,
        PackageProgram::Shell(format!("\"{root}\"/a \"${{CLAUDE_PROJECT_DIR}}\" ${{KEY}}")),
        "the shell reads what anybody could have named"
    );
    assert_eq!(
        hooks[1].program,
        PackageProgram::Direct {
            program: format!("{root}/b"),
            args: vec!["/project".to_owned(), "${KEY}".to_owned()],
        }
    );
    assert_eq!(hooks[1].timeout, Duration::from_secs(5));
    assert_eq!(hooks[0].event, PackageEvent::Stop);
    assert_eq!(hooks[0].dialect, PackageDialect::Claude);
    let env: BTreeMap<&str, String> = (hooks[0].env.iter())
        .map(|(name, value)| (name.as_str(), value.to_string()))
        .collect();
    assert_eq!(env["CLAUDE_PLUGIN_ROOT"], root);
    assert_eq!(env["CLAUDE_PROJECT_DIR"], "/project");
    assert_eq!(env["KEY"], "(secret pat)");
}

#[test]
fn a_hook_that_was_never_shown_stays_off() {
    let hook = |command: &str| {
        json!({ "Stop": [{ "hooks": [{ "type": "command", "command": command }] }] }).to_string()
    };
    let world = World::new(&[("hooks/hooks.json", &hook("a"))]);
    assert_eq!(world.load().list[0].hooks.len(), 1);
    let before = world.candidate();
    write(
        &world.dir.path().join("demo"),
        &[("hooks/hooks.json", &hook("b"))],
    );
    let after = world.candidate();
    assert_ne!(
        before.contents().approvable(),
        after.contents().approvable(),
        "another command is another hook to approve"
    );
}

#[test]
fn the_standard_runs_a_hook_from_the_package() {
    let schema = |file: &str| format!("https://agent-plugins.org/schemas/1.1.0/{file}.schema.json");
    let manifest = json!({ "$schema": schema("plugin"), "name": "demo" }).to_string();
    let hooks = json!({ "$schema": schema("hooks"), "hooks": {
        "SessionStart": [{ "command": "./run", "args": ["${PLUGIN_DATA}", "${CLAUDE_PLUGIN_ROOT}"] }],
    } });
    let world = World::new(&[
        ("plugin.json", &manifest),
        ("hooks.json", &hooks.to_string()),
        ("run*", "#!/bin/sh"),
    ]);
    let packages = world.load();
    let hook = &packages.list[0].hooks[0];
    let data = world.home().join("packages-data/demo");
    assert_eq!(
        hook.program,
        PackageProgram::Direct {
            program: world.copy().join("run").display().to_string(),
            args: vec![
                data.display().to_string(),
                "${CLAUDE_PLUGIN_ROOT}".to_owned()
            ],
        }
    );
    assert_eq!(hook.dialect, PackageDialect::Standard);
    assert_eq!(hook.starts, ["startup"]);
}

#[test]
fn a_hook_for_copilot_runs_in_the_package_with_what_it_sets() {
    let hooks = json!({ "version": 1, "hooks": { "preToolUse": [
        { "bash": "x \"${COPILOT_PLUGIN_ROOT}\" $A", "env": { "A": "${PLUGIN_ROOT}/a", "KEY": "own" } },
        { "exec": "./run", "args": ["${PLUGIN_DATA}"], "cwd": "sub" },
        { "exec": "node", "args": ["guard.mjs"] },
    ] } });
    let schema = "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json";
    let of_the_standard = json!({ "$schema": schema, "name": "demo" }).to_string();
    for (manifest, place) in [
        (r#"{"name":"demo"}"#, "hooks.json"),
        (&of_the_standard, "com.github.copilot/hooks/hooks.json"),
    ] {
        let mut world = World::new(&[
            ("plugin.json", manifest),
            (place, &hooks.to_string()),
            ("sub/run*", "#!/bin/sh"),
        ]);
        world.grant(&[("KEY", Grant::Secret("pat".to_owned()))]);
        let packages = world.load();
        let hooks = &packages.list[0].hooks;
        let root = world.copy();
        let shown = root.display();
        assert_eq!(
            hooks[0].program,
            PackageProgram::Shell(format!("x \"{shown}\" $A"))
        );
        let env: BTreeMap<&str, String> = (hooks[0].env.iter())
            .map(|(name, value)| (name.as_str(), value.to_string()))
            .collect();
        assert_eq!(env["A"], format!("{shown}/a"));
        assert_eq!(env["COPILOT_PLUGIN_ROOT"], shown.to_string());
        assert_eq!(env["KEY"], "(secret pat)", "what the owner gives counts");
        assert_eq!(hooks[0].folder.as_ref(), Some(&root));
        let data = world.home().join("packages-data/demo");
        assert_eq!(
            hooks[1].program,
            PackageProgram::Direct {
                program: root.join("sub").join("./run").display().to_string(),
                args: vec![data.display().to_string()],
            }
        );
        assert_eq!(hooks[1].folder, Some(root.join("sub")));
        let PackageProgram::Direct { program, .. } = &hooks[2].program else {
            panic!("it runs directly");
        };
        assert_eq!(program, "node", "a name to find on PATH");
    }
}

#[test]
fn a_program_starts_only_in_the_plugin_or_its_data() {
    for (cwd, starts) in [
        ("sub", true),
        ("${CLAUDE_PLUGIN_ROOT}/sub", true),
        ("${CLAUDE_PLUGIN_DATA}/sub", true),
        ("${CLAUDE_PROJECT_DIR}", false),
        ("..", false),
        ("${CLAUDE_PLUGIN_ROOT}/../other", false),
        ("/", false),
    ] {
        let servers = json!({ "s": { "command": "run", "cwd": cwd } });
        let world = World::new(&[(".mcp.json", &servers.to_string())]);
        let server = server(&world, "s");
        assert_eq!(server.is_ok(), starts, "{cwd}: {server:?}");
    }
}

#[test]
fn a_package_for_copilot_finds_its_folders_by_each_name() {
    let servers = json!({ "s": {
        "command": "${COPILOT_PLUGIN_ROOT}/run",
        "args": ["${PLUGIN_ROOT}", "${CLAUDE_PLUGIN_DATA}", "${COPILOT_PLUGIN_DATA}"],
    } });
    let world = World::new(&[
        (".github/plugin/plugin.json", r#"{"name":"demo"}"#),
        (".mcp.json", &servers.to_string()),
        (
            "agents/a.agent.md",
            "---\ndescription: d\nmodel: GPT-5\n---\nx",
        ),
    ]);
    assert!(world.load().list[0].agents[0].for_copilot);
    let Ok(PackageTransport::Stdio {
        program, args, env, ..
    }) = server(&world, "s")
    else {
        panic!("it starts");
    };
    let root = world.copy().display().to_string();
    let data = world
        .home()
        .join("packages-data/demo")
        .display()
        .to_string();
    assert_eq!(program.to_string(), format!("{root}/run"));
    let args: Vec<String> = args.iter().map(ToString::to_string).collect();
    assert_eq!(args, [root, data.clone(), data]);
    for name in ["PLUGIN_ROOT", "CLAUDE_PLUGIN_ROOT", "COPILOT_PLUGIN_DATA"] {
        assert!(env.iter().any(|(it, _)| it == name), "{name}");
    }
}

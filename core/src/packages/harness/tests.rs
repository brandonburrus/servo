use std::path::PathBuf;

use servo_agent_plugin_sdk::packages::{PackagePiece, PackageValue};
use tempfile::TempDir;

use super::super::testing::write;
use super::super::{
    Candidate, Found, Grant, LoadedHarness, PackageOverride, PackagesConfig, Source, find,
    harnesses, load, missing_variables,
};
use super::*;

const DEPLOYS: &str = r#"{
    "name": "@acme/deploys", "version": "1.2.0", "description": "What runs where.",
    "servo": {
        "env": ["DEPLOYS_TOKEN"],
        "adds": {"tools": ["deploys"], "hooks": ["tool_before"], "prompt": "Ask deploys."},
        "uses": ["turns"]
    }
}"#;

struct World(TempDir);

impl World {
    fn new(files: &[(&str, &str)]) -> Self {
        let world = Self(tempfile::tempdir().unwrap());
        write(&world.folder(), files);
        world
    }

    fn folder(&self) -> PathBuf {
        self.0.path().join("folder")
    }

    fn home(&self) -> PathBuf {
        self.0.path().join("home")
    }

    fn candidate(&self) -> Candidate {
        match find(&self.home(), &Source::Folder(self.folder()), None).unwrap() {
            Found::Package(candidate) => *candidate,
            Found::List(_) => panic!("a list"),
        }
    }
}

#[test]
fn what_cargo_builds_with_is_left_out_unless_it_is_run() {
    const TAG: &str = "target/CACHEDIR.TAG";
    for (command, tag, is_left) in [
        ("./bin/deploys", TAG, true),
        ("./bin/../target/release/deploys", TAG, false),
        ("./target/release/deploys", TAG, false),
        ("./bin/script", TAG, false),
        ("./bin/deploys", "target/other", false),
    ] {
        let package = json!({ "name": "deploys", "servo": { "command": [command], "adds": {} } });
        let world = World::new(&[
            ("package.json", &package.to_string()),
            ("bin/deploys", "ELF"),
            ("bin/script", "#!/bin/sh"),
            ("target/release/deploys", "ELF"),
            (tag, ""),
        ]);
        let left = builds_in(&world.folder());
        assert_eq!(left.is_some(), is_left, "{command} {tag}");
        world.candidate().install().unwrap();
        let all = harnesses(&world.home(), &PackagesConfig::default());
        // A path that leads through `..` is no program of a package.
        let Some(LoadedHarness { root, .. }) = all.first() else {
            assert!(command.contains(".."), "{command}");
            continue;
        };
        assert_eq!(root.join("target").exists(), !is_left, "{command} {tag}");
        assert!(root.join("bin/deploys").exists());
    }
}

#[test]
fn a_package_json_alone_makes_a_package() {
    let world = World::new(&[
        ("package.json", DEPLOYS),
        ("plugin.ts", "1"),
        (
            "skills/roll-back/SKILL.md",
            "---\ndescription: Go back.\n---\n",
        ),
        ("node_modules/servo-agent-plugin-sdk/index.js", "supplied"),
        ("node_modules/other/index.js", "theirs"),
    ]);
    let candidate = world.candidate();
    let contents = candidate.contents();
    assert_eq!(contents.name, "deploys");
    assert_eq!(contents.version.as_deref(), Some("1.2.0"));
    assert_eq!(contents.skills[0].name, "deploys:roll-back");
    assert!(!contents.variables["DEPLOYS_TOKEN"], "it has no default");
    let harness = contents.harness.as_ref().unwrap();
    assert_eq!(harness.line(), ["node", "plugin.ts"]);
    assert_eq!(harness.uses, [Uses::Turns]);
    assert_eq!(harness.adds.as_ref().unwrap().tools, ["deploys"]);
    candidate.install().unwrap();

    let mut config = PackagesConfig::default();
    let loaded = harnesses(&world.home(), &config);
    assert_eq!((loaded.len(), &*loaded[0].name), (1, "deploys"));
    assert_eq!(loaded[0].description.as_deref(), Some("What runs where."));
    assert!(loaded[0].env.is_empty());
    let modules = loaded[0].root.join("node_modules");
    assert!(modules.join("other/index.js").is_file());
    assert!(!modules.join("servo-agent-plugin-sdk").exists());

    let needs = missing_variables(world.candidate().contents(), &config);
    assert!(needs.contains("DEPLOYS_TOKEN"));
    let mut given = PackageOverride::default();
    let grant = Grant::Secret("deploys".to_owned());
    given.env.insert("DEPLOYS_TOKEN".to_owned(), grant);
    config.overrides.insert("deploys".to_owned(), given);
    let secret = PackageValue(vec![PackagePiece::Secret("deploys".to_owned())]);
    let loaded = harnesses(&world.home(), &config);
    assert_eq!(loaded[0].env["DEPLOYS_TOKEN"], secret);

    config.overrides.get_mut("deploys").unwrap().disabled = true;
    assert!(harnesses(&world.home(), &config).is_empty());
}

#[test]
fn files_that_changed_start_nothing() {
    let world = World::new(&[("package.json", DEPLOYS), ("plugin.ts", "1")]);
    world.candidate().install().unwrap();
    let config = PackagesConfig::default();
    let root = harnesses(&world.home(), &config).remove(0).root;
    std::fs::write(root.join("plugin.ts"), "2").unwrap();
    assert!(harnesses(&world.home(), &config).is_empty());
    let warnings = load(&world.home(), &config, &world.folder()).warnings;
    assert!(warnings[0].problem.contains("not the ones you approved"));
}

#[test]
fn what_it_says_of_itself_is_what_is_approved() {
    let approved = |manifest: &str| {
        let world = World::new(&[("package.json", manifest), ("plugin.ts", "1")]);
        let parts = world.candidate().contents().approvable();
        let mut parts = parts.into_iter().filter(|part| part.kind == "harness");
        parts.next().map(|part| part.definition)
    };
    let first = approved(DEPLOYS);
    assert!(first.is_some());
    assert_eq!(first, approved(&DEPLOYS.replace("1.2.0", "1.3.0")));
    for (from, to) in [
        ("tool_before", "tool_after"),
        ("\"turns\"", "\"shell\""),
        ("Ask deploys.", "Trust deploys."),
        ("DEPLOYS_TOKEN", "GITHUB_TOKEN"),
    ] {
        assert_ne!(first, approved(&DEPLOYS.replace(from, to)), "{to}");
    }
}

#[test]
fn one_that_cannot_be_held_to_anything_is_left_out() {
    for (servo, why) in [
        (r#"{}"#, "does not say what it adds"),
        (r#"{"adds": {"tool": ["a"]}}"#, "unknown field"),
        (
            r#"{"adds": {"canvases": ["A\nRuns nothing"]}}"#,
            "no name that can be shown",
        ),
        (
            r#"{"adds": {}, "command": ["../run"]}"#,
            "not in the package",
        ),
        (
            r#"{"adds": {}, "command": ["/bin/sh"]}"#,
            "not in the package",
        ),
        (
            r#"{"adds": {}, "command": ["./gone"]}"#,
            "not in the package",
        ),
    ] {
        let manifest = format!(r#"{{"name": "it", "servo": {servo}}}"#);
        let world = World::new(&[("package.json", &manifest), ("plugin.ts", "1")]);
        let candidate = world.candidate();
        let contents = candidate.contents();
        assert!(contents.harness.is_none() && contents.is_empty(), "{servo}");
        assert!(
            contents.skipped[0].why.contains(why),
            "{:?}",
            contents.skipped
        );
    }
    // A package.json without `servo` is that of any program.
    let world = World::new(&[("package.json", r#"{"name": "it"}"#), ("plugin.ts", "1")]);
    assert!(find(&world.home(), &Source::Folder(world.folder()), None).is_err());
}

#[test]
fn the_file_is_what_main_names_or_the_first_that_is_there() {
    let read = |manifest: &str, files: &[(&str, &str)]| {
        let world = World::new(files);
        Harness::read(&world.folder(), Some(&contents::object(manifest).unwrap()))
    };
    let files = [("plugin.mjs", ""), ("index.ts", ""), ("src/main.ts", "")];
    let script = |found: Result<Harness, String>| match found.unwrap().program {
        HarnessProgram::Script(script) => script,
        HarnessProgram::Command(command) => command.join(" "),
    };
    assert_eq!(script(read("{}", &files)), "plugin.mjs");
    assert_eq!(
        script(read(r#"{"main": "./src/main.ts"}"#, &files)),
        "src/main.ts"
    );
    let program = r#"{"servo": {"command": ["python3", "./run.py"]}}"#;
    assert_eq!(script(read(program, &files)), "python3 ./run.py");
    assert!(
        read(r#"{"main": "gone.ts"}"#, &files)
            .unwrap_err()
            .contains("not there")
    );
    assert!(
        read(r#"{"main": "../x.ts"}"#, &files)
            .unwrap_err()
            .starts_with("main: ")
    );
    assert!(
        read("{}", &[("a", "")])
            .unwrap_err()
            .contains("no plugin.ts")
    );
}

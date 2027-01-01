use std::collections::VecDeque;
use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use tempfile::TempDir;

use super::update::update_in;
use super::*;
use crate::args::UpdatePackages;

/// A servo home, and a folder `demo` that is a package.
pub(super) struct World {
    dir: TempDir,
    pub(super) env: Vec<(&'static str, &'static str)>,
}

pub(super) const MANIFEST: &str =
    r#"{"name":"demo","version":"1.0","description":"Does \u001b[2J things"}"#;

impl World {
    pub(super) fn new(files: &[(&str, &str)]) -> Self {
        let world = Self {
            dir: tempfile::tempdir().unwrap(),
            env: Vec::new(),
        };
        fs::create_dir(world.dir.path().join("home")).unwrap();
        world.write("demo/.claude-plugin/plugin.json", MANIFEST);
        for (path, text) in files {
            world.write(&format!("demo/{path}"), text);
        }
        world
    }

    pub(super) fn root(&self) -> &Path {
        self.dir.path()
    }

    pub(super) fn write(&self, path: &str, text: &str) {
        let path = self.dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    pub(super) fn context(&self) -> Context {
        let root = self.dir.path();
        let mut sources = Sources::new(root);
        sources.user_config = Some(root.join("home/config.json"));
        let home = root.join("home").display().to_string();
        sources.env.insert("SERVO_HOME".to_owned(), home);
        for (name, value) in &self.env {
            sources.env.insert((*name).to_owned(), (*value).to_owned());
        }
        Context::of(sources).unwrap()
    }

    /// Run `command` with someone who gives `answers`, and answer what it printed and asked.
    fn answering(
        &self,
        answers: &[&str],
        command: impl FnOnce(&Context, Option<Ask<'_>>, &mut dyn Write) -> Result<u8, Fail>,
    ) -> (Result<u8, Fail>, String, Vec<String>) {
        let mut answers: VecDeque<&str> = answers.iter().copied().collect();
        let mut asked = Vec::new();
        let mut out = Vec::new();
        let mut ask = |question: &str| {
            asked.push(question.to_owned());
            Ok(answers.pop_front().expect("a question too many").to_owned())
        };
        let done = command(&self.context(), Some(&mut ask), &mut out);
        assert!(answers.is_empty(), "nobody asked for {answers:?}");
        (done, String::from_utf8(out).unwrap(), asked)
    }

    fn add(&self, answers: &[&str]) -> (Result<u8, Fail>, String, Vec<String>) {
        let asked = request("./demo");
        self.answering(answers, |context, ask, out| {
            add_in(context, &asked, ask, out)
        })
    }

    fn unasked(&self, asked: &AddPackage) -> (Result<u8, Fail>, String) {
        let mut out = Vec::new();
        let done = add_in(&self.context(), asked, None, &mut out);
        (done, String::from_utf8(out).unwrap())
    }

    fn installed(&self) -> bool {
        !packages::installed(&self.context().home)
            .unwrap()
            .is_empty()
    }

    pub(super) fn config(&self) -> Value {
        let text = fs::read_to_string(self.dir.path().join("home/config.json"));
        text.map_or(Value::Null, |text| serde_json::from_str(&text).unwrap())
    }
}

fn request(source: &str) -> AddPackage {
    AddPackage {
        source: source.to_owned(),
        name: None,
        yes: false,
        install_packages: false,
    }
}

pub(super) const SKILL: (&str, &str) = ("skills/a/SKILL.md", "a");
pub(super) const SERVERS: (&str, &str) = (
    ".mcp.json",
    r#"{"db":{"command":"npx","args":["-y","db","a b","${TOKEN}","${MODE:-x}"],"env":{"K":"${GONE}"},"cwd":"sub"},
        "far":{"type":"http","url":"https://x.org/mcp","headers":{"X-A":"b"}}}"#,
);

#[test]
fn everything_is_shown_before_the_question() {
    let mut world = World::new(&[
        SKILL,
        SERVERS,
        ("commands/go.md", "Go"),
        ("agents/x.md", "---\ndescription: d\n---\n"),
        (
            "hooks/hooks.json",
            r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"say \u001b[2J done"}]}],
              "PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"node","args":["a b"],"if":"Bash(git *)"}]},
                {"matcher":"Write","hooks":[{"type":"command","command":"x"}]}],
              "SessionEnd":[{}]}}"#,
        ),
        (".gitmodules", "[submodule \"m\"]\n\tpath = vendor/m\n"),
    ]);
    world.env = vec![("TOKEN", "t")];
    let (done, said, asked) = world.add(&["n"]);
    assert_eq!(done.unwrap(), 0);
    assert_eq!(asked, ["Install demo? [y/N] "]);
    for part in [
        "demo 1.0\n",
        "Does \\u{1b}[2J things",
        "mcp-demo-db runs npx -y db \"a b\" ${TOKEN} ${MODE:-x}\n    in sub\n    with K=${GONE}",
        "no version is fixed",
        "mcp-demo-far connects to https://x.org/mcp\n    with the header X-A: b",
        "Skills (1):\n  demo:a",
        "Agents (1):\n  demo:x",
        "Commands (1):\n  /demo:go",
        "TOKEN: your environment has it",
        "MODE: it is not set, and there is a default",
        "GONE: it is not set; give it a value with packages.overrides.demo.env.GONE",
        "Hooks, which are not in the sandbox:",
        "Stop runs say \\u{1b}[2J done",
        "PreToolUse runs node \"a b\"\n    only for the command git *",
        "Not loaded:\n  the PreToolUse hook for Write: it is for tools that Servo does not have",
        "the SessionEnd hooks: Servo does not have that event",
        "Nothing was installed",
    ] {
        assert!(said.contains(part), "{part:?} is not in:\n{said}");
    }
    assert!(!world.installed());
}

#[test]
fn each_variable_has_a_question_of_its_own() {
    let mut world = World::new(&[(
        ".mcp.json",
        r#"{"s":{"command":"x","args":["${A}","${B}"]}}"#,
    )]);
    world.env = vec![("A", "1"), ("B", "2")];
    let (done, _, asked) = world.add(&["y", "yes", ""]);
    assert_eq!(done.unwrap(), 0);
    assert!(asked[1].contains("variable A of"), "{asked:?}");
    assert!(asked[2].contains("variable B of"), "{asked:?}");
    let given = &world.config()["packages"]["overrides"]["demo"]["env"];
    assert_eq!(given, &json!({ "A": { "env": "A" } }));
    let rows = listing(&world.context().sources, false).unwrap();
    assert!(rows[0].contains("on; it needs B"), "{rows:?}");
}

#[test]
fn nothing_is_installed_with_nobody_to_ask() {
    let mut world = World::new(&[SERVERS]);
    world.env = vec![("TOKEN", "t")];
    let (done, said) = world.unasked(&request("./demo"));
    let fail = done.unwrap_err();
    assert_eq!(fail.code(), 2);
    assert!(fail.hint().contains("--yes"), "{fail:?}");
    assert!(
        said.contains("mcp-demo-db"),
        "it is shown all the same: {said}"
    );
    assert!(!world.installed());

    let yes = AddPackage {
        yes: true,
        ..request("./demo")
    };
    assert_eq!(world.unasked(&yes).0.unwrap(), 0);
    assert!(world.installed());
    assert_eq!(world.config(), Value::Null, "--yes gives no variable");
    assert_eq!(world.unasked(&yes).0.unwrap(), 1, "it is there already");
}

const NEEDS: [(&str, &str); 2] = [
    ("package.json", r#"{"dependencies":{"ms":"^2"}}"#),
    (
        "package-lock.json",
        r#"{"lockfileVersion":3,"packages":{"":{"dependencies":{"ms":"^2"}},"node_modules/ms":{
            "version":"2.1.3","resolved":"https://registry.npmjs.org/ms.tgz","integrity":"sha512-x"}}}"#,
    ),
];

/// Put an `npm` first on `PATH` that writes `node_modules` or fails.
fn npm(world: &mut World, script: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    world.write("tools/npm", &format!("#!/bin/sh\n{script}\n"));
    let npm = world.dir.path().join("tools/npm");
    fs::set_permissions(npm, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:/usr/bin:/bin", world.dir.path().join("tools").display());
    world.env = vec![("PATH", Box::leak(path.into_boxed_str())), ("SECRET", "s")];
}

#[test]
fn npm_packages_are_fetched_only_after_a_yes_of_their_own() {
    let mut world = World::new(&[SKILL, NEEDS[0], NEEDS[1]]);
    npm(&mut world, "touch \"$HOME/ran\"; exit 1");
    let (done, said, asked) = world.add(&["y", "n"]);
    assert_eq!(done.unwrap(), 0);
    assert!(
        said.contains("npm packages it needs") && said.contains("\n  ms\n"),
        "{said}"
    );
    assert!(asked[1].contains("Fetch the 1 npm package"), "{asked:?}");
    assert!(said.contains("were not fetched"), "{said}");
    let rows = listing(&world.context().sources, false).unwrap();
    assert!(rows[0].contains("its npm packages are missing"), "{rows:?}");
}

#[test]
fn yes_does_not_fetch_npm_packages_and_the_other_option_does() {
    let mut world = World::new(&[SKILL, NEEDS[0], NEEDS[1]]);
    npm(&mut world, "exit 1");
    let yes = AddPackage {
        yes: true,
        ..request("./demo")
    };
    let both = AddPackage {
        install_packages: true,
        ..request("./demo")
    };
    let both = AddPackage { yes: true, ..both };
    assert_eq!(world.unasked(&both).0.unwrap(), 1);
    assert!(!world.installed(), "a failure leaves nothing");
    npm(
        &mut world,
        "mkdir -p node_modules/ms; env > node_modules/ms/env",
    );
    let (done, said) = world.unasked(&both);
    assert_eq!(done.unwrap(), 0, "{said}");
    let installed = packages::installed(&world.context().home).unwrap();
    assert_eq!(installed[0].dependencies_installed, Some(true));
    assert_eq!(
        rm_in(&world.context(), "demo", true, None, &mut Vec::new()).unwrap(),
        0
    );
    let (done, said) = world.unasked(&yes);
    assert_eq!(done.unwrap(), 0);
    assert!(said.contains("--install-packages"), "{said}");
}

#[test]
fn a_package_is_turned_off_and_on() {
    let world = World::new(&[SKILL]);
    world.add(&["y"]).0.unwrap();
    let set = |enabled, json| {
        let mut out = Vec::new();
        let done = set_in(&world.context(), "demo", enabled, json, &mut out).unwrap();
        assert_eq!(done, Some(0));
        String::from_utf8(out).unwrap()
    };
    assert!(set(false, false).starts_with("disabled demo in "));
    assert!(set(false, false).starts_with("demo is already disabled"));
    let row = |world: &World| -> Value {
        let rows = listing(&world.context().sources, true).unwrap();
        serde_json::from_str(&rows[0]).unwrap()
    };
    assert_eq!(row(&world)["state"], "off");
    let said: Value = serde_json::from_str(&set(true, true)).unwrap();
    assert_eq!(
        (&said["changed"], &said["enabled"]),
        (&json!(true), &json!(true))
    );
    assert_eq!(row(&world)["state"], "on");
    let missing = set_in(&world.context(), "other", true, false, &mut Vec::new());
    assert_eq!(missing.unwrap(), None);
}

#[test]
fn removing_asks_about_what_the_programs_saved() {
    let world = World::new(&[SKILL]);
    let rm = |answers: &[&str]| {
        world.answering(answers, |context, ask, out| {
            rm_in(context, "demo", false, ask, out)
        })
    };
    world.add(&["y"]).0.unwrap();
    set_in(&world.context(), "demo", false, false, &mut Vec::new()).unwrap();
    assert_eq!(rm(&[]).0.unwrap(), 0);
    assert!(!world.installed());
    let overrides = &world.config()["packages"]["overrides"];
    assert!(overrides.get("demo").is_none(), "{overrides}");
    assert_eq!(rm(&[]).0.unwrap_err().code(), 2);

    world.add(&["y"]).0.unwrap();
    world.write("home/packages-data/demo/login", "x");
    let refused = rm_in(&world.context(), "demo", false, None, &mut Vec::new());
    assert!(refused.unwrap_err().hint().contains("--yes"));
    assert!(world.installed());
    let (done, said, asked) = rm(&["n"]);
    assert_eq!(done.unwrap(), 0);
    assert!(asked[0].contains("Also delete"), "{asked:?}");
    assert!(said.contains("saved is in"), "{said}");
    assert!(
        world
            .dir
            .path()
            .join("home/packages-data/demo/login")
            .exists()
    );
    world.add(&["y"]).0.unwrap();
    assert_eq!(rm(&["y"]).0.unwrap(), 0);
    assert!(!world.dir.path().join("home/packages-data/demo").exists());
}

/// A removal that fails leaves a package that was turned off still off.
#[test]
fn a_package_that_could_not_be_removed_stays_off() {
    let world = World::new(&[SKILL]);
    world.add(&["y"]).0.unwrap();
    set_in(&world.context(), "demo", false, false, &mut Vec::new()).unwrap();
    // A file where the data folder belongs, which cannot be removed as a folder.
    let data = world.dir.path().join("home/packages-data/demo");
    let _ = std::fs::remove_dir_all(&data);
    world.write("home/packages-data/demo", "x");
    let done = world.answering(&[], |context, ask, out| {
        rm_in(context, "demo", true, ask, out)
    });
    assert_ne!(done.0.unwrap(), 0);
    assert!(world.installed());
    assert!(world.context().config.is_disabled("demo"));
}

#[test]
fn a_name_that_is_part_of_servo_is_refused() {
    let world = World::new(&[SKILL]);
    world.write("demo/.claude-plugin/plugin.json", r#"{"name":"skills"}"#);
    assert_eq!(world.unasked(&request("./demo")).0.unwrap(), 1);
    let refused = rm_in(&world.context(), "skills", true, None, &mut Vec::new());
    assert!(refused.unwrap_err().hint().contains("disable skills"));
    assert_eq!(set("skills", true, false).unwrap(), None);
}

#[test]
fn a_package_with_nothing_for_servo_is_not_installed() {
    let world = World::new(&[("hooks/hooks.json", r#"{"hooks":{"SessionEnd":[{}]}}"#)]);
    let yes = AddPackage {
        yes: true,
        ..request("./demo")
    };
    assert_eq!(world.unasked(&yes).0.unwrap(), 1);
    assert!(!world.installed());
}

#[test]
fn a_list_of_plugins_names_them() {
    let world = World::new(&[]);
    world.write(
        "all/.claude-plugin/marketplace.json",
        r#"{"plugins":[{"name":"b","source":"./b"},{"name":"a","source":"./a"}]}"#,
    );
    world.write("all/a/skills/s/SKILL.md", "s");
    let fail = world.unasked(&request("./all")).0.unwrap_err();
    assert_eq!(fail.code(), 2);
    assert!(fail.problem().ends_with("a, b"), "{}", fail.problem());
    assert!(
        fail.hint().ends_with("servo plugin add ./all a"),
        "{}",
        fail.hint()
    );
    let named = AddPackage {
        name: Some("a".to_owned()),
        yes: true,
        ..request("./all")
    };
    assert_eq!(world.unasked(&named).0.unwrap(), 0);
    let names = installed(&world.context().sources);
    assert_eq!(names[0].0, "a");
}

#[test]
fn a_source_says_where_it_led() {
    let from = |at, name: Option<&str>| {
        source_of(&Origin::Repository {
            address: "https://x.org/a/b".to_owned(),
            at,
            commit: "0123456789abcdef".to_owned(),
            listed: name.map(|name| packages::Listed {
                name: name.to_owned(),
                folder: String::new(),
                elsewhere: None,
            }),
        })
    };
    assert_eq!(
        from(At::Default("main".to_owned()), None),
        "https://x.org/a/b"
    );
    assert_eq!(
        from(At::Tag("v1".to_owned()), Some("c")),
        "https://x.org/a/b@v1 c"
    );
    assert_eq!(from(At::Commit, None), "https://x.org/a/b@0123456789ab");
}

fn updates(name: Option<&str>, yes: bool) -> UpdatePackages {
    UpdatePackages {
        name: name.map(str::to_owned),
        yes,
        ..UpdatePackages::default()
    }
}

#[test]
fn an_update_shows_what_differs_and_asks() {
    let mut world = World::new(&[
        SKILL,
        SERVERS,
        ("commands/go.md", "Go"),
        ("hooks/hooks.json", r#"{"hooks":{"SessionEnd":[{}]}}"#),
    ]);
    world.env = vec![("TOKEN", "t"), ("NEW", "n")];
    assert_eq!(world.add(&["y", "n"]).0.unwrap(), 0);
    let update = |answers: &[&str]| {
        world.answering(answers, |context, ask, out| {
            update_in(context, &updates(None, false), ask, out)
        })
    };
    let (done, said, _) = update(&[]);
    assert_eq!((done.unwrap(), said.as_str()), (0, "demo is up to date\n"));

    let manifest = MANIFEST.replace("1.0", "1.1");
    world.write("demo/.claude-plugin/plugin.json", &manifest);
    let servers = SERVERS
        .1
        .replace("a b", "c")
        .replace("X-A\":\"b", "X-A\":\"${NEW}");
    world.write("demo/.mcp.json", &servers);
    world.write("demo/skills/b/SKILL.md", "b");
    fs::remove_file(world.dir.path().join("demo/commands/go.md")).unwrap();
    let (done, said, asked) = update(&["n"]);
    assert_eq!(done.unwrap(), 0);
    assert_eq!(asked, ["Update demo? [y/N] "]);
    for part in [
        "demo 1.0 to 1.1\n",
        "  + mcp-demo-db runs npx -y db c ${TOKEN}",
        "  - mcp-demo-db runs npx -y db \"a b\" ${TOKEN}",
        "  + skill demo:b\n  - command /demo:go\n",
        "NEW: your environment has it",
        "Changed files (2):\n  .claude-plugin/plugin.json\n  .mcp.json\n",
        "New files (1):\n  skills/b/SKILL.md\n",
        "Removed files (1):\n  commands/go.md\n",
        "demo was not changed",
    ] {
        assert!(said.contains(part), "{part:?} is not in:\n{said}");
    }
    for part in ["TOKEN: ", "skill demo:a", "Not loaded"] {
        assert!(!said.contains(part), "{part:?} is nothing new:\n{said}");
    }

    let mut out = Vec::new();
    let refused = update_in(&world.context(), &updates(None, false), None, &mut out);
    assert!(refused.unwrap_err().hint().contains("--yes"));
    assert!(String::from_utf8(out).unwrap().contains("1.0 to 1.1"));

    let (done, said, asked) = update(&["y", "y"]);
    assert_eq!(done.unwrap(), 0);
    assert!(said.contains("Updated demo"), "{said}");
    assert!(asked[1].contains("the variable NEW"), "{asked:?}");
    let given = &world.config()["packages"]["overrides"]["demo"]["env"];
    assert_eq!(given, &json!({ "NEW": { "env": "NEW" } }));
    assert_eq!(update(&[]).1, "demo is up to date\n");
}

#[test]
fn an_update_names_what_it_cannot_do() {
    let world = World::new(&[SKILL]);
    let run = |name: Option<&str>, yes: bool| {
        let mut out = Vec::new();
        let done = update_in(&world.context(), &updates(name, yes), None, &mut out);
        (done, String::from_utf8(out).unwrap())
    };
    assert_eq!(run(None, false).1, "No Agent Plugin is installed\n");
    assert!(
        run(Some("demo"), false)
            .0
            .unwrap_err()
            .hint()
            .contains("plugin ls")
    );
    assert_eq!(world.add(&["y"]).0.unwrap(), 0);
    world.write("demo/skills/a/SKILL.md", "b");
    let (done, said) = run(Some("demo"), true);
    assert_eq!(done.unwrap(), 0);
    assert!(said.contains("Changed files (1):") && said.contains("Updated demo"));
    fs::rename(world.dir.path().join("demo"), world.dir.path().join("gone")).unwrap();
    assert_eq!(run(None, true).0.unwrap(), 1);
}

#[test]
fn the_daily_look_is_once_a_day_and_only_when_it_may() {
    let world = World::new(&[SKILL]);
    assert_eq!(world.add(&["y"]).0.unwrap(), 0);
    let home = world.context().home;
    let tried = || fs::read_to_string(home.join("cache/agent-plugins.json")).ok();
    let mut config = PackagesConfig::default();
    let noon = 1_800_000_000;
    assert_eq!(update::by_itself_in(&home, &config, noon), None);
    assert_eq!(tried(), None, "nobody asked for it");
    config.auto_update = true;
    for (now, last) in [
        (noon, noon),
        (noon + 60, noon),
        (noon + 86_400, noon + 86_400),
    ] {
        // A folder is never copied again by itself, so there is no line.
        assert_eq!(update::by_itself_in(&home, &config, now), None);
        assert_eq!(tried(), Some(last.to_string()));
    }
}

const OWN: &str = r#"{"name":"@acme/deploys","version":"1.2.0","servo":{"env":["DEPLOYS_TOKEN"],
  "uses":["turns"],"adds":{"tools":["deploys"],"commands":["deploy"],"canvases":["Releases"],
  "hooks":["tool_before"],"prompt":"Ask deploys \u001b[2J first."}}}"#;

/// A plugin for Servo itself in `deploys`.
pub(super) fn own() -> World {
    let mut world = World::new(&[]);
    world.env = vec![("DEPLOYS_TOKEN", "t")];
    world.write("deploys/package.json", OWN);
    world.write("deploys/plugin.ts", "");
    world.write("deploys/skills/roll-back/SKILL.md", "a");
    world
}

#[test]
fn a_plugin_for_servo_itself_says_what_it_can_do_and_adds() {
    let world = own();
    let (done, said, asked) = world.answering(&["y", "y"], |context, ask, out| {
        add_in(context, &request("./deploys"), ask, out)
    });
    assert_eq!(done.unwrap(), 0, "{said}");
    assert_eq!(
        asked,
        [
            "Install it? [y/N] ",
            "Give it DEPLOYS_TOKEN from your environment? [y/N] "
        ]
    );
    for part in [
        "deploys 1.2.0\n",
        "A plugin for Servo itself, which is not in the sandbox:\n  node plugin.ts\n  It runs as \
         you beside each session",
        "What it can do in your sessions:\n  See each command before it runs, and stop or change \
         it\n  Start turns, and ask models at your cost\n\n",
        "What it adds:\n  For the model: deploys\n  Slash commands: /deploy\n  Canvases: \
         Releases\n  Skills: deploys:roll-back\n  A text that the model reads in every session:\n    \
         Ask deploys \\u{1b}[2J first.\n\n",
        "Variables that it names:\n  DEPLOYS_TOKEN: your environment has it",
    ] {
        assert!(said.contains(part), "{part:?} is not in:\n{said}");
    }

    world.write(
        "deploys/package.json",
        &OWN.replace("\"tool_before\"", "\"tool_after\"")
            .replace("\"deploys\"]", "\"ship\"]"),
    );
    let (done, said, _) = world.answering(&["n"], |context, ask, out| {
        update_in(context, &updates(None, false), ask, out)
    });
    assert_eq!(done.unwrap(), 0);
    for part in [
        "What it can do in your sessions, + from now on and - no longer:\n  + Read what commands",
        "- See each command before it runs",
        "+ command for the model ship",
        "- command for the model deploys",
    ] {
        assert!(said.contains(part), "{part:?} is not in:\n{said}");
    }
    assert!(!said.contains("It runs as you"), "it did so before: {said}");
}

#[test]
fn a_plugin_for_servo_itself_cannot_be_called_as_a_part_of_servo() {
    let world = own();
    world.write(
        "deploys/package.json",
        &OWN.replace("@acme/deploys", "auto-merge"),
    );
    let (done, said) = world.unasked(&request("./deploys"));
    assert_eq!((done.unwrap(), said.as_str()), (1, ""));
}

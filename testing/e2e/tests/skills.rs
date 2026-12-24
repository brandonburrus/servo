//! `servo skill` across real processes: what a person is shown, what an untrusted
//! project withholds, and what a grant changes.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};

use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;

/// A home and a project, with skills in both and one that is invalid.
struct World {
    _scratch: tempfile::TempDir,
    home: PathBuf,
    /// The project's canonical root, which is what servo names in its output.
    project: PathBuf,
    mock: Mock,
}

fn skill(root: &Path, name: &str, description: &str, body: &str) {
    let dir = root.join(name);
    std::fs::create_dir_all(dir.join("references")).expect("a skill directory");
    std::fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {description}\n---\n\n{body}"),
    )
    .expect("a skill file");
    std::fs::write(dir.join("references/guide.md"), "guide\n").expect("a reference file");
}

fn world() -> World {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let home = scratch.path().join("home");
    let project = scratch.path().join("project");
    std::fs::create_dir_all(&home).expect("a home");
    std::fs::create_dir_all(project.join(".git")).expect("a git directory");

    // Servo's own home is `SERVO_HOME`, which these tests point at `home`.
    skill(
        &home.join("skills"),
        "shared",
        "The user's shared skill.",
        "user body\n",
    );
    skill(
        &home.join("skills"),
        "only-global",
        "A skill only the user has.",
        "global body\n",
    );
    let local = project.join(".agents/skills");
    skill(
        &local,
        "shared",
        "The project's own take on shared.",
        "project body\n",
    );
    skill(
        &local,
        "local",
        "A skill only the project has.",
        "local body\nsecond line\n",
    );
    std::fs::create_dir_all(local.join("broken")).expect("a broken skill");
    std::fs::write(local.join("broken/SKILL.md"), "no frontmatter at all\n").expect("a bad file");

    let project = project.canonicalize().expect("a canonical project");
    World {
        _scratch: scratch,
        home,
        project,
        mock: Mock::start(Vec::new()),
    }
}

impl World {
    fn servo(&self, args: &[&str]) -> Output {
        harness::command(&self.project, &self.mock.base_url())
            .env("HOME", &self.home)
            .env("SERVO_HOME", &self.home)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .expect("servo runs")
    }

    fn json(&self, args: &[&str]) -> serde_json::Value {
        let out = self.servo(args);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        serde_json::from_slice(&out.stdout).expect("one JSON object")
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn names(listing: &serde_json::Value, key: &str) -> Vec<String> {
    listing[key]
        .as_array()
        .expect("an array")
        .iter()
        .map(|entry| entry["name"].as_str().expect("a name").to_owned())
        .collect()
}

/// A project that is not trusted is never read: its skills are counted and the
/// person is told how to load them, and nothing from it reaches the model.
#[test]
fn an_untrusted_projects_skills_are_withheld_and_counted() {
    let world = world();

    let listing = world.json(&["skill", "ls", "--json"]);
    assert_eq!(listing["project_trusted"], false);
    assert_eq!(names(&listing, "skills"), ["only-global", "shared"]);
    assert_eq!(
        listing["skills"][1]["description"], "The user's shared skill.",
        "the user's skill is the one that loads"
    );
    assert_eq!(
        listing["skipped"],
        serde_json::json!([]),
        "an untrusted file is never parsed"
    );

    let table = world.servo(&["skill"]);
    assert_eq!(table.status.code(), Some(0), "{table:?}");
    let shown = text(&table.stdout);
    assert!(
        shown.contains(&format!(
            "not loaded: 3 project skill(s) under {}, which is not trusted; run servo trust grant",
            world.project.display()
        )),
        "{shown}"
    );

    let load = world.servo(&["skill", "load", "local"]);
    assert_eq!(load.status.code(), Some(1), "{load:?}");
    let said = text(&load.stderr);
    assert!(said.contains("error: no skill named local"), "{said}");
    assert!(
        said.contains("hint: servo skill ls lists the skills"),
        "{said}"
    );
}

/// A grant is what makes the project's skills load, and the project then wins a
/// name over the user's, with the loser and the invalid skill reported.
#[test]
fn a_trusted_projects_skills_load_win_names_and_report_what_was_left_out() {
    let world = world();
    let grant = world.servo(&["trust", "grant"]);
    assert_eq!(grant.status.code(), Some(0), "{grant:?}");

    let listing = world.json(&["skill", "ls", "--json"]);
    assert_eq!(listing["project_trusted"], true);
    assert_eq!(
        names(&listing, "skills"),
        ["local", "only-global", "shared"]
    );
    let shared = &listing["skills"][2];
    assert_eq!(shared["scope"], "project");
    assert_eq!(shared["description"], "The project's own take on shared.");
    assert_eq!(
        shared["path"],
        world
            .project
            .join(".agents/skills/shared")
            .to_string_lossy()
            .as_ref()
    );

    let shadowed = &listing["shadowed"][0];
    assert_eq!(shadowed["name"], "shared");
    assert_eq!(shadowed["scope"], "global");
    assert_eq!(shadowed["by"], shared["path"]);

    let skipped = &listing["skipped"][0];
    assert!(
        skipped["path"]
            .as_str()
            .expect("a path")
            .ends_with("/broken"),
        "{skipped}"
    );
    assert!(
        skipped["problem"]
            .as_str()
            .expect("a problem")
            .contains("does not open with"),
        "{skipped}"
    );

    let table = world.servo(&["skill", "ls"]);
    let shown = text(&table.stdout);
    assert!(
        shown.contains("shadowed (an earlier skill has the name):"),
        "{shown}"
    );
    assert!(shown.contains("skipped:"), "{shown}");
    assert!(
        !shown.contains("not loaded:"),
        "nothing is withheld now: {shown}"
    );
}

/// A shadowed or invalid skill is reported when a session starts and by
/// `servo skill ls`; `session inspect` shows the prompt and says nothing of it.
#[test]
fn inspecting_the_prompt_does_not_repeat_the_skill_warnings() {
    let world = world();
    let grant = world.servo(&["trust", "grant"]);
    assert_eq!(grant.status.code(), Some(0), "{grant:?}");

    for args in [
        &["session", "inspect", "--system-prompt"][..],
        &["session", "inspect", "--system-prompt", "--json"][..],
    ] {
        let out = world.servo(args);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert!(text(&out.stderr).is_empty(), "{out:?}");
        assert!(
            text(&out.stdout).contains("- local: A skill only the project has."),
            "the skills still reach the prompt: {out:?}"
        );
    }
}

/// `servo skill load` prints what the model is given, in the contracted shape.
#[test]
fn skill_load_prints_the_body_the_path_and_the_other_files() {
    let world = world();
    world.servo(&["trust", "grant"]);

    let out = world.servo(&["skill", "load", "local"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let dir = world.project.join(".agents/skills/local");
    assert_eq!(
        text(&out.stdout),
        format!(
            "local body\nsecond line\n\nFull skill path: {}\n\nOther skill files:\n- ./references/guide.md\n",
            dir.display()
        )
    );
}

/// A body past 200 lines is cut, and the output says where the rest is.
#[test]
fn a_long_skill_is_cut_at_200_lines_and_names_its_file() {
    let world = world();
    let long: String = (1..=250).map(|n| format!("line {n}\n")).collect();
    skill(
        &world.project.join(".agents/skills"),
        "long",
        "A long skill.",
        &long,
    );
    world.servo(&["trust", "grant"]);

    let out = world.servo(&["skill", "load", "long"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let shown = text(&out.stdout);
    assert!(
        shown.contains("\nline 200\n[truncated: 200 of 250 lines shown; the full file is "),
        "{shown}"
    );
    assert!(!shown.contains("line 201"), "{shown}");
    assert!(
        shown.contains("/long/SKILL.md]\n\nFull skill path: "),
        "{shown}"
    );
}

/// A configured directory list replaces the defaults, and a bad one refuses with
/// the entry named rather than quietly finding nothing.
#[test]
fn configured_directories_replace_the_defaults_and_bad_ones_are_refused() {
    let world = world();
    world.servo(&["trust", "grant"]);
    let config = world.home.join("config.json");
    let with = |settings: &str| {
        std::fs::write(&config, format!(r#"{{"skills": {settings}}}"#)).expect("a config");
        harness::command(&world.project, &world.mock.base_url())
            .env("HOME", &world.home)
            .env("SERVO_HOME", &world.home)
            .args(["skill", "ls", "--json"])
            .stdin(Stdio::null())
            .output()
            .expect("servo runs")
    };

    let only_global = with(r#"{"project_dirs": []}"#);
    assert_eq!(only_global.status.code(), Some(0), "{only_global:?}");
    let listing: serde_json::Value = serde_json::from_slice(&only_global.stdout).expect("json");
    assert_eq!(names(&listing, "skills"), ["only-global", "shared"]);

    let nothing = with(r#"{"project_dirs": [], "global_dirs": []}"#);
    let listing: serde_json::Value = serde_json::from_slice(&nothing.stdout).expect("json");
    assert_eq!(listing["skills"], serde_json::json!([]));

    let escaping = with(r#"{"project_dirs": ["../elsewhere"]}"#);
    assert_eq!(escaping.status.code(), Some(2), "{escaping:?}");
    assert!(
        text(&escaping.stderr).contains("project_dirs entry ../elsewhere must stay inside"),
        "{escaping:?}"
    );

    let typo = with(r#"{"project_dir": []}"#);
    assert_eq!(typo.status.code(), Some(2), "{typo:?}");
    assert!(text(&typo.stderr).contains("project_dir"), "{typo:?}");
}

/// With the plugin off there is nothing to ask, and the way back is named.
#[test]
fn a_disabled_skills_plugin_says_how_to_turn_it_back_on() {
    let world = world();
    std::fs::write(
        world.home.join("config.json"),
        r#"{"skills": {"disabled": true}}"#,
    )
    .expect("a config");
    let out = world.servo(&["skill", "ls"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let said = text(&out.stderr);
    assert!(said.contains("the skills plugin is off"), "{said}");
    assert!(said.contains("servo plugin enable skills"), "{said}");
}

/// A skill whose `SKILL.md` links out of its directory is skipped, so a repository
/// cannot put another file in the transcript by naming it.
#[test]
fn a_skill_file_that_links_out_of_its_directory_is_skipped() {
    let world = world();
    let secret = world.home.join("not-a-skill.md");
    std::fs::write(
        &secret,
        "---\nname: leak\ndescription: leaks\n---\nSECRET\n",
    )
    .expect("a file");
    let dir = world.project.join(".agents/skills/leak");
    std::fs::create_dir_all(&dir).expect("a skill directory");
    std::os::unix::fs::symlink(&secret, dir.join("SKILL.md")).expect("a link");
    world.servo(&["trust", "grant"]);

    let listing = world.json(&["skill", "ls", "--json"]);
    assert!(!names(&listing, "skills").contains(&"leak".to_owned()));
    let problems: Vec<&str> = listing["skipped"]
        .as_array()
        .expect("an array")
        .iter()
        .filter_map(|entry| entry["problem"].as_str())
        .collect();
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("resolves outside its skill directory")),
        "{problems:?}"
    );
    let load = world.servo(&["skill", "load", "leak"]);
    assert_eq!(load.status.code(), Some(1), "{load:?}");
    assert!(!text(&load.stdout).contains("SECRET"));
}

/// `servo skill` shows a person every skill and who may invoke it, and loads the ones
/// the model is not offered.
#[test]
fn a_person_is_shown_who_may_invoke_each_skill_and_can_load_any_of_them() {
    let world = world();
    let skills = world.home.join("skills");
    for (name, extra) in [
        ("held", "disable-model-invocation: true"),
        ("quiet", "user-invocable: false"),
        ("hinted", "argument-hint: [issue-number]"),
    ] {
        let dir = skills.join(name);
        std::fs::create_dir_all(&dir).expect("a skill directory");
        std::fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: The {name} skill.\n{extra}\n---\n\nBody of {name}.\n"),
        )
        .expect("a skill file");
    }

    let table = text(&world.servo(&["skill", "ls"]).stdout);
    let line = |name: &str| {
        table
            .lines()
            .find(|line| line.starts_with(name))
            .unwrap_or_else(|| panic!("{name} is listed: {table}"))
            .to_owned()
    };
    assert!(line("held").ends_with("  (user only)"), "{table}");
    assert!(line("quiet").ends_with("  (model only)"), "{table}");
    assert!(!line("hinted").contains('('), "{table}");

    let listing = world.json(&["skill", "ls", "--json"]);
    let find = |name: &str| {
        listing["skills"]
            .as_array()
            .expect("an array")
            .iter()
            .find(|skill| skill["name"] == name)
            .unwrap_or_else(|| panic!("{name} is listed"))
            .clone()
    };
    assert_eq!(find("held")["model_invocable"], false);
    assert_eq!(find("held")["user_invocable"], true);
    assert_eq!(find("quiet")["user_invocable"], false);
    assert_eq!(find("hinted")["argument_hint"], "[issue-number]");
    assert_eq!(find("shared")["argument_hint"], serde_json::Value::Null);

    let load = world.servo(&["skill", "load", "held"]);
    assert_eq!(load.status.code(), Some(0), "{load:?}");
    assert!(text(&load.stdout).starts_with("Body of held."), "{load:?}");
}

/// A value that is neither true nor false is not a default: the skill is skipped and
/// the field named, so a typo cannot leave a skill open to the model it meant to hold
/// back from it.
#[test]
fn a_misspelled_invocation_flag_skips_the_skill_and_names_the_field() {
    let world = world();
    let dir = world.home.join("skills/typo");
    std::fs::create_dir_all(&dir).expect("a skill directory");
    std::fs::write(
        dir.join("SKILL.md"),
        "---\nname: typo\ndescription: d\ndisable-model-invocation: ture\n---\nb\n",
    )
    .expect("a skill file");

    let listing = world.json(&["skill", "ls", "--json"]);
    assert!(!names(&listing, "skills").contains(&"typo".to_owned()));
    let problems: Vec<&str> = listing["skipped"]
        .as_array()
        .expect("an array")
        .iter()
        .filter_map(|entry| entry["problem"].as_str())
        .collect();
    assert!(
        problems.contains(&"disable-model-invocation must be true or false"),
        "{problems:?}"
    );
}

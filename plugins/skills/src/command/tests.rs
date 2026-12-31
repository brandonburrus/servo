use std::fs;
use std::path::{Path, PathBuf};

use super::*;
use crate::catalog::{Scope, Shadowed, Skipped, Withheld};
use crate::preload::Capture;

fn skill_on_disk(root: &Path, name: &str, scope: Scope) -> Skill {
    let dir = root.join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: The {name}\n  skill.\n---\nBody of {name}.\n"),
    )
    .unwrap();
    Skill::new(name, format!("The {name}\nskill."), scope, dir)
}

async fn run(catalog: Catalog, argv: &[&str]) -> (i32, String, String) {
    run_as(Audience::Person, catalog, argv).await
}

async fn run_as(audience: Audience, catalog: Catalog, argv: &[&str]) -> (i32, String, String) {
    let out = Capture::default();
    let err = Capture::default();
    let io = CommandIo::new(out.clone(), err.clone());
    let invocation = Invocation::new(
        argv.iter().map(|arg| (*arg).to_owned()).collect(),
        PathBuf::from("/tmp"),
    );
    let code = SkillCommand::new(Arc::new(catalog), audience, Form::Cli)
        .invoke(invocation, io)
        .await
        .unwrap();
    (code, out.text(), err.text())
}

/// The model's own `skill`: one name, and it loads that skill.
async fn run_model(catalog: Catalog, argv: &[&str]) -> (i32, String, String) {
    let out = Capture::default();
    let err = Capture::default();
    let io = CommandIo::new(out.clone(), err.clone());
    let invocation = Invocation::new(
        argv.iter().map(|arg| (*arg).to_owned()).collect(),
        PathBuf::from("/tmp"),
    );
    let code = SkillCommand::new(Arc::new(catalog), Audience::Model, Form::Model)
        .invoke(invocation, io)
        .await
        .unwrap();
    (code, out.text(), err.text())
}

fn catalog_of(skills: Vec<Skill>) -> Catalog {
    Catalog {
        skills,
        project_trusted: true,
        ..Catalog::default()
    }
}

/// The model is not told of a skill it may not load by way of the one that
/// took its name, nor of a held-back one that lost its name to another.
#[tokio::test]
async fn the_model_is_not_told_of_a_held_back_skill_through_the_shadowed_list() {
    let tmp = tempfile::tempdir().unwrap();
    let open = skill_on_disk(tmp.path(), "open", Scope::Project);
    let mut held = skill_on_disk(tmp.path(), "held", Scope::Project);
    held.model_invocable = false;
    let shadowed = |name: &str, model_invocable| Shadowed {
        name: name.to_owned(),
        scope: Scope::Global,
        dir: PathBuf::from(format!("/home/u/.claude/skills/{name}")),
        by: tmp.path().join(name),
        model_invocable,
    };
    let mut catalog = catalog_of(vec![open, held]);
    catalog.shadowed = vec![
        shadowed("open", true),
        // The winner is held back from the model, and so is its path.
        shadowed("held", true),
        // The one passed over is the held-back skill.
        shadowed("open", false),
    ];
    let (_, json, _) = run_as(Audience::Model, catalog.clone(), &["ls", "--json"]).await;
    let listing: serde_json::Value = serde_json::from_str(&json).unwrap();
    let said: Vec<(&str, &str)> = listing["shadowed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            (
                entry["name"].as_str().unwrap(),
                entry["path"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(said, [("open", "/home/u/.claude/skills/open")], "{json}");
    let (_, table, _) = run_as(Audience::Model, catalog.clone(), &["ls"]).await;
    assert!(table.contains("/home/u/.claude/skills/open "), "{table}");
    assert!(!table.contains("skills/held"), "{table}");

    // A person is told everything, as every other part of the listing is.
    let (_, json, _) = run_as(Audience::Person, catalog, &["ls", "--json"]).await;
    let listing: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(listing["shadowed"].as_array().unwrap().len(), 3, "{json}");
}

/// A model whose every shadowed entry is held back gets no heading for them.
#[tokio::test]
async fn the_model_gets_no_shadowed_heading_when_every_entry_is_hidden() {
    let tmp = tempfile::tempdir().unwrap();
    let mut held = skill_on_disk(tmp.path(), "held", Scope::Project);
    held.model_invocable = false;
    let mut catalog = catalog_of(vec![held]);
    catalog.shadowed = vec![Shadowed {
        name: "held".to_owned(),
        scope: Scope::Global,
        dir: PathBuf::from("/home/u/.claude/skills/held"),
        by: tmp.path().join("held"),
        model_invocable: true,
    }];
    let (_, table, _) = run_as(Audience::Model, catalog, &["ls"]).await;
    assert!(!table.contains("shadowed"), "{table}");
}

#[test]
fn the_model_summary_fits_the_index_and_names_the_load_command() {
    let spec = SkillCommand::new(Arc::default(), Audience::Model, Form::Model).spec();
    assert_eq!(spec.name, "skill");
    assert!(spec.summary_words() <= 60, "{}", spec.summary_words());
    assert!(
        spec.summary.contains("Load a skill's instructions"),
        "{}",
        spec.summary
    );
    assert!(spec.help.contains("usage: skill <name>"), "{}", spec.help);
    let cli = SkillCommand::new(Arc::default(), Audience::Person, Form::Cli).spec();
    assert!(
        cli.help.contains("usage: skill [ls] [--json]"),
        "{}",
        cli.help
    );
}

#[tokio::test]
async fn the_model_loads_a_skill_by_name() {
    let tmp = tempfile::tempdir().unwrap();
    let demo = skill_on_disk(tmp.path(), "demo", Scope::Global);
    let (code, out, err) = run_model(catalog_of(vec![demo.clone()]), &["demo"]).await;
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(
        out,
        format!("Body of demo.\n\nFull skill path: {}\n", demo.dir.display())
    );
}

#[tokio::test]
async fn the_model_command_takes_one_skill_name() {
    for argv in [&[][..], &["load", "demo"][..], &["demo", "extra"][..]] {
        let (code, out, err) = run_model(catalog_of(Vec::new()), argv).await;
        assert_eq!(code, 2, "{argv:?}");
        assert_eq!(out, "", "{argv:?}");
        assert!(err.ends_with("hint: run skill --help\n"), "{argv:?}: {err}");
    }
    let (code, _, err) = run_model(catalog_of(Vec::new()), &["missing"]).await;
    assert_eq!(code, 1);
    assert_eq!(
        err,
        "error: no skill named missing\nhint: servo skill ls lists the skills this session can load\n"
    );
}

#[tokio::test]
async fn the_model_is_refused_a_skill_only_the_user_may_run_by_name() {
    let tmp = tempfile::tempdir().unwrap();
    let (code, out, err) = run_model(limited(tmp.path()), &["user-only"]).await;
    assert_eq!(code, 1, "{out}");
    assert_eq!(
        err,
        "error: the skill user-only can only be run by the user\nhint: ask them to type /user-only\n"
    );
}

#[tokio::test]
async fn load_prints_the_skill() {
    let tmp = tempfile::tempdir().unwrap();
    let demo = skill_on_disk(tmp.path(), "demo", Scope::Global);
    let (code, out, err) = run(catalog_of(vec![demo.clone()]), &["load", "demo"]).await;
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(
        out,
        format!("Body of demo.\n\nFull skill path: {}\n", demo.dir.display())
    );
}

/// It is offered to a read-only session because a load only reads.
#[tokio::test]
async fn a_load_leaves_the_skill_directory_as_it_was() {
    let tmp = tempfile::tempdir().unwrap();
    let skill = skill_on_disk(tmp.path(), "deploy", Scope::Project);
    let file = skill.dir.join("SKILL.md");
    let before = (
        fs::metadata(&skill.dir).unwrap().modified().unwrap(),
        fs::metadata(&file).unwrap().modified().unwrap(),
    );
    let command = SkillCommand::new(
        Arc::new(catalog_of(vec![skill.clone()])),
        Audience::Model,
        Form::Model,
    );
    assert!(command.honors_read_only());

    let argv = vec!["deploy".to_owned()];
    let invocation = Invocation::new(argv, tmp.path().to_path_buf()).with_read_only(true);
    let io = CommandIo::new(Capture::default(), Capture::default());

    assert_eq!(command.invoke(invocation, io).await.unwrap(), 0);
    let after = (
        fs::metadata(&skill.dir).unwrap().modified().unwrap(),
        fs::metadata(&file).unwrap().modified().unwrap(),
    );
    assert_eq!(after, before);
}

#[tokio::test]
async fn loading_an_unknown_skill_fails_and_points_at_ls() {
    let (code, out, err) = run(catalog_of(Vec::new()), &["load", "nope"]).await;
    assert_eq!(code, 1);
    assert_eq!(out, "");
    assert_eq!(
        err,
        "error: no skill named nope\nhint: servo skill ls lists the skills this session can load\n"
    );
}

#[tokio::test]
async fn loading_a_skill_that_changed_for_the_worse_fails_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let demo = skill_on_disk(tmp.path(), "demo", Scope::Global);
    fs::write(demo.file(), "broken").unwrap();
    let (code, _, err) = run(catalog_of(vec![demo]), &["load", "demo"]).await;
    assert_eq!(code, 1);
    assert!(
        err.starts_with("error: the skill demo could not be loaded:"),
        "{err}"
    );
}

#[tokio::test]
async fn a_bad_call_is_a_usage_error() {
    for argv in [
        &["load"][..],
        &["load", "a", "b"],
        &["frobnicate"],
        &["ls", "extra"],
    ] {
        let (code, out, err) = run(catalog_of(Vec::new()), argv).await;
        assert_eq!(code, 2, "{argv:?}");
        assert_eq!(out, "");
        assert!(err.starts_with("error: "), "{err}");
        assert!(err.ends_with("hint: run servo skill --help\n"), "{err}");
    }
}

#[tokio::test]
async fn ls_is_the_default_and_aligns_its_columns() {
    let tmp = tempfile::tempdir().unwrap();
    let short = skill_on_disk(tmp.path(), "a", Scope::Project);
    let long = skill_on_disk(tmp.path(), "longer-name", Scope::Global);
    let (code, bare, _) = run(catalog_of(vec![short.clone(), long.clone()]), &[]).await;
    let (_, explicit, _) = run(catalog_of(vec![short.clone(), long.clone()]), &["ls"]).await;
    assert_eq!(code, 0);
    assert_eq!(bare, explicit);
    assert_eq!(
        bare,
        format!(
            "NAME         SCOPE    PATH\na            project  {}\nlonger-name  global   {}\n",
            short.dir.display(),
            long.dir.display()
        )
    );
}

#[tokio::test]
async fn ls_with_nothing_found_says_where_it_looked() {
    let mut catalog = catalog_of(Vec::new());
    catalog.searched = vec![PathBuf::from("/a/skills"), PathBuf::from("/b/skills")];
    let (_, out, _) = run(catalog, &["ls"]).await;
    assert_eq!(
        out,
        "no skills found\nsearched:\n- /a/skills\n- /b/skills\n"
    );
    let (_, out, _) = run(catalog_of(Vec::new()), &["ls"]).await;
    assert_eq!(out, "no skills found\nno directories are searched\n");
}

#[tokio::test]
async fn ls_reports_what_was_left_out_and_why() {
    let tmp = tempfile::tempdir().unwrap();
    let mut catalog = catalog_of(vec![skill_on_disk(tmp.path(), "demo", Scope::Project)]);
    catalog.shadowed = vec![Shadowed {
        name: "demo".to_owned(),
        scope: Scope::Global,
        dir: PathBuf::from("/home/u/.claude/skills/demo"),
        by: tmp.path().join("demo"),
        model_invocable: true,
    }];
    catalog.skipped = vec![Skipped {
        dir: PathBuf::from("/home/u/.agents/skills/bad"),
        problem: "name is missing or empty".to_owned(),
    }];
    catalog.withheld = Some(Withheld {
        root: PathBuf::from("/repo"),
        found: 3,
    });
    let (_, out, _) = run(catalog, &["ls"]).await;
    assert!(out.contains(&format!(
            "\nshadowed (an earlier skill has the name):\n- demo (global) /home/u/.claude/skills/demo is shadowed by {}\n",
            tmp.path().join("demo").display()
        )), "{out}");
    assert!(
        out.contains("\nskipped:\n- /home/u/.agents/skills/bad: name is missing or empty\n"),
        "{out}"
    );
    assert!(out.contains(
            "\nnot loaded: 3 project skill(s) under /repo, which is not trusted; run servo trust grant there to load them\n"
        ), "{out}");
}

#[tokio::test]
async fn ls_json_is_one_versioned_object() {
    let tmp = tempfile::tempdir().unwrap();
    let demo = skill_on_disk(tmp.path(), "demo", Scope::Project);
    let mut catalog = catalog_of(vec![demo.clone()]);
    catalog.skipped = vec![Skipped {
        dir: PathBuf::from("/x"),
        problem: "p".to_owned(),
    }];
    let (code, out, _) = run(catalog.clone(), &["ls", "--json"]).await;
    let (_, short, _) = run(catalog, &["--json"]).await;
    assert_eq!(code, 0);
    assert_eq!(out, short);
    assert!(
        out.ends_with('\n') && out.matches('\n').count() == 1,
        "one line"
    );
    let value: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        value,
        json!({
            "schema_version": 1,
            "project_trusted": true,
            "skills": [{
                "name": "demo",
                "description": "The demo skill.",
                "scope": "project",
                "path": demo.dir.to_string_lossy(),
                "argument_hint": null,
                "model_invocable": true,
                "user_invocable": true,
            }],
            "shadowed": [],
            "skipped": [{"path": "/x", "problem": "p"}],
        })
    );
}
/// A catalog with one skill of each kind of limit, each on disk.
fn limited(root: &Path) -> Catalog {
    let both = skill_on_disk(root, "both", Scope::Global);
    let user_only = Skill {
        model_invocable: false,
        ..skill_on_disk(root, "user-only", Scope::Global)
    };
    let model_only = Skill {
        user_invocable: false,
        ..skill_on_disk(root, "model-only", Scope::Global)
    };
    let neither = Skill {
        model_invocable: false,
        user_invocable: false,
        ..skill_on_disk(root, "neither", Scope::Global)
    };
    catalog_of(vec![both, model_only, neither, user_only])
}

#[tokio::test]
async fn a_person_is_listed_every_skill_with_who_may_invoke_it() {
    let tmp = tempfile::tempdir().unwrap();
    let (code, out, _) = run(limited(tmp.path()), &["ls"]).await;
    assert_eq!(code, 0);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 5, "{out}");
    assert!(
        !lines[1].contains('('),
        "invocable by both says nothing: {out}"
    );
    assert!(lines[2].ends_with("  (model only)"), "{out}");
    assert!(lines[3].ends_with("  (neither)"), "{out}");
    assert!(lines[4].ends_with("  (user only)"), "{out}");
}

#[tokio::test]
async fn the_model_is_listed_only_the_skills_it_may_load_and_is_not_told_why_others_are_not() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, out, _) = run_as(Audience::Model, limited(tmp.path()), &["ls"]).await;
    let names: Vec<&str> = out
        .lines()
        .skip(1)
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    assert_eq!(names, ["both", "model-only"], "{out}");
    assert!(!out.contains('('), "{out}");

    let (_, json, _) = run_as(Audience::Model, limited(tmp.path()), &["ls", "--json"]).await;
    let value: Value = serde_json::from_str(&json).unwrap();
    let listed: Vec<&str> = value["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|skill| skill["name"].as_str().unwrap())
        .collect();
    assert_eq!(listed, ["both", "model-only"]);
    assert_eq!(value["skills"][1]["user_invocable"], false);
}

#[tokio::test]
async fn a_model_with_nothing_it_may_load_finds_no_skills() {
    let tmp = tempfile::tempdir().unwrap();
    let hidden = Skill {
        model_invocable: false,
        ..skill_on_disk(tmp.path(), "hidden", Scope::Global)
    };
    let (_, out, _) = run_as(Audience::Model, catalog_of(vec![hidden]), &["ls"]).await;
    assert!(out.starts_with("no skills found\n"), "{out}");
}

#[tokio::test]
async fn the_model_is_refused_a_skill_only_the_user_may_run_and_told_how_to_ask() {
    let tmp = tempfile::tempdir().unwrap();
    let (code, out, err) =
        run_as(Audience::Model, limited(tmp.path()), &["load", "user-only"]).await;
    assert_eq!(code, 1);
    assert_eq!(out, "", "nothing of the skill is printed");
    assert_eq!(
        err,
        "error: the skill user-only can only be run by the user\nhint: ask them to type /user-only\n"
    );
}

#[tokio::test]
async fn a_skill_nobody_may_invoke_is_not_available_to_the_model() {
    let tmp = tempfile::tempdir().unwrap();
    let (code, out, err) = run_as(Audience::Model, limited(tmp.path()), &["load", "neither"]).await;
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(
        err.starts_with("error: the skill neither is not available to the model\n"),
        "{err}"
    );
    assert!(
        !err.contains("/neither"),
        "there is no slash command to point at: {err}"
    );
}

#[tokio::test]
async fn the_model_still_loads_a_skill_only_it_may_invoke() {
    let tmp = tempfile::tempdir().unwrap();
    let (code, out, _) = run_as(
        Audience::Model,
        limited(tmp.path()),
        &["load", "model-only"],
    )
    .await;
    assert_eq!(code, 0);
    assert!(out.starts_with("Body of model-only."), "{out}");
}

#[tokio::test]
async fn a_person_loads_a_skill_the_model_may_not() {
    let tmp = tempfile::tempdir().unwrap();
    for name in ["user-only", "neither"] {
        let (code, out, err) = run(limited(tmp.path()), &["load", name]).await;
        assert_eq!((code, err.as_str()), (0, ""), "{name}");
        assert!(
            out.starts_with(&format!("Body of {name}.")),
            "{name}: {out}"
        );
    }
}

#[tokio::test]
async fn the_listing_carries_the_argument_hint() {
    let tmp = tempfile::tempdir().unwrap();
    let hinted = Skill {
        argument_hint: Some("[issue-number]".to_owned()),
        ..skill_on_disk(tmp.path(), "fix", Scope::Project)
    };
    let (_, json, _) = run(catalog_of(vec![hinted]), &["ls", "--json"]).await;
    let value: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["skills"][0]["argument_hint"], "[issue-number]");
}

#[tokio::test]
async fn every_form_only_touches_the_session() {
    let tmp = tempfile::tempdir().unwrap();
    let catalog = Arc::new(catalog_of(vec![skill_on_disk(
        tmp.path(),
        "deploy",
        Scope::Project,
    )]));
    for (form, lines) in [
        (
            Form::Model,
            vec![
                vec!["deploy"],
                vec!["--help"],
                // Refused when it runs, which prints an error and changes nothing.
                vec![],
                vec!["nothing"],
                vec!["deploy", "extra"],
            ],
        ),
        (
            Form::Cli,
            vec![
                vec![],
                vec!["ls"],
                vec!["ls", "--json"],
                vec!["--json"],
                vec!["load", "deploy"],
                vec!["--help"],
                vec!["load"],
                vec!["load", "nothing"],
                vec!["bogus"],
            ],
        ),
    ] {
        let command = SkillCommand::new(Arc::clone(&catalog), Audience::Model, form);
        for argv in lines {
            let words: Vec<String> = argv.iter().map(|word| (*word).to_owned()).collect();
            assert_eq!(
                command.effect(&words).await,
                CommandEffect::Session,
                "{form:?} {argv:?}"
            );
            assert_eq!(command.starts(&words), None, "{form:?} {argv:?}");
        }
    }
}

/// Only a person runs the commands that are files, so only they are told of one that lost.
#[tokio::test]
async fn a_command_file_that_is_left_out_is_told_to_a_person_alone() {
    let mut catalog = catalog_of(Vec::new());
    catalog.commands.shadowed = vec![Shadowed {
        name: "ship".to_owned(),
        scope: Scope::Project,
        dir: PathBuf::from("/p/.claude/commands/ship.md"),
        by: PathBuf::from("/p/.claude/skills/ship"),
        model_invocable: false,
    }];
    catalog.commands.skipped = vec![Skipped {
        dir: PathBuf::from("/p/.claude/commands/2.md"),
        problem: "p".to_owned(),
    }];
    let (_, person, _) = run_as(Audience::Person, catalog.clone(), &["ls"]).await;
    assert!(
        person.contains(
            "- ship (project) /p/.claude/commands/ship.md is shadowed by /p/.claude/skills/ship\n"
        ),
        "{person}"
    );
    assert!(
        person.contains("- /p/.claude/commands/2.md: p\n"),
        "{person}"
    );
    for args in [&["ls"][..], &["ls", "--json"]] {
        let (_, model, _) = run_as(Audience::Model, catalog.clone(), args).await;
        assert!(!model.contains("commands"), "{model}");
    }
}

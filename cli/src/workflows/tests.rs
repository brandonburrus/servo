use std::fs;
use std::path::Path;

use serde_json::json;
use servo_agent_core::PluginSettings;

use super::*;
use crate::app::host_context;

fn write(at: &Path, text: &str) {
    fs::create_dir_all(at.parent().expect("it is in a folder")).expect("a folder");
    fs::write(at, text).expect("a file");
}

/// A project that has the workflow `fix` with a skill of its own, and a home with a skill
/// and an agent for every project.
fn tree() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("a folder");
    let at = dir.path();
    write(&at.join("repo/.git/HEAD"), "");
    let workflow = at.join("repo/.servo/workflows/fix");
    write(&workflow.join("WORKFLOW.md"), "---\nname: fix\n---\n");
    for (at, text) in [
        (workflow.join("skills/count/SKILL.md"), "Count the lines."),
        (at.join("servo/skills/tidy/SKILL.md"), "Leave no crumbs."),
    ] {
        let name = at.parent().and_then(Path::file_name).expect("a name");
        let name = name.to_str().expect("UTF-8");
        write(
            &at,
            &format!("---\nname: {name}\ndescription: What it does\n---\n{text}\n"),
        );
    }
    write(
        &at.join("servo/agents/judge.md"),
        "---\nname: judge\ndescription: Judges\n---\nBe strict.\n",
    );
    dir
}

fn supported(dir: &Path, settings: serde_json::Value) -> WorkflowSupport {
    let settings: PluginSettings = serde_json::from_value(settings).expect("settings");
    let sources = Sources::new(dir.join("repo"))
        .with_env("HOME", dir.join("home").to_str().expect("UTF-8"))
        .with_env("SERVO_HOME", dir.join("servo").to_str().expect("UTF-8"));
    support(&settings, &host_context(&sources), &sources)
}

fn step(dir: &Path, skills: &[&str]) -> StepAgent {
    let mut step = StepAgent::new();
    step.folder = Some(dir.join("repo/.servo/workflows/fix"));
    step.skills = skills.iter().map(|&name| name.to_owned()).collect();
    step
}

#[tokio::test]
async fn a_skill_of_the_workflow_is_read_and_another_is_named() {
    let dir = tree();
    let host = supported(dir.path(), json!({}));
    let mut wanted = step(dir.path(), &["count", "tidy"]);
    wanted.definition = Some("judge".to_owned());
    let spec = host.agent(&wanted).await.expect("a step");
    assert_eq!(spec.skills, ["tidy"]);
    let told = spec.instructions.expect("instructions");
    assert!(told.contains("Count the lines."), "{told}");
    assert!(told.contains("Be strict."), "{told}");
    assert!(!told.contains("crumbs"), "{told}");
}

#[tokio::test]
async fn a_skill_or_a_definition_that_there_is_none_of_is_named() {
    let dir = tree();
    let host = supported(dir.path(), json!({}));
    let refused = host.agent(&step(dir.path(), &["sweep"])).await;
    let refused = refused.expect_err("there is no such skill");
    assert!(refused.message().contains("no skill is called sweep"));
    let mut wanted = step(dir.path(), &[]);
    wanted.definition = Some("nobody".to_owned());
    let refused = host.agent(&wanted).await;
    let refused = refused.expect_err("there is no such agent");
    assert!(refused.message().contains("nobody"), "{refused:?}");
}

#[tokio::test]
async fn a_plugin_that_is_off_is_named_only_when_a_step_needs_it() {
    let dir = tree();
    let host = supported(dir.path(), json!({"skills": {"disabled": true}}));
    host.agent(&step(dir.path(), &[]))
        .await
        .expect("it needs no skill");
    let refused = host.agent(&step(dir.path(), &["tidy"])).await;
    let refused = refused.expect_err("skills are off");
    assert!(refused.message().contains("the skills plugin is off"));

    let host = supported(dir.path(), json!({"agents": {"disabled": true}}));
    let refused = host.agent(&step(dir.path(), &[])).await;
    let refused = refused.expect_err("agents are off");
    assert!(refused.message().contains("the agents plugin is off"));
    assert_eq!(host.at_once(), 1);
}

#[test]
fn trust_in_one_is_kept_for_the_next_session() {
    let dir = tree();
    let sources = Sources::new(dir.path().join("repo")).with_env(
        "SERVO_HOME",
        dir.path().join("servo").to_str().expect("UTF-8"),
    );
    let store = TrustStore::for_env(&sources.env).expect("a store");
    fs::remove_dir_all(dir.path().join("repo/.servo/workflows")).expect("it was there");
    let empty = ProjectContent::resolve(&sources.cwd).expect("a project");
    store.grant(&empty).expect("it is trusted");
    write(
        &dir.path().join("repo/.servo/workflows/fix/WORKFLOW.md"),
        "---\nname: fix\n---\n",
    );

    let host = supported(dir.path(), json!({}));
    assert!(!host.is_trusted("fix"));
    let refused = host.trust("other").expect_err("there is no other");
    assert!(refused.message().contains("other"), "{refused:?}");
    host.trust("fix").expect("it is trusted");
    assert!(host.is_trusted("fix"));
    assert!(supported(dir.path(), json!({})).is_trusted("fix"));
}

#[test]
fn the_files_that_a_step_is_made_from_are_named() {
    let dir = tree();
    let at = dir.path();
    write(
        &at.join("servo/agents/judge.md"),
        "---\nname: judge\ndescription: Judges\nskills: [tidy]\n---\nBe strict.\n",
    );
    let host = supported(at, json!({}));
    let mut wanted = step(at, &["count", "sweep"]);
    wanted.definition = Some("judge".to_owned());
    let files = host.files(&wanted);
    let below = files
        .iter()
        .map(|file| file.strip_prefix(at).expect("here"));
    assert_eq!(
        below.collect::<Vec<_>>(),
        [
            Path::new("servo/agents/judge.md"),
            Path::new("servo/skills/tidy/SKILL.md"),
            Path::new("repo/.servo/workflows/fix/skills/count/SKILL.md"),
        ]
    );
    assert!(host.files(&step(at, &[])).is_empty());
}

#[test]
fn the_sandbox_is_turned_on_in_the_owners_own_config() {
    let dir = tree();
    let at = dir.path().join("servo/config.json");
    write(&at, r#"{"sandbox": {"mode": "none"}}"#);
    let host = supported(dir.path(), json!({}));
    let done = host.turn_sandbox_on();
    let config = fs::read_to_string(&at).expect("the config");
    let config: serde_json::Value = serde_json::from_str(&config).expect("JSON");
    let mode = config["sandbox"]["mode"].as_str().expect("a mode");
    match host.sandbox() {
        Some(sandbox) => {
            done.expect("it is written");
            assert_eq!(mode, sandbox);
        }
        None => {
            done.expect_err("there is none to turn on");
            assert_eq!(mode, "none");
        }
    }
    assert!(!dir.path().join("repo/.servo/servo.json").exists());
}

fn logged(news: &WorkflowNews) -> EventPayload {
    let (kind, data) = news.event();
    EventPayload::PluginEvent {
        plugin: "workflows".to_owned(),
        kind,
        data,
    }
}

fn turn() -> EventPayload {
    EventPayload::TurnStarted {
        turn_id: servo_agent_plugin_sdk::TurnId::new("turn-1"),
    }
}

/// What a run comes to after each of `events`.
fn failures(events: &[EventPayload]) -> Vec<Option<String>> {
    let mut begun = Begun::default();
    let told = events.iter().map(|event| {
        begun.follow(event);
        begun.failure()
    });
    told.collect()
}

#[test]
fn a_run_that_began_with_a_workflow_fails_until_that_has_finished() {
    let unfinished = |why: &str| Some(format!("the workflow fix did not finish{why}"));
    let events = [
        WorkflowNews::started("fix", 1, vec!["Test".to_owned()]),
        WorkflowNews::step_failed("fix", 1, "Test", None, "it exited with 1"),
        WorkflowNews::repaired(
            "fix",
            1,
            "Test",
            servo_agent_plugin_sdk::WorkflowRepair::Redo,
        ),
        WorkflowNews::paused("fix", 1, WorkflowState::Limited, "3 of 3 requests"),
        WorkflowNews::resumed("fix", 1, true),
        WorkflowNews::ended("fix", 1, WorkflowState::Stopped, 9),
        WorkflowNews::ended("fix", 1, WorkflowState::Finished, 9),
    ];
    let events: Vec<EventPayload> = events.iter().map(logged).collect();
    assert_eq!(
        failures(&events),
        [
            unfinished(""),
            unfinished(": Test: it exited with 1"),
            unfinished(""),
            unfinished(": 3 of 3 requests"),
            unfinished(""),
            unfinished(""),
            None,
        ]
    );
}

/// The model may start one in a run that was given a message, and that run did what it was for.
#[test]
fn a_workflow_that_the_model_started_does_not_fail_the_run() {
    let started = logged(&WorkflowNews::started("fix", 1, Vec::new()));
    assert_eq!(failures(&[turn(), started.clone()]), [None, None]);

    let mut known = Begun::known();
    assert_eq!(known.unfinished(), None);
    known.follow(&turn());
    known.follow(&started);
    assert_eq!(known.unfinished(), Some("fix"));
}

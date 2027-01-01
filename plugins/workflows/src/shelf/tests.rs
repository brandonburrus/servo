use std::sync::Arc;

use servo_agent_plugin_sdk::SessionRef as _;

use super::*;
use crate::testing::{Reply, Stage};

const REVIEW: &str = "\
---
name: review
description: Review a change
inputs:
  files (list): The files to read
  goal (text, optional): What it is for
limits: { cost: 2, time: 1h }
---

# Each
- for each: file in files

## Look

Look at {{file}}.

## Count
- run: wc -l notes.md

# Report

Write it down.
";

fn write(shelf: &Path, name: &str, text: &str) {
    fs::create_dir_all(shelf.join(name)).unwrap();
    fs::write(shelf.join(name).join("WORKFLOW.md"), text).unwrap();
}

fn host(root: &Path, trusted: bool) -> HostContext {
    HostContext::new()
        .with_servo_home(root.join("home"))
        .with_project(root.join("project"), trusted)
}

#[test]
fn a_shelf_has_the_owners_own_apart_from_the_projects() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let project = root.join("project/.servo/workflows");
    write(&project, "review", REVIEW);
    write(&project, "odd", "---\nname: odd\n---\n");
    write(&root.join("home/workflows"), "review", REVIEW);
    write(&root.join("home/workflows"), "mine", REVIEW);
    let runs = Runs::default();

    let shelf = Shelf::of(&host(&root, true));
    let own = shelf.own(&runs);
    assert_eq!(own.len(), 2);
    let own = [&own[1]];
    assert_eq!(own[0].about, "Review a change");
    assert_eq!(own[0].steps, ["Look", "Count", "Report"]);
    assert_eq!(own[0].limits.cost_micros, Some(2_000_000));
    let inputs: Vec<_> = own[0]
        .inputs
        .iter()
        .map(|it| (&*it.name, it.optional))
        .collect();
    assert_eq!(inputs, [("files", false), ("goal", true)]);

    let theirs = shelf.of_project(&runs);
    let names: Vec<_> = theirs
        .iter()
        .map(|it| (&*it.name, it.trouble.is_some()))
        .collect();
    assert_eq!(names, [("odd", true), ("review", false)]);
    assert_eq!(theirs[1].folder, ".servo/workflows/review");

    let detail = shelf.read("review", true, &runs).unwrap();
    assert_eq!(detail.plan.len(), 4);
    assert_eq!(detail.files[0].name, "WORKFLOW.md");
    assert_eq!(detail.files[0].text.as_deref(), Some(REVIEW));
    // A session in the project has those of the owner as well.
    assert!(shelf.read("mine", true, &runs).is_ok());
    assert!(shelf.read("nothing", true, &runs).is_err());
    assert!(shelf.read("../project", false, &runs).is_err());

    let untrusted = Shelf::of(&host(&root, false));
    assert!(untrusted.of_project(&runs).is_empty());
    let read = untrusted.read("review", true, &runs).unwrap();
    assert!(!read.workflow.folder.starts_with(".servo"), "{read:?}");
}

#[tokio::test]
async fn the_runs_of_every_session_are_found_by_their_workflow() {
    let text = REVIEW
        .replace("name: review", "name: tell")
        .replace("files (list)", "files (list, optional)");
    let stage: Arc<Stage> = Stage::new("tell", &text, |_, _| Reply::Says("Done."));
    let (code, said) = stage.workflow(&["start", "tell"]).await;
    assert_eq!(code, 0, "{said}");
    let live = crate::live::of(stage.as_ref()).expect("a run");
    let from = live.moment().stored.from.expect("where it was");
    let state = stage.plugin_dir(ID).expect("a folder");

    // As a session's own folder has it.
    let home = tempfile::tempdir().unwrap();
    let of = home
        .path()
        .join(SESSIONS_DIR)
        .join("sess_1")
        .join(PLUGIN_STATE_DIR);
    fs::create_dir_all(&of).unwrap();
    std::os::unix::fs::symlink(&state, of.join(ID)).unwrap();
    fs::create_dir_all(home.path().join(SESSIONS_DIR).join("sess_2")).unwrap();
    let runs = Runs::of(home.path());
    let found = runs.at(&from);
    assert_eq!(found.len(), 1, "{runs:?}");
    assert_eq!(found[0].session.as_str(), "sess_1");
    assert!(runs.at(Path::new("/elsewhere")).is_empty());
}

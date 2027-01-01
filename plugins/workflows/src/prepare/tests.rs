use std::sync::Arc;

use servo_agent_plugin_sdk::WorkflowState;

use super::*;
use crate::live::of;
use crate::testing::{Reply, Stage, write};

const TEXT: &str = "---\nname: one\ndescription: x\nsetup: build.py\n---\n\
                    # Read\n- outputs: found (text)\n- run: read.py\n# End\nSaw {{Read.found}}.\n";

/// Counts the times that it ran, in the prepared folder and beside it.
const BUILD: &str = "import os, pathlib\n\
    pathlib.Path('built').write_text('built in ' + os.path.basename(os.getcwd()))\n\
    with open(os.environ['COUNT'] if 'COUNT' in os.environ else '../count', 'a') as f: f.write('x')\n\
    print('building')\n";

const READ: &str = "import json, pathlib\n\
    at = pathlib.Path(__file__).parent.parent / 'built'\n\
    print(json.dumps({'found': at.read_text()}))\n";

fn stage(build: &str) -> Arc<Stage> {
    let stage = Stage::new("one", TEXT, |_, _| Reply::Says("Done."));
    let scripts = stage.path("project/.servo/workflows/one/scripts");
    write(&scripts.join("build.py"), build);
    write(&scripts.join("read.py"), READ);
    stage
}

/// The prepared folders that are complete, and how often each was built.
fn shelf(stage: &Stage) -> Vec<String> {
    let entries = fs::read_dir(stage.path("home/cache/workflows"));
    let entries = entries.into_iter().flatten().flatten();
    let done = entries.filter_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        let count = entry.path().with_file_name(name.strip_suffix(".done")?);
        fs::read_to_string(count.join("count")).ok()
    });
    done.collect()
}

async fn started(stage: &Stage) {
    let (code, said) = stage.workflow(&["start", "one"]).await;
    assert_eq!(code, 0, "{said}");
}

#[tokio::test]
async fn a_setup_runs_once_for_the_same_files() {
    let stage = stage(BUILD);
    for _ in 0..2 {
        started(&stage).await;
        stage.stands(WorkflowState::Finished).await;
        *stage.heard.state.lock().unwrap() = None;
    }
    assert_eq!(shelf(&stage), ["x"]);
    let tasks = stage.tasks();
    assert!(tasks[0].1.contains("\nbuilt in files\n"), "{tasks:?}");
    assert_eq!(tasks.len(), 2);
    // Nothing of it is in the project or in the run.
    assert!(!stage.path("project/.servo/workflows/one/built").exists());

    // Another file, another folder.
    let at = stage.path("project/.servo/workflows/one/notes.md");
    write(&at, "Something else.");
    started(&stage).await;
    stage.stands(WorkflowState::Finished).await;
    assert_eq!(shelf(&stage), ["x", "x"]);
}

#[tokio::test]
async fn a_setup_that_fails_ends_the_run_before_its_first_step() {
    let stage = stage("import sys\nprint('no compiler')\nsys.exit(3)\n");
    started(&stage).await;
    stage.stands(WorkflowState::Failed).await;
    let moment = of(stage.as_ref()).expect("a run").moment();
    assert_eq!(
        moment.run.reason(),
        Some("the setup of one exited with code 3")
    );
    assert!(moment.stored.steps.is_empty() && stage.tasks().is_empty());
    let news = stage.news().remove(0);
    assert_eq!(news.words.as_deref(), Some("no compiler"));
    assert_eq!(shelf(&stage), [""; 0]);
    let left = fs::read_dir(stage.path("home/cache/workflows")).unwrap();
    assert_eq!(left.count(), 0);
}

#[tokio::test]
async fn a_run_that_is_cut_off_in_its_setup_prepares_again() {
    let stage = stage("import time\ntime.sleep(60)\n");
    started(&stage).await;
    stage.stands(WorkflowState::Running).await;
    let (_, shown) = stage.workflow(&["show"]).await;
    assert!(shown.contains("its setup runs"), "{shown}");
    stage.reopen().await;
    let (code, said) = stage.workflow(&["resume"]).await;
    assert_eq!(code, 0, "{said}");
    stage.stands(WorkflowState::Running).await;
    let (code, said) = stage.workflow(&["stop"]).await;
    assert_eq!(code, 0, "{said}");
    stage.stands(WorkflowState::Stopped).await;
    assert_eq!(shelf(&stage), [""; 0]);
}

#[tokio::test]
async fn a_change_is_prepared_before_the_run_goes_by_it() {
    let text = TEXT.replace("run: read.py", "run: sleep 60");
    let stage = Stage::new("one", &text, |_, _| Reply::Says("Done."));
    let scripts = stage.path("project/.servo/workflows/one/scripts");
    write(&scripts.join("build.py"), BUILD);
    started(&stage).await;
    stage.stands(WorkflowState::Running).await;
    let edited = stage.path("session/tmp/runs/1/one/scripts/build.py");
    write(&edited, "print('broken')\nraise SystemExit(1)\n");
    let (code, said) = stage.workflow(&["change"]).await;
    assert_eq!(code, 2, "{said}");
    assert!(
        said.contains("the setup of one exited with code 1") && said.contains("broken"),
        "{said}"
    );
    let moment = of(stage.as_ref()).expect("a run").moment();
    assert_eq!(moment.stored.copy, 0);
    write(&edited, &BUILD.replace("built in", "made in"));
    let (code, said) = stage.workflow(&["change"]).await;
    assert_eq!(code, 0, "{said}");
    assert_eq!(shelf(&stage).len(), 2);
    stage.workflow(&["stop"]).await;
}

#[tokio::test]
async fn it_is_set_up_ahead_of_its_start() {
    let stage = stage(BUILD);
    let cancel = CancellationToken::new();
    let set_up = || stage.workflows.set_up("one", stage.as_ref(), &cancel);
    let (first, second) = tokio::join!(set_up(), set_up());
    // One waited for the other.
    let mut said = [first.unwrap(), second.unwrap()];
    said.sort();
    assert_eq!(
        said,
        ["building\none is prepared.", "one is prepared already."]
    );
    started(&stage).await;
    stage.stands(WorkflowState::Finished).await;
    assert_eq!(shelf(&stage), ["x"]);
}

#[test]
fn a_folder_that_nothing_uses_is_removed() {
    let home = tempfile::tempdir().unwrap();
    let shelf = Shelf::open(home.path()).unwrap();
    let from = home.path().join("from");
    write(&from.join("WORKFLOW.md"), "x");
    for name in ["old", "new"] {
        shelf.anew(name, &from).unwrap();
        assert_eq!(shelf.ready(name), None);
        shelf.finish(name).unwrap();
        assert!(shelf.ready(name).unwrap().join("WORKFLOW.md").is_file());
    }
    let long_ago = SystemTime::now() - KEPT_FOR - Duration::from_secs(60);
    let mark = File::options().write(true).open(shelf.mark("old")).unwrap();
    mark.set_times(FileTimes::new().set_modified(long_ago))
        .unwrap();
    // One that was never completed has no mark.
    for name in ["half", "at-work"] {
        shelf.anew(name, &from).unwrap();
    }
    let half = File::open(shelf.0.join("half")).unwrap();
    half.set_times(FileTimes::new().set_modified(long_ago))
        .unwrap();
    shelf.sweep();
    assert!(!shelf.0.join("half").exists());
    assert!(shelf.0.join("at-work").exists());
    assert_eq!(shelf.ready("old"), None);
    assert!(!shelf.0.join("old").exists());
    assert!(shelf.ready("new").is_some());
}

#[test]
fn a_digest_is_of_every_file_with_its_path() {
    let root = tempfile::tempdir().unwrap();
    let of = |files: &[(&str, &str)]| {
        let at = root.path().join(files.len().to_string()).join(files[0].0);
        fs::remove_dir_all(&at).ok();
        for (name, text) in files {
            write(&at.join(name), text);
        }
        digest(&at).unwrap()
    };
    let same = of(&[("a", "1"), ("b/c", "2")]);
    assert_eq!(same, of(&[("a", "1"), ("b/c", "2")]));
    assert_ne!(same, of(&[("a", "1"), ("b/d", "2")]));
    assert_ne!(same, of(&[("a", "12"), ("b/c", "")]));
    assert_ne!(same, of(&[("a", "1")]));
}

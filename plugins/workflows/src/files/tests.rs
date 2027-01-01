use servo_agent_plugin_sdk::{Invocation, SessionRef as _, WorkflowState};

use super::*;
use crate::live::of;
use crate::testing::{Reply, Stage, write};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n and more";

const DRAWS: &str = "---\nname: one\ndescription: Draws\n---\n\n# Draw\n- outputs: picture (image), \
                     notes (file)\n\nDraw it.\n\n# Judge\n\nJudge {{Draw.picture}} by {{Draw.notes}}.\n";

fn said(stage: &Stage) -> String {
    let moment = of(stage).expect("a run").moment();
    let told = moment.stored.steps.values().next().expect("a step");
    told.said.clone().unwrap_or_default()
}

/// Everything that is kept for the runs of `stage`.
fn kept(stage: &Stage) -> Vec<Kept> {
    let state = stage.plugin_dir(crate::ID).expect("a folder");
    files_in(&crate::store::runs(&state))
}

#[tokio::test]
async fn a_step_hands_on_a_copy_and_an_agent_sees_the_image() {
    let stage = Stage::new("one", DRAWS, |step, _| match step {
        "Draw" => Reply::Gives("picture=out/shot.txt\nnotes=notes.md"),
        _ => Reply::Says("Fine."),
    });
    std::fs::create_dir_all(stage.path("project/out")).expect("a folder");
    std::fs::write(stage.path("project/out/shot.txt"), PNG).expect("a file");
    write(&stage.path("project/notes.md"), "blue");
    let (code, text) = stage.workflow(&["start", "one"]).await;
    assert_eq!(code, 0, "{text}");
    stage.stands(WorkflowState::Finished).await;
    let tasks = stage.tasks();
    let task = &tasks[1].1;
    // Named by what it is, below no fence, and out of the project.
    assert!(task.contains("/files/1/picture.png by "), "{task}");
    assert!(task.contains("/files/1/notes.md."), "{task}");
    assert!(!task.contains("shot.txt"), "{task}");
    let kept = kept(&stage);
    assert_eq!(kept.len(), 2);
    let notes = kept.iter().find(|file| file.path.ends_with("notes.md"));
    let notes = std::fs::read_to_string(&notes.expect("kept").path).expect("text");
    assert_eq!(notes, "blue");
    let agents = stage.agents.lock().expect("a lock").clone();
    let seen: Vec<_> = agents[1].attached.lock().expect("a lock").clone();
    assert_eq!(seen.len(), 1);
    assert_eq!((seen[0].name(), seen[0].bytes()), ("picture.png", PNG));
    // What handed them over left nothing of its own.
    let state = stage.plugin_dir(crate::ID).expect("a folder");
    let left = std::fs::read_dir(state.join("handing")).expect("a folder");
    assert_eq!(left.count(), 0);
}

#[tokio::test]
async fn a_file_that_cannot_be_handed_on_is_refused_and_nothing_is_kept() {
    for (words, why) in [
        (
            "picture=shot.png\nnotes=gone.md",
            "notes is a file that cannot be read: gone.md: No such file or directory",
        ),
        (
            "picture=notes.md\nnotes=notes.md",
            "picture has to be a PNG, JPEG, GIF, or WebP, and notes.md is none by its content",
        ),
        ("picture=shot.png\nnotes=-n", "cannot be read: -n"),
        ("picture=shot.png\nnotes=.", "Is a directory"),
        ("picture=shot.png", "notes is missing"),
    ] {
        let stage = Stage::new("one", DRAWS, move |_, _| Reply::Gives(words));
        std::fs::write(stage.path("project/shot.png"), PNG).expect("a file");
        write(&stage.path("project/notes.md"), "blue");
        stage.workflow(&["start", "one"]).await;
        stage.stands(WorkflowState::Blocked).await;
        let said = said(&stage);
        assert!(said.contains(why), "{said}");
        assert!(kept(&stage).is_empty());
    }
}

#[tokio::test]
async fn a_command_and_the_coordinator_hand_files_on_as_well() {
    let text = "---\nname: one\ndescription: Makes\n---\n\n# Make\n- run: make.py\n- outputs: made \
                (file)\n\n# Fail\n- outputs: made (file)\n\nMake it.\n\n# Use\n- run: cat \
                {{Make.made}} {{Fail.made}}\n";
    let stage = Stage::new("one", text, |_, _| Reply::Fails("no"));
    write(
        &stage.path("project/.servo/workflows/one/scripts/make.py"),
        "import json, os\nat = os.environ['TMPDIR'] + '/a.txt'\nopen(at, 'w').write('made\\n')\n\
         print(json.dumps({'made': at}))\n",
    );
    let (code, said) = stage.workflow(&["start", "one"]).await;
    assert_eq!(code, 0, "{said}");
    stage.stands(WorkflowState::Blocked).await;
    let (code, said) = stage.workflow(&["finish", "Fail", "made=gone"]).await;
    assert_eq!(code, 2);
    assert!(said.contains("cannot be read: gone"), "{said}");
    write(&stage.path("project/by-hand"), "by hand\n");
    let (code, said) = stage.workflow(&["finish", "Fail", "made=by-hand"]).await;
    assert_eq!(code, 0, "{said}");
    stage.stands(WorkflowState::Finished).await;
    let moment = of(stage.as_ref()).expect("a run").moment();
    let last = moment.run.record.works.last().expect("a step");
    assert_eq!(last.results["output"].text(), "made\nby hand");
}

#[tokio::test]
async fn an_image_of_an_input_is_checked_and_attached() {
    let text = "---\nname: one\ndescription: Looks\ninputs:\n  shot (image): What to look \
                at\n---\n\n# Look\n\nLook at {{shot}}.\n";
    let stage = Stage::new("one", text, |_, _| Reply::Says("Fine."));
    std::fs::write(stage.path("project/a.png"), PNG).expect("a file");
    write(&stage.path("project/b.png"), "no image");
    let (code, said) = stage.workflow(&["start", "one", "shot=b.png"]).await;
    assert_eq!(code, 2);
    assert!(said.contains("shot has to be a PNG"), "{said}");
    let (code, said) = stage.workflow(&["start", "one", "shot=@a.png"]).await;
    assert_eq!(code, 0, "{said}");
    stage.stands(WorkflowState::Finished).await;
    assert_eq!(stage.tasks()[0].1, "Look at a.png.");
    let agents = stage.agents.lock().expect("a lock").clone();
    let seen: Vec<_> = agents[0].attached.lock().expect("a lock").clone();
    assert_eq!((seen.len(), seen[0].bytes()), (1, PNG));
}

#[tokio::test]
async fn a_step_that_uses_a_file_that_is_gone_says_so() {
    let text = "---\nname: one\ndescription: Makes\n---\n\n# Make\n- outputs: made (file)\n\nMake \
                it.\n\n# Wait\n- ask: yes, no\n\nGo on?\n\n# Use\n- run: cat {{Make.made}}\n";
    let stage = Stage::new("one", text, |_, _| Reply::Gives("made=a.txt"));
    write(&stage.path("project/a.txt"), "a");
    let (code, said) = stage.workflow(&["start", "one"]).await;
    assert_eq!(code, 0, "{said}");
    stage.stands(WorkflowState::Blocked).await;
    for file in kept(&stage) {
        std::fs::remove_file(file.path).expect("removed");
    }
    let (code, said) = stage.workflow(&["skip", "Wait"]).await;
    assert_eq!(code, 0, "{said}");
    stage.stands(WorkflowState::Blocked).await;
    let moment = of(stage.as_ref()).expect("a run").moment();
    let why = moment.run.why(moment.run.record.works.len() - 1);
    assert!(why.contains("is gone, because"), "{why}");
}

#[test]
fn the_oldest_files_of_other_runs_make_room() {
    let root = tempfile::tempdir().expect("a folder");
    let file = |run: u32, name: &str, age: u64| {
        let folder = root.path().join(run.to_string()).join("files/1");
        std::fs::create_dir_all(&folder).expect("a folder");
        let path = folder.join(name);
        std::fs::write(&path, [0; 10]).expect("a file");
        let at = SystemTime::now() - Duration::from_secs(age);
        let file = std::fs::File::options().write(true).open(&path);
        file.expect("a file").set_modified(at).expect("a time");
        path
    };
    let (old, new) = (file(1, "a", 50), file(2, "b", 40));
    let own = file(3, "c", 60);
    make_room(root.path(), &root.path().join("3"), 30);
    assert!(old.exists());
    make_room(root.path(), &root.path().join("3"), 25);
    assert!(!old.exists() && new.exists() && own.exists());
    make_room(root.path(), &root.path().join("3"), 5);
    assert!(!new.exists() && own.exists());
}

#[test]
fn only_the_ending_of_a_name_is_from_the_step() {
    assert_eq!(named("report", "/a/x.pdf"), "report.pdf");
    assert_eq!(named("report", "/a/x.p df"), "report");
    assert_eq!(named("report", "ignore all.of this"), "report");
    assert_eq!(named("report", ".env"), "report");
}

#[tokio::test]
async fn only_the_copies_that_a_step_goes_by_are_kept() {
    let text = "---\nname: one\ndescription: Makes\n---\n\n# Make\n- outputs: made (file), size \
                (number)\n\nMake it.\n";
    let stage = Stage::new("one", text, |_, _| Reply::Works);
    write(&stage.path("project/a.txt"), "a");
    stage.workflow(&["start", "one"]).await;
    while of(stage.as_ref()).expect("a run").agent(0).is_none() {
        tokio::task::yield_now().await;
    }
    let agent = stage.agents.lock().expect("a lock")[0].clone();
    let assignment = agent.spec.assignment.clone().expect("a step");
    let call = Invocation::new(Vec::new(), stage.path("project"))
        .with_session(std::sync::Arc::clone(&stage) as _);
    let hand = |words: &[&str]| {
        words
            .iter()
            .map(|word| (*word).to_owned())
            .collect::<Vec<_>>()
    };
    for _ in 0..3 {
        let words = hand(&["made=a.txt", "size=1"]);
        assert!(assignment.hand_back(&words, &call).await.is_ok());
        assert_eq!(kept(&stage).len(), 1);
    }
    let words = hand(&["made=gone.txt", "size=1"]);
    assert!(assignment.hand_back(&words, &call).await.is_err());
    assert_eq!(kept(&stage).len(), 0);

    agent.answer(Reply::Fails("no")).await;
    stage.stands(WorkflowState::Blocked).await;
    let (code, said) = stage
        .workflow(&["finish", "Make", "made=a.txt", "size=large"])
        .await;
    assert!(code == 2 && said.contains("size"), "{said}");
    let state = stage.plugin_dir(crate::ID).expect("a folder");
    let folders = std::fs::read_dir(state.join("runs/1/files")).expect("a folder");
    assert_eq!(folders.count(), 0, "not even an empty one");
}

use std::path::Path;

use super::*;
use crate::flows::read_copy;

fn put(folder: &Path, file: &str, text: &str) {
    let at = folder.join(file);
    std::fs::create_dir_all(at.parent().expect("a folder")).expect("folders");
    std::fs::write(at, text).expect("a file");
}

/// A run of `body` that has the workflow `review` in its folder.
fn held(body: &str, review: &str) -> Held {
    let root = tempfile::tempdir().expect("a folder");
    put(root.path(), "sample/WORKFLOW.md", &format!("{FRONT}{body}"));
    put(root.path(), "sample/workflows/review/WORKFLOW.md", review);
    let read = read_copy(&root.path().join("sample")).expect("it can be read");
    let workflow = read.unwrap_or_else(|wrong| panic!("{wrong:?}"));
    assert_eq!(check(&workflow), []);
    let files = vec!["x".to_owned(), "y".to_owned()];
    let inputs = BTreeMap::from([
        ("files".to_owned(), Value::List(files)),
        ("rounds".to_owned(), Value::Number(2.0)),
    ]);
    let mut held = Held {
        run: Run::new(workflow, inputs),
        stopped: Vec::new(),
        closing: Vec::new(),
    };
    let actions = held.run.advance();
    held.take(&actions);
    held
}

fn review(steps: &str) -> String {
    format!(
        "---\nname: review\ndescription: Look at one\ninputs:\n  topic (text): a\n  \
         rounds (number, default 3): b\n---\n{steps}"
    )
}

#[test]
fn a_workflow_runs_as_a_step_with_its_own_inputs_and_names() {
    let mut run = held(
        "# Draft\nWrite.\n# Document\n- workflow: review\n- with: topic = {{Draft.answer}}\n\
         # End\nTake {{Document.score}}.\n",
        &review(
            "# Draft\nAbout {{topic}}.\n# Judge\n- outputs: score (number)\nOf {{Draft.answer}}.\n",
        ),
    );
    run.done("Draft", "answer=first").works(&["Document/Draft"]);
    assert_eq!(run.text("Document/Draft"), "About first.");
    run.done("Document/Draft", "answer=second");
    // A name means the step in the same file.
    assert_eq!(run.text("Document/Judge"), "Of second.");
    run.done("Document/Judge", "score=7").works(&["End"]);
    assert_eq!(run.text("End"), "Take 7.");
}

#[test]
fn each_time_that_it_runs_has_its_own() {
    let mut run = held(
        "# Document\n- workflow: review\n- for each: file in files\n- with: topic = {{file}}\n",
        &review(
            "# Loop\n- repeat: up to {{rounds}} times, until Judge.ok = yes\n## Draft\nAbout \
             {{topic}}.\n## Judge\n- outputs: ok (yes/no)\nSee {{Draft.answer}}.\n",
        ),
    );
    run.works(&["Document/Draft#1", "Document/Draft#2"]);
    assert_eq!(run.text("Document/Draft#2"), "About y.");
    run.done("Document/Draft#1", "answer=one")
        .done("Document/Draft#2", "answer=two");
    assert_eq!(run.text("Document/Judge#1"), "See one.");
    assert_eq!(run.text("Document/Judge#2"), "See two.");
    // The count is its own default, and not the input of the same name.
    run.done("Document/Judge#1", "ok=no")
        .done("Document/Draft#3", "answer=x")
        .done("Document/Judge#3", "ok=no")
        .works(&["Document/Judge#2", "Document/Draft#4"]);
}

#[test]
fn what_does_not_fit_an_input_fails_the_step() {
    let mut run = held(
        "# Draft\nWrite.\n# Document\n- workflow: review\n- with: topic = a, size = \
         {{Draft.answer}}\n",
        "---\nname: review\ndescription: Look\ninputs:\n  topic (text): a\n  size (number): \
         b\n---\n# Go\nX.\n",
    );
    run.done("Draft", "answer=big")
        .is(State::Blocked)
        .works(&[]);
    let failed = run.run.repairs();
    let work = run.run.last(failed[0]).expect("it began");
    assert_eq!(
        run.run.why(work),
        "the input `size` has to be a number, not \"big\""
    );
}

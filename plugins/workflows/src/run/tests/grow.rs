use std::path::Path;

use serde_json::{Value as Json, json};

use super::*;

const GROUP: &str = "# Try\n- next: next.py\n- at most: 4 steps\n- outputs: best (text), score (number)\n\
                     ## Experiment\n- inputs: from (text), size (number)\n- outputs: commit (text), score (number)\n\
                     Go on from {{from}} at {{size}}.\n";

impl Held {
    /// What the script that is asked just now is told.
    #[track_caller]
    fn told(&self) -> Json {
        let asked = self.run.record.asked();
        let [work] = asked[..] else {
            panic!("{asked:?} are asked, and {:?} work", self.working());
        };
        self.run.told(work, Path::new("/project"))
    }

    #[track_caller]
    fn says(&mut self, printed: &Json) -> &mut Self {
        self.prints(&printed.to_string())
    }

    #[track_caller]
    fn prints(&mut self, printed: &str) -> &mut Self {
        let asked = self.run.record.asked();
        let [work] = asked[..] else {
            panic!("{asked:?} are asked, and {:?} work", self.working());
        };
        let answer = self.run.read_answer(work, printed, Path::new("/project"));
        let actions = self.run.answered(work, answer);
        self.take(&actions);
        self
    }

    #[track_caller]
    fn is_quiet(&mut self) -> &mut Self {
        assert_eq!(self.run.record.asked(), [0; 0]);
        self
    }
}

fn step(from: &str) -> Json {
    json!({"step": "Experiment", "inputs": {"from": from, "size": 2}})
}

fn add(from: &[&str]) -> Json {
    json!({"add": from.iter().map(|from| step(from)).collect::<Vec<_>>()})
}

#[test]
fn a_script_starts_steps_until_it_finishes() {
    let mut run = start(&format!("{GROUP}# After\nTake {{{{Try.best}}}}.\n"));
    assert_eq!(
        run.told(),
        json!({
            "inputs": {"files": [], "rounds": 2}, "steps": ["Experiment"], "finished": [],
            "running": [], "failed": [], "skipped": [], "steps_left": 4,
        })
    );
    run.says(&add(&["a", "b"]))
        .is_quiet()
        .works(&["Experiment#1", "Experiment#2"]);
    assert_eq!(run.text("Experiment#2"), "Go on from b at 2.");
    run.done("Experiment#2", "commit=c2 score=0.5");
    assert_eq!(
        run.told(),
        json!({
            "inputs": {"files": [], "rounds": 2}, "steps": ["Experiment"],
            "finished": [{"step": "Experiment", "inputs": {"from": "b", "size": 2},
                          "outputs": {"commit": "c2", "score": 0.5}}],
            "running": [{"step": "Experiment", "inputs": {"from": "a", "size": 2}}],
            "failed": [], "skipped": [], "steps_left": 2,
        })
    );
    // One that ends while the script is asked is in the next call, and calls never overlap.
    run.done("Experiment#1", "commit=c1 score=1");
    run.says(&add(&[]));
    assert_eq!(run.told()["finished"].as_array().map(Vec::len), Some(2));
    run.says(&json!({"finish": {"best": "c1", "score": 1}}))
        .is_quiet()
        .works(&["After"]);
    assert_eq!(run.text("After"), "Take c1.");
    run.done("After", "answer=x").is(State::Finished);
}

#[test]
fn a_finish_waits_for_what_runs_and_the_newest_counts() {
    let mut run = start(GROUP);
    run.says(&add(&["a", "b"]))
        .done("Experiment#1", "commit=c1 score=1")
        .says(&json!({"finish": {"best": "c1", "score": 1}}))
        .is_quiet()
        .works(&["Experiment#2"])
        .is(State::Running)
        .done("Experiment#2", "commit=c2 score=2")
        // Nothing starts after a finish.
        .says(&add(&["c"]))
        .is_quiet()
        .is(State::Finished);
    let mut run = start(GROUP);
    run.says(&add(&["a", "b"]))
        .done("Experiment#1", "commit=c1 score=1")
        .says(&json!({"finish": {"best": "c1", "score": 1}}))
        .done("Experiment#2", "commit=c2 score=2")
        .says(&json!({"finish": {"best": "c2", "score": 2}}))
        .is(State::Finished);
    let best = Value::Text("c2".to_owned());
    assert_eq!(run.run.record.works[0].results["best"], best);
}

#[test]
fn a_step_that_fails_is_for_the_script_and_waits_for_nobody() {
    let mut run = start(GROUP);
    run.says(&add(&["a"])).fails("Experiment#1");
    assert!(run.run.repairs().is_empty());
    let failed = json!([{"step": "Experiment", "inputs": {"from": "a", "size": 2}}]);
    assert_eq!(run.told()["failed"], failed);
    run.says(&add(&["b"]))
        .works(&["Experiment#2"])
        .is(State::Running);

    // Anything that fails in one ends all of it.
    let inside = "# Try\n- next: next.py\n- at most: 4 steps\n## Both\n- steps: in parallel\n\
                  ### One\nX.\n### Two\nY.\n";
    let mut run = start(inside);
    run.says(&json!({"add": [{"step": "Both"}]}))
        .works(&["One#1", "Two#1"])
        .fails("One#1")
        .works(&[]);
    assert_eq!(run.stopped, ["Two#1"]);
    assert!(run.run.repairs().is_empty());
    assert_eq!(
        run.told()["failed"],
        json!([{"step": "Both", "inputs": {}}])
    );
    assert!(run.run.skip("Both").is_err());
}

#[test]
fn a_wrong_answer_fails_the_group_and_starts_nothing() {
    let unknown = json!({"add": [step("a"), {"step": "Other"}]});
    let wrong_type = json!({"add": [{"step": "Experiment", "inputs": {"from": "a", "size": "x"}}]});
    let missing = json!({"add": [{"step": "Experiment", "inputs": {"from": "a"}}]});
    let more = json!({"add": [{"step": "Experiment", "inputs": {"from": "a", "size": 1, "x": 1}}]});
    for (printed, why) in [
        ("nothing".to_owned(), "has to print one JSON object"),
        ("{}".to_owned(), "has to print one JSON object"),
        (
            json!({"add": [], "finish": {}}).to_string(),
            "has to print one JSON object",
        ),
        (unknown.to_string(), "no step `Other`, but Experiment"),
        (wrong_type.to_string(), "size has to be a number"),
        (missing.to_string(), "size"),
        (more.to_string(), "x is unknown"),
        (
            add(&["a", "b", "c", "d", "e"]).to_string(),
            "started 5 steps, and 4 are left",
        ),
        (add(&[]).to_string(), "started nothing while nothing ran"),
        (
            json!({"finish": {"best": "a"}}).to_string(),
            "wrong results: ",
        ),
    ] {
        let mut run = start(GROUP);
        run.prints(&printed).is(State::Blocked).works(&[]);
        let reason = run.run.why(0);
        assert!(reason.contains(why), "{printed}: {reason}");
        assert_eq!(run.run.repairs().len(), 1);
    }
}

#[test]
fn a_repaired_group_keeps_what_it_has_done() {
    let mut run = start(GROUP);
    run.says(&add(&["a", "b"]))
        .done("Experiment#1", "commit=c1 score=1")
        .prints("oops")
        .is(State::Running)
        .works(&["Experiment#2"])
        .done("Experiment#2", "commit=c2 score=2")
        .is(State::Blocked)
        .is_quiet();
    let actions = run.run.redo("Try").expect("it failed");
    run.take(&actions);
    assert_eq!(run.told()["finished"].as_array().map(Vec::len), Some(2));
    run.says(&add(&["c"])).works(&["Experiment#3"]);

    // Skipped or finished by hand, nothing of it works on.
    let mut run = start(GROUP);
    run.says(&add(&["a", "b"]))
        .done("Experiment#1", "commit=c1 score=1")
        .prints("oops");
    let mut other = Held {
        run: run.run.clone(),
        stopped: Vec::new(),
        closing: Vec::new(),
    };
    let actions = run.run.skip("Try").expect("it failed");
    run.take(&actions);
    run.is(State::Finished);
    assert_eq!(run.stopped, ["Experiment#2"]);
    let given = BTreeMap::from([
        ("best".to_owned(), vec!["c1".to_owned()]),
        ("score".to_owned(), vec!["1".to_owned()]),
    ]);
    let actions = other.run.finish("Try", &given).expect("it failed");
    other.take(&actions);
    other.is(State::Finished);
    assert_eq!(other.stopped, ["Experiment#2"]);
}

#[test]
fn a_retry_begins_the_group_again() {
    let retried = GROUP.replacen("- next", "- retry: 1\n- next", 1);
    let mut run = start(&retried);
    run.says(&add(&["a"]))
        .done("Experiment#1", "commit=c1 score=1")
        .prints("oops");
    assert_eq!(run.told()["finished"], json!([]));
    run.says(&add(&["a"])).works(&["Experiment#2"]);
}

#[test]
fn a_call_that_was_cut_off_is_made_again() {
    let mut run = start(GROUP);
    run.says(&add(&["a", "b"]))
        .done("Experiment#1", "commit=c1 score=1");
    let asked = run.run.record.asked()[0];
    let actions = run.run.pause(State::Interrupted, "Servo exited");
    assert!(actions.contains(&Action::Stop(asked)));
    assert!(actions.contains(&Action::Stop(run.run.record.works.len() - 1)));
    run.is_quiet();
    let text = serde_json::to_string(&run.run.record).expect("it can be written");
    run.run.record = serde_json::from_str(&text).expect("it can be read");
    let actions = run.run.resume().expect("it was interrupted");
    run.take(&actions);
    run.works(&["Experiment#2"]);
    assert_eq!(run.told()["steps_left"], 2);
    let actions = run.run.stop("enough");
    assert!(actions.contains(&Action::Stop(asked)));
    run.is(State::Stopped).is_quiet();
}

#[test]
fn a_file_is_one_that_the_script_was_given() {
    let body = "# Try\n- next: next.py\n- at most: 4 steps\n## Draw\n- inputs: of (file)\n\
                - outputs: chart (image)\nLook at {{of}}.\n## Look\n- inputs: chart (image)\nAt {{chart}}.\n";
    let workflow = "---\nname: sample\ndescription: A sample\ninputs:\n  data (file): a\n---\n";
    let workflow = parse(&format!("{workflow}{body}")).expect("it is right");
    assert_eq!(check(&workflow), []);
    let data = Value::File("data.csv".to_owned());
    let mut run = Held {
        run: Run::new(workflow, BTreeMap::from([("data".to_owned(), data)])),
        stopped: Vec::new(),
        closing: Vec::new(),
    };
    let actions = run.run.advance();
    run.take(&actions);
    assert_eq!(run.told()["inputs"]["data"], "/project/data.csv");
    run.says(&json!({"add": [{"step": "Draw", "inputs": {"of": "/project/data.csv"}}]}));
    assert_eq!(run.text("Draw#1"), "Look at data.csv.");
    run.done("Draw#1", "chart=/run/files/1/chart.png");
    let mut other = Held {
        run: run.run.clone(),
        stopped: Vec::new(),
        closing: Vec::new(),
    };
    run.says(&json!({"add": [{"step": "Look", "inputs": {"chart": "/run/files/1/chart.png"}}]}))
        .works(&["Look#1"]);
    other
        .says(&json!({"add": [{"step": "Look", "inputs": {"chart": "/etc/passwd"}}]}))
        .works(&[]);
    assert!(
        other.run.why(0).contains("none of those"),
        "{}",
        other.run.why(0)
    );
}

#[test]
fn a_change_reaches_the_next_call() {
    let mut run = start(GROUP);
    run.says(&add(&["a"]));
    let changes = run
        .to(&GROUP
            .replace("4 steps", "2 steps")
            .replace("next.py", "other.py")
            .replace("Go on", "Go"))
        .expect("it fits");
    assert_eq!(
        changes.changed,
        [
            ("Try".to_owned(), vec!["next", "at most"]),
            ("Experiment".to_owned(), vec!["text"])
        ]
    );
    assert_eq!(run.text("Experiment#1"), "Go from a at 2.");
    assert_eq!(run.told()["steps_left"], 1);
    run.says(&add(&["b"]))
        .works(&["Experiment#1", "Experiment#2"]);
    run.refuses(
        "# Try\n## Experiment\nX.\n",
        "Try has started, so it stays what it is",
    );
}

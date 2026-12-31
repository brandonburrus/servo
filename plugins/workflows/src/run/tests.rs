use super::*;
use crate::{check, parse};

mod change;
mod grow;
mod keep;
mod tree;
mod uses;

/// A run, with what it asked to be done and has not been told about.
struct Held {
    run: Run,
    stopped: Vec<String>,
    /// The worktrees that are looked at.
    closing: Vec<usize>,
}

const FRONT: &str = "---\nname: sample\ndescription: A sample\ninputs:\n  files (list, optional): a\n  \
                     rounds (number, default 2): b\n---\n";

fn start(body: &str) -> Held {
    with(body, &[])
}

fn with(body: &str, files: &[&str]) -> Held {
    let workflow = parse(&format!("{FRONT}{body}")).unwrap_or_else(|wrong| panic!("{wrong:?}"));
    assert_eq!(check(&workflow), []);
    let files = files.iter().map(|file| (*file).to_owned()).collect();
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

impl Held {
    fn take(&mut self, actions: &[Action]) {
        for action in actions {
            match action {
                Action::Stop(work) => self.stopped.push(self.run.name(*work)),
                Action::Close(tree) => self.closing.push(*tree),
                Action::Prepare | Action::Start(_) | Action::Decide(_) => {}
            }
        }
    }

    fn working(&self) -> Vec<String> {
        let working = self.run.working().into_iter();
        working.map(|work| self.run.name(work)).collect()
    }

    fn work(&self, name: &str) -> usize {
        let working = self.run.working().into_iter();
        let mut named = working.filter(|work| self.run.name(*work) == name);
        named
            .next()
            .unwrap_or_else(|| panic!("{name} does not work, but {:?}", self.working()))
    }

    /// `name` finishes with `given`, as `score=8 ok=yes`.
    fn done(&mut self, name: &str, given: &str) -> &mut Self {
        let work = self.work(name);
        let mut results: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for one in given.split_whitespace() {
            let (name, value) = one.split_once('=').expect("name=value");
            results
                .entry(name.to_owned())
                .or_default()
                .push(value.to_owned());
        }
        let step = self.run.record.stages[self.run.record.works[work].stage].step;
        let results = {
            let plan = Plan::new(&self.run.workflow);
            let step = plan.nodes[step].step;
            match &step.kind {
                Kind::Command { .. } => results
                    .into_iter()
                    .map(|(name, given)| match name.as_str() {
                        "passed" => (name, Value::YesNo(given == ["yes"])),
                        "lines" => (name, Value::List(given)),
                        _ => (name, Value::Text(given.concat())),
                    })
                    .collect(),
                _ => step
                    .results(&results)
                    .unwrap_or_else(|wrong| panic!("{wrong:?}")),
            }
        };
        let actions = self.run.ended(work, Ended::Finished(results));
        self.take(&actions);
        self
    }

    fn fails(&mut self, name: &str) -> &mut Self {
        let work = self.work(name);
        let actions = self.run.ended(work, Ended::Failed("it broke".to_owned()));
        self.take(&actions);
        self
    }

    #[track_caller]
    fn works(&mut self, names: &[&str]) -> &mut Self {
        assert_eq!(self.working(), names);
        self
    }

    #[track_caller]
    fn is(&mut self, state: State) -> &mut Self {
        assert_eq!(self.run.state(), state, "{:?}", self.run.reason());
        self
    }

    /// The text of `name`, with every value in its place.
    fn text(&self, name: &str) -> String {
        let pieces = self.run.pieces(self.work(name)).into_iter();
        let text = pieces.map(|(piece, seen)| match (piece, seen) {
            (crate::template::Piece::Text(text), _) => text,
            (_, seen) => {
                let given = seen.and_then(Seen::joined);
                given.map_or_else(|| "-".to_owned(), |given| given.value.entries().join(","))
            }
        });
        text.collect()
    }
}

#[test]
fn one_step_follows_the_other_and_reads_what_it_gave() {
    let mut run = start("# A\nLook.\n# B\nSee {{A.answer}}.\n");
    run.works(&["A"]).done("A", "answer=this").works(&["B"]);
    assert_eq!(run.text("B"), "See this.");
    run.done("B", "answer=that").works(&[]).is(State::Finished);
}

#[test]
fn a_condition_skips_a_step_and_what_it_would_have_given() {
    let body = "# Sort\n- outputs: kind (one of bug, idea)\n\nLook.\n# Fix\n- if: Sort.kind = bug\n\nFix.\n\
                # End\nNote {{Fix.answer}}.\n";
    let mut run = start(body);
    run.done("Sort", "kind=Idea").works(&["End"]);
    assert_eq!(run.text("End"), "Note -.");
    start(body).done("Sort", "kind=bug").works(&["Fix"]);
}

#[test]
fn entries_run_together_up_to_a_number_and_each_sees_its_own() {
    let mut run = with(
        "# Convert\n- for each: file in files\n- at once: 2\n## Write\n{{file}}\n## Test\n{{file}} {{Write.answer}}\n\
         # End\n{{Test.answer}}\n",
        &["a", "b", "c"],
    );
    run.works(&["Write#1", "Write#2"])
        .done("Write#2", "answer=two")
        .works(&["Write#1", "Test#1"]);
    assert_eq!(run.text("Test#1"), "b two");
    run.done("Test#1", "answer=tested-b")
        .works(&["Write#1", "Write#3"]);
    run.done("Write#3", "answer=x")
        .done("Test#2", "answer=tested-c");
    run.done("Write#1", "answer=x")
        .done("Test#3", "answer=tested-a")
        .works(&["End"]);
    // In the order of the entries, and not in the one that they ended in.
    assert_eq!(run.text("End"), "tested-a,tested-b,tested-c");
}

#[test]
fn a_for_each_over_nothing_has_finished_at_once() {
    with(
        "# A\n- for each: file in files\n\n{{file}}\n# B\n[{{A.answer}}]\n",
        &[],
    )
    .works(&["B"]);
}

#[test]
fn an_entry_can_be_left_out_by_its_own_fields() {
    let mut run = start(
        "# Plan\n- outputs: tasks (list of title, risk (one of low, high))\n\nPlan.\n\
         # Do\n- for each: task in Plan.tasks\n- if: task.risk = high\n\n{{task.title}}\n",
    );
    run.done(
        "Plan",
        r#"tasks={"title":"a","risk":"low"} tasks={"title":"b","risk":"high"}"#,
    );
    run.works(&["Do#1"]);
    assert_eq!(run.text("Do#1"), "b");
    run.done("Do#1", "answer=x").is(State::Finished);
}

#[test]
fn a_loop_ends_in_the_middle_of_a_round_and_reads_the_round_before() {
    let mut run = start(
        "# Improve\n- repeat: up to 5 times, until Judge.score >= 8\n## Judge\n- outputs: score (number), findings (list)\n\n\
         Before: {{Fix.answer}}\n## Fix\n{{Judge.findings}}\n# End\n{{Judge.score}} {{all Judge.score}}\n",
    );
    assert_eq!(run.text("Judge#1"), "Before: -");
    run.done("Judge#1", "score=3 findings=x findings=y")
        .works(&["Fix#1"]);
    assert_eq!(run.text("Fix#1"), "x,y");
    run.done("Fix#1", "answer=better").works(&["Judge#2"]);
    assert_eq!(run.text("Judge#2"), "Before: better");
    run.done("Judge#2", "score=9 findings=").works(&["End"]);
    assert_eq!(run.text("End"), "9 3,9");
}

#[test]
fn a_loop_that_runs_out_has_failed_and_its_last_round_ends_early() {
    let body = "# Improve\n- repeat: up to {{rounds}} times, until Judge.ok = yes\nRETRY## Judge\n- outputs: ok (yes/no)\n\nLook.\n\
                ## Fix\nFix.\n# End\n{{Judge.ok}}\n";
    let mut run = start(&body.replace("RETRY", ""));
    run.done("Judge#1", "ok=no")
        .done("Fix#1", "answer=x")
        .done("Judge#2", "ok=no");
    run.works(&[]).is(State::Blocked);
    assert!(
        run.run
            .redo("Improve")
            .expect_err("ran out")
            .contains("did all of its rounds")
    );
    let mut taken = run.run.clone();
    taken.finish("Improve", &BTreeMap::new()).expect("taken");
    assert_eq!(taken.state(), State::Running);
    run.run.skip("Improve").expect("skipped");
    assert_eq!(run.text("End"), "-");

    let mut run = start(&body.replace("RETRY", "- retry: 1 or skip\n"));
    run.done("Judge#1", "ok=no")
        .done("Fix#1", "answer=x")
        .done("Judge#2", "ok=no");
    // The retry begins with a first round of its own.
    run.works(&["Judge#3"])
        .done("Judge#3", "ok=no")
        .works(&["Fix#2"])
        .done("Fix#2", "answer=x");
    run.done("Judge#4", "ok=no").works(&["End"]);
    assert_eq!(run.text("End"), "no");
}

#[test]
fn until_can_have_to_hold_several_times_in_a_row() {
    let mut run = start(
        "# Hunt\n- repeat: up to 9 times, until Search.new = 0, 2 times in a row\n## Search\n- outputs: new (number)\n\n\
         Look.\n## Note\nWrite.\n",
    );
    for (round, new) in [0, 3, 0].into_iter().enumerate() {
        let round = round + 1;
        run.done(&format!("Search#{round}"), &format!("new={new}"));
        // The whole round runs, also when the condition holds.
        run.done(&format!("Note#{round}"), "answer=x");
    }
    run.done("Search#4", "new=0")
        .done("Note#4", "answer=x")
        .is(State::Finished);
}

#[test]
fn a_skipped_step_does_not_end_a_loop() {
    let mut run = start(
        "# L\n- repeat: up to 3 times, until B.ok = yes\n## A\n- outputs: go (yes/no)\n\nLook.\n\
         ## B\n- if: A.go = yes\n- outputs: ok (yes/no)\n\nLook.\n",
    );
    run.done("A#1", "go=no")
        .works(&["A#2"])
        .done("A#2", "go=yes")
        .done("B#1", "ok=yes")
        .is(State::Finished);
}

#[test]
fn steps_in_parallel_answer_what_the_other_said_a_round_before() {
    let mut run = start(
        "# Debate\n- repeat: 2 times\n- steps: in parallel\n## For\n[{{Against.answer}}]\n## Against\n[{{For.answer}}]\n\
         # Judge\n{{all For.answer}} {{Against.answer}}\n",
    );
    run.works(&["For#1", "Against#1"])
        .done("For#1", "answer=a")
        .works(&["Against#1"]);
    run.done("Against#1", "answer=b")
        .works(&["For#2", "Against#2"]);
    assert_eq!(
        (run.text("For#2"), run.text("Against#2")),
        ("[b]".to_owned(), "[a]".to_owned())
    );
    run.done("Against#2", "answer=d")
        .done("For#2", "answer=c")
        .works(&["Judge"]);
    assert_eq!(run.text("Judge"), "a,c d");
}

const VOTES: &str = "# Verify\n- for each: finding in files\n- keep if: most of Judge.real = yes\n## Judge\n- repeat: 3 times, in parallel\n\
                     - retry: 0 or skip\n- outputs: real (yes/no)\n\n{{finding}}\n# End\n{{Verify.kept}} [{{Judge.real}}]\n";

#[test]
fn votes_choose_the_entries_that_are_kept() {
    let mut run = with(VOTES, &["x", "y"]);
    run.done("Judge#1", "real=yes")
        .done("Judge#2", "real=yes")
        .fails("Judge#3");
    // One of three is not most of them, and one that broke is no yes.
    run.done("Judge#4", "real=yes")
        .fails("Judge#5")
        .done("Judge#6", "real=no");
    assert_eq!(run.text("End"), "x [yes,yes]");
}

#[test]
fn a_group_ends_early_once_one_has_done_it() {
    let mut run = start(
        "# Try\n- repeat: 3 times, in parallel\n- stop when: any of Test.passed = yes\n## Write\nWrite.\n## Test\n- run: make\n\
         # End\n- if: any of Test.passed = yes\n\nGo.\n",
    );
    run.done("Write#1", "answer=x")
        .done("Test#1", "passed=no")
        .works(&["Write#2", "Write#3"]);
    run.done("Write#3", "answer=x")
        .done("Test#2", "passed=yes")
        .works(&["End"]);
    assert_eq!(run.stopped, ["Write#2"]);

    let mut run = start(
        "# Race\n- steps: in parallel\n- stop when: A.ok = yes\n## A\n- outputs: ok (yes/no)\n\nLook.\n## B\nLook.\n# End\n{{A.ok}}{{B.answer}}\n",
    );
    run.done("A", "ok=yes").works(&["End"]);
    assert_eq!(
        (run.text("End").as_str(), run.stopped.as_slice()),
        ("yes-", ["B".to_owned()].as_slice())
    );
}

#[test]
fn what_had_failed_needs_no_repair_once_another_has_done_it() {
    let mut run = start(
        "# Solve\n- repeat: 3 times, in parallel\n- stop when: any of Solve.solved = yes\n\
         - outputs: solved (yes/no)\n\nTry.\n# End\nGo.\n",
    );
    run.fails("Solve#1");
    assert_eq!(run.run.repairs().len(), 1);
    run.done("Solve#2", "solved=yes").works(&["End"]);
    assert_eq!(run.run.repairs(), []);
    let refused = run.run.redo("Solve#1").expect_err("nobody needs it");
    assert!(refused.contains("does not wait for a repair"), "{refused}");
}

#[test]
fn words_that_count_look_at_every_entry_that_was_started() {
    // (condition, answers of three judges where `-` is one that broke, whether it holds)
    for (many, given, holds) in [
        ("any of", "n-y", true),
        ("any of", "n-n", false),
        ("all of", "yyy", true),
        ("all of", "yy-", false),
        ("none of", "nnn", true),
        ("none of", "nn-", false),
        ("most of", "yyn", true),
        ("most of", "y--", false),
        ("at least 2 of", "y-y", true),
        ("at least 2 of", "y--", false),
    ] {
        // Whether the file or somebody by hand goes on without one that broke is the same.
        for (retry, is_by_hand) in [("- retry: 0 or skip\n", false), ("", true)] {
            let mut run = start(&format!(
                "# J\n- repeat: 3 times, in parallel\n{retry}- outputs: real (yes/no)\n\nLook.\n\
             # Yes\n- if: {many} J.real = yes\n\nGo.\n# End\nGo.\n"
            ));
            for (at, answer) in given.chars().enumerate() {
                let name = format!("J#{}", at + 1);
                match answer {
                    'y' => run.done(&name, "real=yes"),
                    'n' => run.done(&name, "real=no"),
                    _ => run.fails(&name),
                };
                if answer == '-' && is_by_hand {
                    run.run.skip(&name).expect("it failed");
                }
            }
            let next = if holds { "Yes" } else { "End" };
            assert_eq!(run.working(), [next], "{many} {given} {is_by_hand}");
        }
    }
    // Nothing was started, so nothing agrees.
    with("# J\n- for each: f in files\n\nLook.\n# Yes\n- if: all of J.answer = yes\n\nGo.\n# End\nGo.\n", &[]).works(&["End"]);
}

#[test]
fn what_needs_a_failed_step_waits_and_the_rest_goes_on() {
    let body = "# Both\n- steps: in parallel\n## A\nLook.\n## B\nLook.\n## G\n### C\nLook.\n### D\nLook.\n# End\n{{A.answer}}\n";
    let mut run = start(body);
    run.fails("A")
        .works(&["B", "C"])
        .is(State::Running)
        .done("C", "answer=x")
        .works(&["B", "D"]);
    run.done("D", "answer=x")
        .done("B", "answer=x")
        .works(&[])
        .is(State::Blocked);
    let blocked = run.run.clone();

    let actions = run.run.redo("A").expect("again");
    assert_eq!(actions.len(), 1);
    run.works(&["A#2"]).done("A#2", "answer=now");
    assert_eq!(run.text("End"), "now");

    run.run = blocked.clone();
    assert!(
        run.run
            .finish("A", &BTreeMap::new())
            .expect_err("no result")
            .contains("answer is missing")
    );
    let given = BTreeMap::from([("answer".to_owned(), vec!["by hand".to_owned()])]);
    run.run.finish("A", &given).expect("finished");
    assert_eq!(run.text("End"), "by hand");

    run.run = blocked.clone();
    run.run.skip("A").expect("skipped");
    assert_eq!(run.text("End"), "-");

    // Somebody went on with its agent, which then handed back its results.
    run.run = blocked;
    let failed = run.run.last(run.run.repairs()[0]).expect("a step");
    let results = BTreeMap::from([("answer".to_owned(), Value::Text("late".to_owned()))]);
    run.run.ended(failed, Ended::Finished(results));
    assert_eq!(run.text("End"), "late");
    assert!(
        run.run
            .redo("A")
            .expect_err("done")
            .contains("nothing else does")
    );
}

#[test]
fn a_repair_names_the_step_it_means() {
    let mut run = with("# A\n- for each: f in files\n\n{{f}}\n", &["a", "b", "c"]);
    run.fails("A#1")
        .fails("A#2")
        .done("A#3", "answer=x")
        .is(State::Blocked);
    assert_eq!(
        run.run.redo("A").expect_err("two"),
        "A is several steps: A#1, A#2"
    );
    assert!(
        run.run
            .redo("A#3")
            .expect_err("fine")
            .contains("these do: A#1, A#2")
    );
    run.run.skip("A#1").expect("skipped");
    run.run.redo("A#2").expect("again");
    assert_eq!(run.text("A#4"), "b");
    run.done("A#4", "answer=x").is(State::Finished);
}

#[test]
fn a_retry_starts_a_new_step_until_there_are_none_left() {
    let mut run = start("# A\n- retry: 2\n\nLook.\n");
    run.fails("A")
        .works(&["A#2"])
        .fails("A#2")
        .works(&["A#3"])
        .fails("A#3")
        .is(State::Blocked);
    start("# A\n- retry: 1 or stop\n\nLook.\n")
        .fails("A")
        .fails("A#2")
        .is(State::Failed);
    let mut run = start("# A\n- retry: 0 or skip\n\nLook.\n# B\n- if: A.failed = yes\n\nLook.\n");
    run.fails("A").works(&["B"]);
}

#[test]
fn a_failure_inside_a_group_is_for_the_retry_of_the_group() {
    let mut run = with(
        "# G\n- for each: f in files\n- retry: 1 or skip\n## P\n- steps: in parallel\n### A\n{{f}}\n### B\n- retry: 1\n\nLook.\n# End\nGo.\n",
        &["x", "y"],
    );
    run.works(&["A#1", "B#1", "A#2", "B#2"])
        .fails("B#1")
        .works(&["A#1", "A#2", "B#2", "B#3"]);
    // The group of the first entry begins again, and what still worked in it is stopped.
    run.fails("B#3").works(&["A#2", "B#2", "A#3", "B#4"]);
    assert_eq!(run.stopped, ["A#1"]);
    assert_eq!(run.text("A#3"), "x");
    run.fails("A#3").works(&["A#2", "B#2"]);
    run.done("A#2", "answer=x")
        .done("B#2", "answer=x")
        .works(&["End"]);
}

#[test]
fn a_run_that_was_stopped_starts_nothing_more() {
    let mut run = start("# A\n- steps: in parallel\n## B\nLook.\n## C\nLook.\n# D\nLook.\n");
    let work = run.work("B");
    let actions = run.run.stop("the owner stopped it");
    assert_eq!(actions.len(), 2);
    run.is(State::Stopped).works(&[]);
    let late = Ended::Finished(BTreeMap::new());
    assert!(run.run.ended(work, late).is_empty());
    assert!(run.run.advance().is_empty() && run.run.stop("again").is_empty());
    assert_eq!(run.run.reason(), Some("the owner stopped it"));
}

#[test]
fn a_run_that_was_cut_off_starts_the_same_steps_again() {
    let body = "# Look\nLook.\n# Each\n- for each: f in files\n## One\nDo {{f}}.\n\
                ## Two\nDo more.\n# End\nTell.\n";
    let mut held = with(body, &["a", "b"]);
    held.done("Look", "answer=x").done("One#1", "answer=x");
    held.works(&["One#2", "Two#1"]);
    let stopped = held.run.pause(State::Limited, "it has reached its limit");
    held.take(&stopped);
    assert_eq!(held.stopped, ["One#2", "Two#1"]);
    held.is(State::Limited).works(&[]);
    // What ends late does not count, and nothing can be repaired.
    assert!(
        held.run
            .ended(2, Ended::Failed("late".to_owned()))
            .is_empty()
    );
    assert!(held.run.skip("One").unwrap_err().contains("resume"));

    let again = held.run.resume().unwrap();
    assert_eq!(again.len(), 2, "{again:?}");
    held.is(State::Running).works(&["One#2", "Two#1"]);
    assert!(held.run.resume().is_err());
    held.done("One#2", "answer=x").done("Two#1", "answer=x");
    held.done("Two#2", "answer=x").done("End", "answer=x");
    held.is(State::Finished);
}

#[test]
fn a_run_that_was_cut_off_can_be_stopped() {
    let mut held = start("# A\nLook.\n");
    held.run.pause(State::Interrupted, "Servo exited");
    assert_eq!(held.run.stop("it was stopped"), []);
    held.is(State::Stopped);
    assert_eq!(held.run.record.works[0].state, Progress::LeftOut);
}

#[test]
fn a_run_has_a_most_of_steps() {
    let mut run = start("# A\n- repeat: 1001 times, in parallel\n\nLook.\n");
    run.is(State::Failed).works(&[]);
    assert!(run.run.reason().expect("why").contains("1000 steps"));
}

#[test]
fn an_entry_reads_its_own_round_before_and_not_that_of_another() {
    let mut run = with(
        "# L\n- repeat: 2 times\n## E\n- for each: f in files\n### A\n{{f}}:{{B.answer}}\n### B\nLook.\n",
        &["x", "y"],
    );
    run.done("A#1", "answer=x")
        .done("A#2", "answer=x")
        .done("B#1", "answer=of-x")
        .done("B#2", "answer=of-y");
    assert_eq!(
        (run.text("A#3"), run.text("A#4")),
        ("x:of-x".to_owned(), "y:of-y".to_owned())
    );
}

#[test]
fn a_record_can_be_written_down_and_read_again() {
    let mut run = with(VOTES, &["x"]);
    run.done("Judge#1", "real=yes");
    let written = serde_json::to_string(&run.run.record).expect("json");
    let read: Record = serde_json::from_str(&written).expect("a record");
    assert_eq!(read, run.run.record);
}

#[test]
fn a_list_starts_no_more_entries_than_a_run_has_steps() {
    let files = vec!["x"; 2 * STEPS_MAX];
    let run = with("# A\n- for each: f in files\n\n{{f}}\n", &files);
    assert_eq!(run.run.record.stages[0].lanes.len(), STEPS_MAX + 1);
    assert_eq!(run.run.state(), State::Failed);
}

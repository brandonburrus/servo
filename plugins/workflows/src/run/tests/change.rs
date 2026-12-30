use super::*;
use crate::run::Changes;

impl Held {
    pub(super) fn to(&mut self, body: &str) -> Result<Changes, Vec<String>> {
        let new = parse(&format!("{FRONT}{body}")).unwrap_or_else(|wrong| panic!("{wrong:?}"));
        assert_eq!(check(&new), []);
        let changes = Changes::between(self.run.workflow(), &new);
        self.run = self.run.changed(&new)?;
        let actions = self.run.advance();
        self.take(&actions);
        Ok(changes)
    }

    #[track_caller]
    pub(super) fn refuses(&mut self, body: &str, why: &str) -> &mut Self {
        let before = self.run.record.clone();
        let wrong = self.to(body).expect_err("it does not fit").join("\n");
        assert!(wrong.contains(why), "{wrong}");
        assert_eq!(self.run.record, before);
        self
    }
}

#[test]
fn a_change_applies_to_steps_that_have_not_started() {
    let mut run = start("# A\nLook.\n# B\nSee {{A.answer}}.\n# C\nEnd.\n");
    run.done("A", "answer=this").works(&["B"]);
    let changes = run
        .to("# A\nLook again.\n# B\nSee.\n# D\nNew: {{B.answer}} {{A.answer}}\n")
        .expect("it fits");
    assert_eq!(changes.added, ["D"]);
    assert_eq!(changes.removed, ["C"]);
    let texts = |name: &str| (name.to_owned(), vec!["text"]);
    assert_eq!(changes.changed, [texts("A"), texts("B")]);
    assert!(changes.front.is_empty() && !changes.raises);
    run.works(&["B"]).done("B", "answer=that").works(&["D"]);
    assert_eq!(run.text("D"), "New: that this");
    run.done("D", "answer=x").is(State::Finished);
}

#[test]
fn what_has_started_stays_where_it_is() {
    let mut run = start("# A\nLook.\n# B\nSee.\n# C\nEnd.\n");
    run.done("A", "answer=this")
        .refuses(
            "# B\nSee.\n# C\nEnd.\n",
            "A has started, so it cannot be removed",
        )
        .refuses(
            "# B\nSee.\n# A\nLook.\n",
            "A has started, so it cannot stand behind B",
        )
        .refuses(
            "# A\nLook.\n# New\nX.\n# B\nSee.\n",
            "New cannot stand before B, which has started",
        )
        .refuses(
            "# A\nLook.\n# G\n## B\nSee.\n",
            "B has started, so it stays in its group",
        )
        .refuses(
            "# A\n- run: ls\n\n# B\nSee.\n",
            "A has started, so it stays what it is",
        )
        .refuses(
            "# A\n- outputs: x (text)\n\nLook.\n# B\nSee.\n",
            "A has started, so it keeps its `outputs`",
        )
        .refuses(
            "# A\nLook.\n# B\n- repeat: 3 times\n\nSee.\n",
            "B has started, so its `for each` and `repeat`",
        );
    let other = parse("---\nname: other\ndescription: x\n---\n# A\nLook.\n").expect("right");
    assert!(run.run.changed(&other).expect_err("a name")[0].contains("workflow save"));
}

#[test]
fn a_loop_changes_from_its_next_round() {
    let body = |first: &str, most: u32| {
        format!(
            "# Improve\n- repeat: up to {most} times, until Judge.ok = yes\n{first}## Write\nWrite.\n\
             ## Judge\n- outputs: ok (yes/no)\n\nJudge.\n## Fix\nFix.\n# End\nEnd.\n"
        )
    };
    let mut run = start(&body("", 2));
    run.done("Write#1", "answer=x");
    run.to(&body("## Plan\nPlan.\n", 2)).expect("it fits");
    // Plan stands before what has begun, so this round goes on without it.
    run.works(&["Judge#1"])
        .done("Judge#1", "ok=no")
        .works(&["Fix#1"])
        .done("Fix#1", "answer=x")
        .works(&["Plan#1"])
        .done("Plan#1", "answer=x")
        .done("Write#2", "answer=x")
        .done("Judge#2", "ok=no")
        .works(&[])
        .is(State::Blocked);
    // Its rounds ran out, and a change allows more.
    assert!(
        run.run
            .redo("Improve")
            .expect_err("no more")
            .contains("workflow change")
    );
    run.to(&body("## Plan\nPlan.\n", 3)).expect("it fits");
    let actions = run.run.redo("Improve").expect("another round");
    run.take(&actions);
    run.works(&["Fix#2"])
        .done("Fix#2", "answer=x")
        .works(&["Plan#2"])
        .done("Plan#2", "answer=x")
        .done("Write#3", "answer=x")
        .done("Judge#3", "ok=yes")
        .works(&["End"]);
}

#[test]
fn steps_that_run_together_get_another_beside_them() {
    let body = |more: &str| format!("# All\n- steps: in parallel\n{more}## A\nA.\n## B\nB.\n");
    let mut run = start(&body(""));
    run.works(&["A", "B"]).done("A", "answer=x");
    run.to(&body("## C\nC.\n")).expect("it fits");
    run.works(&["B", "C"]);
}

#[test]
fn a_new_input_needs_a_default_and_a_limit_can_rise() {
    let file = |front: &str| {
        parse(&format!(
            "---\nname: sample\ndescription: A sample\n{front}---\n# A\nLook.\n"
        ))
        .expect("right")
    };
    let mut old = Run::new(file("limits: { cost: 5, time: 1h }\n"), BTreeMap::new());
    old.advance();
    let wrong = old.changed(&file("inputs:\n  goal (text): x\n"));
    assert!(wrong.expect_err("no value")[0].contains("goal needs a default"));
    let new = old.changed(&file("inputs:\n  goal (text, default all): x\n"));
    let given = new.expect("it fits").inputs()["goal"].text();
    assert_eq!(given, "all");
    let raises = |front: &str| Changes::between(old.workflow(), &file(front)).raises;
    assert!(raises("limits: { cost: 6, time: 1h }\n"));
    assert!(raises("limits: { cost: 5 }\n"));
    assert!(!raises("limits: { cost: 4, time: 1h, tokens: 100 }\n"));
}

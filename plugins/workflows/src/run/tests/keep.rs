use super::*;

const LOOP: &str = "\
# Loop
- repeat: up to 4 times, until Judge.ok = yes

## Fix
- keep agent

Fix it.

## Judge
- outputs: ok (yes/no)

Judge it.
";

impl Held {
    /// The step whose agent goes on with `name`, which works.
    fn before(&self, name: &str) -> Option<String> {
        let before = self.run.goes_on_from(self.work(name))?;
        Some(self.run.name(before))
    }
}

#[test]
fn each_round_goes_to_the_agent_of_the_round_before() {
    let mut held = start(LOOP);
    assert_eq!(held.before("Fix#1"), None);
    held.done("Fix#1", "answer=a").done("Judge#1", "ok=no");
    assert_eq!(held.before("Fix#2").as_deref(), Some("Fix#1"));
    held.done("Fix#2", "answer=a");
    assert_eq!(held.before("Judge#2"), None);
    held.done("Judge#2", "ok=no");
    assert_eq!(held.before("Fix#3").as_deref(), Some("Fix#2"));
}

#[test]
fn a_step_that_is_redone_gets_a_new_agent_and_the_next_round_goes_to_that_one() {
    let mut held = start(LOOP);
    held.done("Fix#1", "answer=a").done("Judge#1", "ok=no");
    held.fails("Fix#2");
    held.run.redo("Fix").expect("it failed");
    assert_eq!(held.before("Fix#3"), None);
    held.done("Fix#3", "answer=a").done("Judge#2", "ok=no");
    assert_eq!(held.before("Fix#4").as_deref(), Some("Fix#3"));
}

#[test]
fn one_that_gave_nothing_is_not_gone_on_with() {
    let mut held = start(LOOP);
    held.fails("Fix#1");
    held.run.skip("Fix").expect("it failed");
    held.done("Judge#1", "ok=no");
    assert_eq!(held.before("Fix#2"), None);
}

#[test]
fn a_round_without_the_step_is_passed_over() {
    let mut held = start(
        "# Loop\n- repeat: up to 4 times, until Judge.ok = yes\n\n\
         ## Judge\n- outputs: ok (yes/no), go (yes/no)\n\nJudge it.\n\n\
         ## Fix\n- keep agent\n- if: Judge.go = yes\n\nFix it.\n",
    );
    held.done("Judge#1", "ok=no go=yes");
    held.done("Fix#1", "answer=a");
    held.done("Judge#2", "ok=no go=no");
    held.done("Judge#3", "ok=no go=yes");
    assert_eq!(held.before("Fix#2").as_deref(), Some("Fix#1"));
}

#[test]
fn each_entry_has_its_own() {
    let mut held = with(
        &format!(
            "# All\n- for each: file in files\n- steps: in parallel\n\n{}",
            LOOP.replace("## ", "### ").replace("# Loop", "## Loop")
        )
        .replace("- steps: in parallel\n", ""),
        &["a", "b"],
    );
    for name in ["Fix#1", "Fix#2"] {
        assert_eq!(held.before(name), None);
        held.done(name, "answer=a");
    }
    held.done("Judge#2", "ok=no").done("Judge#1", "ok=no");
    // The second entry was first to go on.
    assert_eq!(held.before("Fix#3").as_deref(), Some("Fix#2"));
    assert_eq!(held.before("Fix#4").as_deref(), Some("Fix#1"));
}

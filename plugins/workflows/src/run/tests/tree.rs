use super::*;

const ONE: &str = "\
# Build
- worktree
- retry: 1

Build it.

# Merge
Merge {{Build.branch}}.
";

const LOOP: &str = "\
# Work
- for each: file in files
- worktree

## Fix
- repeat: up to 2 times, until Test.passed = yes

### Write
Write {{file}}.

### Test
- run: make test

# End
Take {{Work.branch}}.
";

impl Held {
    /// The worktree that was looked at longest has these commits.
    fn closed(&mut self, branch: Option<&str>) -> &mut Self {
        let tree = self.closing.remove(0);
        let actions = self.run.closed(tree, branch.map(str::to_owned));
        self.take(&actions);
        self
    }

    fn tree(&self, name: &str) -> Option<usize> {
        self.run.tree_of(self.work(name))
    }
}

#[test]
fn what_needs_a_step_waits_until_its_worktree_is_looked_at() {
    let mut held = start(ONE);
    held.done("Build", "answer=a").works(&[]).is(State::Running);
    held.closed(Some("agents/build")).works(&["Merge"]);
    assert_eq!(held.text("Merge"), "Merge agents/build.");
    assert_eq!(held.tree("Merge"), None);
    held.done("Merge", "answer=a").is(State::Finished);
}

#[test]
fn there_is_no_branch_when_nothing_was_committed() {
    let mut held = start(ONE);
    held.done("Build", "answer=a").closed(None);
    assert_eq!(held.text("Merge"), "Merge -.");
}

#[test]
fn a_retry_gets_a_worktree_of_its_own() {
    let mut held = start(ONE);
    let first = held.tree("Build").unwrap();
    held.fails("Build").works(&["Build#2"]);
    let second = held.tree("Build#2").unwrap();
    assert_ne!(first, second);
    assert!(!held.run.needs_tree(first));
    assert!(held.run.needs_tree(second));
    held.fails("Build#2").is(State::Blocked);
    // Somebody can still say what it gave.
    assert!(held.run.needs_tree(second));
    let actions = held.run.skip("Build").unwrap();
    held.take(&actions);
    assert!(!held.run.needs_tree(second));
    held.works(&["Merge"]);
    assert_eq!(held.text("Merge"), "Merge -.");
}

#[test]
fn a_group_has_one_for_each_entry_and_keeps_it_for_every_round() {
    let mut held = with(LOOP, &["a", "b"]);
    let (a, b) = (held.tree("Write#1"), held.tree("Write#2"));
    assert!(a.is_some() && b.is_some() && a != b);
    held.done("Write#1", "answer=x").done("Test#1", "passed=no");
    assert_eq!(held.tree("Write#3"), a);
    held.done("Write#3", "answer=x")
        .done("Test#2", "passed=yes");
    held.done("Write#2", "answer=x")
        .done("Test#3", "passed=yes");
    held.works(&[]);
    assert_eq!(held.closing, [a.unwrap(), b.unwrap()]);
    held.closed(Some("one")).works(&[]).closed(Some("two"));
    assert_eq!(held.text("End"), "Take one,two.");
}

#[test]
fn one_that_was_being_looked_at_is_looked_at_again_after_a_pause() {
    let mut held = start(ONE);
    held.done("Build", "answer=a");
    held.run.pause(State::Interrupted, "Servo exited");
    let tree = held.closing.remove(0);
    let actions = held.run.resume().unwrap();
    assert_eq!(actions, [Action::Close(tree)]);
    held.take(&actions);
    held.closed(Some("it")).works(&["Merge"]);
    // The first look ends as well, and changes nothing.
    assert_eq!(held.run.closed(tree, None), []);
    assert_eq!(held.text("Merge"), "Merge it.");
}

#[test]
fn a_run_that_is_over_needs_none() {
    let mut held = start(ONE);
    let tree = held.tree("Build").unwrap();
    held.run.stop("it was stopped");
    assert!(!held.run.needs_tree(tree));
}

#[test]
fn a_group_that_is_ended_early_has_its_branch_as_well() {
    let body = "\
# Race
- worktree
- steps: in parallel
- stop when: Fast.passed = yes

## Fast
- run: fast

## Slow
- run: slow

# End
Take {{Race.branch}}.
";
    let mut held = start(body);
    held.done("Fast", "passed=yes")
        .works(&[])
        .is(State::Running);
    assert_eq!(held.stopped, ["Slow"]);
    held.closed(Some("it")).works(&["End"]);
    assert_eq!(held.text("End"), "Take it.");
}

#[test]
fn a_loop_that_ran_out_and_is_taken_as_it_is_has_its_branch() {
    let body = "\
# Fix
- worktree
- repeat: up to 1 time, until Test.passed = yes

## Test
- run: make test

# End
Take {{Fix.branch}}.
";
    let mut held = start(body);
    held.done("Test#1", "passed=no").is(State::Blocked);
    let actions = held.run.finish("Fix", &BTreeMap::new()).unwrap();
    held.take(&actions);
    held.works(&[]).closed(Some("it")).works(&["End"]);
    assert_eq!(held.text("End"), "Take it.");
}

#[test]
fn a_step_that_has_started_cannot_lose_its_worktree() {
    let held = start(ONE);
    let without = parse(&format!(
        "{FRONT}{}",
        ONE.replace("- worktree\n", "")
            .replace("{{Build.branch}}", "it")
    ));
    let wrong = held.run.changed(&without.unwrap()).unwrap_err();
    assert!(wrong[0].contains("get or lose its `worktree`"), "{wrong:?}");
}

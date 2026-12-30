use super::*;
use crate::parse;

const FRONT: &str = "---\nname: sample\ndescription: A sample\ninputs:\n  topic (text): a\n  \
                     rounds (number, default 3): b\n  most (number, optional): c\n  \
                     files (list): d\n---\n";

fn problems(body: &str) -> Vec<String> {
    let workflow = parse(&format!("{FRONT}{body}")).unwrap_or_else(|wrong| panic!("{wrong:?}"));
    check(&workflow)
        .into_iter()
        .map(|problem| problem.text)
        .collect()
}

fn fits(body: &str) {
    assert_eq!(problems(body), Vec::<String>::new(), "{body}");
}

fn wrong(body: &str, why: &str) {
    match problems(body).as_slice() {
        [one] => assert!(one.contains(why), "{body}: {one}"),
        many => panic!("{body}: {many:?}"),
    }
}

#[test]
fn the_patterns_of_the_format_fit() {
    // Routing.
    fits(
        "# Sort\n- outputs: kind (one of bug, feature)\n\n{{topic}}\n# Fix\n- if: Sort.kind = bug\n\nFix.\n\
          # Reply\n{{Fix.answer}}\n",
    );
    // Pipeline.
    fits(
        "# Convert\n- for each: file in files\n- at once: {{rounds}}\n## Rewrite\n{{file}}\n## Test\n- run: npm test\n\
          ## Tidy\n- if: Test.passed = no\n\n{{Test.output}} {{file}}\n# Sum\n{{Tidy.answer}}\n",
    );
    // A lead that hands out work, and reads what the round before gave.
    fits(
        "# Work\n- repeat: up to 8 times, until Lead.done = yes\n## Lead\n- outputs: done (yes/no), tasks (list)\n\n\
          {{Do.answer}}\n## Do\n- for each: task in Lead.tasks\n\n{{task}}\n",
    );
    // Two sides that answer each other.
    fits(
        "# Debate\n- repeat: 4 times\n## Argue\n- steps: in parallel\n### For\n{{Against.answer}}\n### Against\n{{For.answer}}\n\
          # Judge\n{{all For.answer}} {{Against.answer}}\n",
    );
    // Votes on each finding.
    fits(
        "# Find\n- for each: angle in security, speed\n- outputs: findings (list of file, problem)\n\n{{angle}}\n\
          # Verify\n- for each: finding in Find.findings\n- keep if: at least 2 of Refute.real = yes\n\
          ## Refute\n- repeat: 3 times, in parallel\n- outputs: real (yes/no)\n\n{{finding.problem}} {{finding}}\n\
          # Fix\n- for each: real in Verify.kept\n\n{{real.file}}\n# Report\n{{Verify.kept}}\n",
    );
    // The first that works.
    fits(
        "# Try\n- repeat: 3 times, in parallel\n- stop when: any of Test.passed = yes\n- keep if: Test.passed = yes\n\
          - retry: 0 or skip\n## Write\nWrite.\n## Test\n- run: make\n# Take\n- if: any of Test.passed = yes\n\n{{Try.output}}\n",
    );
    // Until nothing is new.
    fits(
        "# Hunt\n- repeat: up to {{rounds}} times, until Search.new = 0, 2 times in a row\n- retry: 0 or skip\n\
          ## Search\n- outputs: found (list), new (number)\n\n{{all Search.found}}\n\
          # Report\n- if: Hunt.failed = no and Search.new < {{rounds}}\n\n{{all Search.found}}\n",
    );
}

#[test]
fn a_result_has_to_be_there_by_then() {
    wrong(
        "# A\n{{B.answer}}\n# B\nLook.\n",
        "`B` runs after this step",
    );
    wrong("# A\n{{A.answer}}\n", "`A` runs together with this step");
    wrong(
        "# G\n- steps: in parallel\n## A\nLook.\n## B\n{{A.answer}}\n",
        "`A` runs at the same time as",
    );
    wrong(
        "# G\n## A\nLook.\n## B\n{{G.answer}}\n",
        "`G.answer` is not there yet",
    );
    fits("# A\n- repeat: 3 times\n\n{{A.answer}}\n");
    // Entries that run together do not see each other.
    wrong(
        "# A\n- repeat: 3 times, in parallel\n\n{{A.answer}}\n",
        "together with",
    );
}

#[test]
fn a_name_has_to_stand_for_something() {
    wrong("# A\n{{topics}}\n", "did you mean `topic`");
    wrong("# A\n{{other_thing}}\n", "neither an input nor an entry");
    wrong(
        "# Plan\nLook.\n# A\n{{Plam.answer}}\n",
        "did you mean `Plan`",
    );
    wrong(
        "# Plan\nLook.\n# A\n{{Plan.tasks}}\n",
        "`Plan` gives no `tasks`, but answer",
    );
    wrong(
        "# Plan\n- outputs: tasks (list)\n\nLook.\n# A\n{{Plan.answer}}\n",
        "but tasks",
    );
    wrong(
        "# A\n- for each: file in files\n\n{{file.name}}\n",
        "is a text and has no `name`",
    );
    wrong(
        "# P\n- outputs: tasks (list of title)\n\nLook.\n# A\n- for each: task in P.tasks\n\n{{task.name}}\n",
        "has no `name`, but title",
    );
    wrong(
        "# A\n- for each: file in files\n\nLook.\n# B\n{{file}}\n",
        "neither an input nor an entry",
    );
    wrong(
        "# A\nLook.\n# B\n{{all A.answer}}\n",
        "runs in no such loop",
    );
    wrong(
        "# A\nLook.\n# B\n{{A.kept}}\n",
        "needs a `for each` with `keep if`",
    );
    wrong(
        "# A\n- retry: 0 or skip\n\nLook.\n# B\n{{A.failed}}\n",
        "only for conditions",
    );
}

#[test]
fn a_problem_in_a_text_has_the_line_of_that_text() {
    let text = format!("{FRONT}# A\nOne {{{{topic}}}}\ntwo\n\nthree {{{{nothing}}}}\n");
    let problems = check(&parse(&text).expect("a workflow"));
    assert_eq!(
        (problems[0].line, problems[0].step.as_deref()),
        (14, Some("A"))
    );
    let text = format!("{FRONT}# A\nOne\ntwo {{{{\n");
    assert_eq!(check(&parse(&text).expect("a workflow"))[0].line, 12);
}

#[test]
fn a_condition_compares_what_can_be_compared() {
    let sort = "# S\n- outputs: kind (one of bug, idea), n (number), all_of (list), ok (yes/no)\n\nLook.\n";
    for (condition, why) in [
        ("S.kind = question", "has to be one of bug, idea"),
        ("S.kind < bug", "only numbers have an order"),
        ("S.n = many", "has to be a number"),
        ("S.ok = maybe", "has to be yes or no"),
        ("S.all_of = a", "is a list"),
        ("any of S.ok = yes", "there is only one"),
        ("S.failed = yes", "retry: 0 or skip"),
        ("S.ok = {{rounds}}", "has to be yes or no, as"),
        ("nothing = yes", "neither an input"),
        ("B.answer = yes", "together with"),
    ] {
        wrong(&format!("{sort}# B\n- if: {condition}\n\nLook.\n"), why);
    }
    for condition in [
        "S.kind = BUG",
        "S.n >= {{rounds}}",
        "topic = a",
        "S.ok != no or S.n < 0.5",
    ] {
        fits(&format!("{sort}# B\n- if: {condition}\n\nLook.\n"));
    }
}

#[test]
fn many_results_need_a_word_that_counts_them() {
    let judge = "# J\n- repeat: 3 times, in parallel\n- outputs: real (yes/no)\n\nLook.\n";
    wrong(
        &format!("{judge}# B\n- if: J.real = yes\n\nLook.\n"),
        "there are many of `J.real`",
    );
    fits(&format!(
        "{judge}# B\n- if: most of J.real = yes\n\nLook.\n"
    ));
    wrong(
        "# G\n- repeat: up to 3 times, until A.answer = yes\n## A\n- for each: f in files\n\nLook.\n",
        "there are many",
    );
    // Inside one entry there is one of each, and `stop when` looks over all of them.
    fits(
        "# G\n- for each: f in files\n- keep if: A.passed = yes\n- stop when: any of A.passed = yes\n## A\n- run: make\n\
          ## B\n- if: A.passed = no\n\nLook.\n",
    );
}

#[test]
fn a_condition_on_its_own_steps_names_one_of_them() {
    wrong(
        "# B\nLook.\n# G\n- repeat: up to 3 times, until B.answer = yes\n## A\nLook.\n",
        "or of a step below it",
    );
}

#[test]
fn entries_come_from_a_list_and_have_names_of_their_own() {
    wrong(
        "# A\n- for each: f in topic\n\nLook.\n",
        "the input `topic` is none",
    );
    wrong(
        "# A\n- for each: f in nothing\n\nLook.\n",
        "a list that is written out has a comma",
    );
    wrong(
        "# A\nLook.\n# B\n- for each: f in A.answer\n\nLook.\n",
        "`A.answer` is none",
    );
    wrong(
        "# A\n- for each: f in C.lines\n\nLook.\n",
        "there is no step `C`",
    );
    wrong(
        "# A\n- for each: topic in files\n\nLook.\n",
        "a name that nothing around it has",
    );
    wrong(
        "# A\n- for each: f in files\n## B\n- for each: f in a, b\n\nLook.\n",
        "nothing around it has",
    );
    wrong(
        "# f\n- for each: f in files\n\nLook.\n",
        "cannot have the name of a step",
    );
    let itself = problems("# A\n- for each: f in f.g\n\nLook.\n");
    assert!(itself[0].contains("cannot come from itself"), "{itself:?}");
    // Many texts are a list too.
    fits("# A\n- repeat: 3 times, in parallel\n\nLook.\n# B\n- for each: f in A.answer\n\n{{f}}\n");
}

#[test]
fn a_count_comes_from_a_number_that_is_there() {
    wrong(
        "# A\n- repeat: {{topic}} times\n\nLook.\n",
        "has to be a number here",
    );
    wrong(
        "# A\n- repeat: {{most}} times\n\nLook.\n",
        "needs a default here",
    );
    wrong("# A\n- repeat: {{other}} times\n\nLook.\n", "is no input");
}

#[test]
fn a_result_cannot_have_a_name_that_servo_gives() {
    wrong(
        "# A\n- outputs: failed (yes/no)\n\nLook.\n",
        "which Servo gives",
    );
    wrong(
        "# A\n- run: make\n- outputs: lines (list)\n",
        "which Servo gives",
    );
}

#[test]
fn a_group_gives_what_its_steps_give_and_the_last_of_a_name_counts() {
    fits(
        "# G\n## A\n- outputs: x (list)\n\nLook.\n## B\n- outputs: x (number)\n\nLook.\n# C\n- if: G.x > 1\n\nLook.\n",
    );
    wrong(
        "# G\n## A\n- outputs: x\n\nLook.\n# C\n{{G.y}}\n",
        "`G` gives no `y`, but x",
    );
}

#[test]
fn a_command_with_a_value_where_it_could_run_does_not_fit() {
    fits("# Test\n- run: cargo test {{topic}}\n");
    wrong(
        "# Test\n- run: bash -c {{topic}}\n",
        "`run`: a value cannot be an argument of `bash`",
    );
}

#[test]
fn a_file_is_an_input_and_a_result() {
    let read = |body: &str| parse(&format!("---\nname: s\ndescription: d\n{body}"));
    let workflow = read("inputs:\n  at (file): Where\n---\n# A\n{{at}}\n").expect("a workflow");
    assert_eq!(check(&workflow), []);
    let text = "---\n# A\n- outputs: at (file), shot (image)\n\nGo.\n# B\n{{A.at}} {{A.shot}}\n";
    assert_eq!(check(&read(text).expect("a workflow")), []);
}

#[test]
fn an_agent_is_kept_for_rounds_that_follow_each_other() {
    let keep = "- keep agent\n\nGo.\n";
    fits(&format!("# Go\n- repeat: 3 times\n{keep}"));
    fits(&format!(
        "# All\n- for each: file in files\n## Loop\n- repeat: 3 times\n### Go\n{keep}"
    ));
    wrong(&format!("# Go\n{keep}"), "is for a step in a loop");
    let several = "`Go` starts several; put the loop inside it";
    wrong(
        &format!("# Loop\n- repeat: 3 times\n## Go\n- for each: file in files\n{keep}"),
        several,
    );
    wrong(
        &format!("# Go\n- repeat: 3 times, in parallel\n{keep}"),
        several,
    );
}

#[test]
fn a_worktree_does_not_stand_in_another() {
    let text = "---\nname: sample\ndescription: A sample\n---\n# A\n- worktree\n\n## B\n- worktree\n\nDo it.\n";
    let wrong = check(&crate::parse(text).unwrap());
    assert!(
        wrong[0].text.contains("cannot stand inside `A`"),
        "{wrong:?}"
    );
}

#[test]
fn a_script_gives_names_to_its_steps_only() {
    let group = |step: &str, after: &str| {
        format!(
            "# Try\n- next: next.py\n- at most: {{{{rounds}}}} steps\n- outputs: best (text)\n\
             ## One\n- inputs: start (text)\n- outputs: commit (text)\n{step}\n{after}"
        )
    };
    fits(&group(
        "From {{start}} for {{topic}}.",
        "# End\n{{Try.best}}\n",
    ));
    fits(
        &group("From {{One.commit}}.", "")
            .replace("- outputs: commit", "- repeat: 2 times\n- outputs: commit"),
    );
    wrong(&group("Go.", "# End\n{{start}}\n"), "`start` is neither");
    wrong(
        &group("Go.", "# End\n{{One.commit}}\n"),
        "only the script of `Try` gets `One.commit`",
    );
    wrong(
        &group("Go.", "## Two\n{{One.commit}}\n"),
        "only the script of `Try` gets `One.commit`",
    );
    wrong(
        &group("Go.", "").replace("start (text)", "topic (text)"),
        "`topic` needs a name that nothing around it has",
    );
    wrong(
        &group("Go.", "").replace("next.py", "next.py {{topic}}"),
        "`next`",
    );
}

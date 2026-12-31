use super::*;
use crate::condition::{Operand, Sign};

const FRONT: &str = "---\nname: sample\ndescription: A sample\n---\n";

fn read(body: &str) -> Workflow {
    parse(&format!("{FRONT}{body}")).unwrap_or_else(|problems| panic!("{problems:?}"))
}

/// The one problem of `body`, whose line counts from its own first one.
fn wrong(body: &str) -> (u32, String) {
    match parse(&format!("{FRONT}{body}")).expect_err(body).as_slice() {
        [one] => (one.line - 4, one.text.clone()),
        many => panic!("{body}: {many:?}"),
    }
}

#[test]
fn a_whole_file_becomes_steps() {
    let workflow = parse(
        r"---
name: improve
description: Improve a file until it scores high enough
inputs:
  file (text): The file to improve
  focus (one of clarity, speed, default speed): What matters most
  score (number, default 8): The score to reach
  notes (optional):
uses: { agents: [reviewer], skills: [writing] }
limits: { cost: 10.5, tokens: 1000, requests: 20, time: 8 hours }
---

# Improve
- repeat: up to 5 times, until Judge.score >= {{score}}, 2 times in a row
- retry: 0 or skip

## Judge
- agent: reviewer
- read only
- effort: high
- outputs: score (number), findings (list of title, risk (one of low, high))

Score {{file}}.

- This list is part of the task.

## Fix
- run: cargo fix: --all
- time limit: 90s
",
    )
    .expect("a workflow");
    assert_eq!(workflow.name, "improve");
    let [file, focus, score, notes] = workflow.inputs.as_slice() else {
        panic!("four inputs");
    };
    assert!(!file.optional && file.about == "The file to improve" && file.line == 5);
    assert_eq!(focus.default, Some(Value::Choice("speed".to_owned())));
    assert_eq!(score.default, Some(Value::Number(8.0)));
    assert!(notes.optional && notes.default.is_none() && notes.field.ty == Type::Text);
    assert_eq!((workflow.agents.len(), workflow.skills.len()), (1, 1));
    assert_eq!(workflow.limits.spend.cost_micros, Some(10_500_000));
    assert_eq!(workflow.limits.time, Some(Duration::from_secs(8 * 3600)));

    let improve = &workflow.steps[0];
    let Some(Repeat::Until {
        most,
        until,
        in_a_row,
    }) = &improve.repeat
    else {
        panic!("a loop");
    };
    assert_eq!((most, *in_a_row), (&Count::Fixed(5), 2));
    assert_eq!(until.terms[0].sign, Sign::AtLeast);
    assert_eq!(until.terms[0].right, Operand::Name("score".to_owned()));
    assert_eq!(
        improve.retry,
        Some(Retry {
            times: 0,
            then: Then::Skip
        })
    );

    let [judge, fix] = improve.steps() else {
        panic!("two steps");
    };
    assert_eq!((judge.line, judge.outputs.len()), (17, 2));
    let Kind::Agent {
        task,
        task_line,
        read_only,
        effort,
        ..
    } = &judge.kind
    else {
        panic!("an agent");
    };
    assert_eq!(task, "Score {{file}}.\n\n- This list is part of the task.");
    assert_eq!((*task_line, *read_only, effort.is_some()), (23, true, true));
    assert_eq!(
        fix.kind,
        Kind::Command {
            line: "cargo fix: --all".to_owned()
        }
    );
    assert_eq!(fix.time_limit, Some(Duration::from_secs(90)));
}

#[test]
fn each_way_to_run_many_is_read() {
    let steps = read(
        "# A\n- for each: angle in security, new code\n- at once: 4\nLook.\n\
         # B\n- for each: file in A.answer\nLook.\n\
         # C\n- for each: file in files\nLook.\n\
         # D\n- repeat: 3 times, in parallel\nLook.\n\
         # E\n- repeat: {{rounds}} times\nLook.\n\
         # F\n- steps: in parallel\n- stop when: any of G.answer = yes\n## G\nLook.\n",
    )
    .steps;
    let written = vec!["security".to_owned(), "new code".to_owned()];
    assert_eq!(
        steps[0].each.as_ref().expect("entries").from,
        Entries::Written(written)
    );
    assert_eq!(steps[0].at_once, Some(Count::Fixed(4)));
    let from = |at: usize| &steps[at].each.as_ref().expect("entries").from;
    assert!(matches!(from(1), Entries::Result(from) if from.to_string() == "A.answer"));
    assert_eq!(*from(2), Entries::Input("files".to_owned()));
    let times = |count, parallel| Some(Repeat::Times { count, parallel });
    assert_eq!(steps[3].repeat, times(Count::Fixed(3), Parallel::Yes));
    assert_eq!(
        steps[4].repeat,
        times(Count::Input("rounds".to_owned()), Parallel::No)
    );
    assert!(
        matches!(&steps[5].kind, Kind::Group { parallel: Parallel::Yes, steps, .. } if steps.len() == 1)
    );
}

#[test]
fn a_heading_in_a_code_block_is_text() {
    let steps =
        read("# A\nRun this:\n\n```sh\n# not a step\n```\n~~~~\n```\n# nor this\n~~~~\n# B\nGo.\n")
            .steps;
    assert_eq!(
        steps
            .iter()
            .map(|step| step.name.as_str())
            .collect::<Vec<_>>(),
        ["A", "B"]
    );
}

#[test]
fn a_file_can_have_windows_line_ends_and_a_mark_in_front() {
    let text = format!("\u{feff}{FRONT}# A\n- read only\n\nLook.\n").replace('\n', "\r\n");
    let workflow = parse(&text).expect("a workflow");
    assert!(matches!(&workflow.steps[0].kind, Kind::Agent { task, .. } if task == "Look."));
}

#[test]
fn what_is_wrong_with_a_setting_is_told_on_its_line() {
    for (setting, why) in [
        ("readonly", "did you mean `read only`"),
        ("read only: yes", "stands alone"),
        (
            "temperature: 1",
            "is not a setting; if this list is part of the task",
        ),
        ("model:", "`model` needs a value"),
        ("ask: yes", "`ask` needs 2 to 20 choices"),
        ("ask: yes, yes", "twice"),
        ("worktree: yes", "stands alone"),
        ("effort: very high", "single token"),
        ("skills: a,,b", "a name is missing"),
        ("outputs: Score (number)", "`Score` cannot be a name"),
        ("for each: file", "write it as"),
        ("for each: File in a, b", "`File` cannot be a name"),
        ("for each: file in a,, b", "an entry is missing"),
        ("for each: file in Two words", "write it as"),
        ("repeat: often", "write it as"),
        ("repeat: 0 times", "write it as"),
        ("repeat: 3 times, together", "write it as"),
        ("repeat: up to 3 times", "write it as"),
        (
            "repeat: up to 3 times, until A.b = yes, 1 time in a row",
            "2 times in a row",
        ),
        ("at once: many", "is not a whole number from 1"),
        ("at once: {{A.b}}", "is not an input"),
        ("retry: twice", "a whole number from 0"),
        ("retry: 2 or wait", "`2 or skip`"),
        ("time limit: soon", "`10 minutes`"),
        ("time limit: 0s", "`10 minutes`"),
        ("if: Check", "compares nothing"),
    ] {
        // `at once` needs entries to be about.
        let many = if setting.starts_with("at once") {
            "- for each: f in a, b\n"
        } else {
            ""
        };
        let (line, text) = wrong(&format!("# A\n- {setting}\n{many}\nLook.\n"));
        assert!(text.contains(why), "{setting}: {text}");
        assert_eq!(line, 2, "{setting}");
    }
}

#[test]
fn settings_that_do_not_go_together_are_refused() {
    for (body, why) in [
        ("# A\n", "has no text"),
        ("# A\n- run: ls\n\nLook.\n", "is a command"),
        (
            "# A\n- run: ls\n- model: opus\n",
            "a command cannot have `model`",
        ),
        ("# A\n- ask: yes, no\n", "which is what the user is asked"),
        (
            "# A\n- ask: yes, no\n- for each: a in b, c\n\nGo on?\n",
            "a question to the user cannot have `for each`",
        ),
        (
            "# A\n- ask: yes, no\n- run: ls\n\nGo on?\n",
            "a question to the user cannot have `run`",
        ),
        ("# A\n- ask: yes, no\n## B\nLook.\n", "cannot have `ask`"),
        (
            "# A\nLook.\n## B\nLook.\n",
            "is a step with headings below it",
        ),
        ("# A\n- read only\n## B\nLook.\n", "cannot have `read only`"),
        (
            "# A\n- steps: in parallel\n\nLook.\n",
            "cannot have `steps`",
        ),
        (
            "# A\n- repeat: up to 3 times, until A.answer = yes\n\nLook.\n",
            "headings below it can",
        ),
        (
            "# A\n- repeat: 3 times\n- for each: a in b, c\n\nLook.\n",
            "put one of them on a group",
        ),
        ("# A\n- at once: 2\n\nLook.\n", "`at once` needs"),
        (
            "# A\n- keep if: A.answer = yes\n- repeat: 2 times\n\nLook.\n",
            "`keep if` needs",
        ),
        (
            "# A\n- stop when: B.answer = yes\n## B\nLook.\n",
            "run in parallel",
        ),
        (
            "# A\n- model: a\n- model: b\n\nLook.\n",
            "`model` is there twice",
        ),
    ] {
        let (_, text) = wrong(body);
        assert!(text.contains(why), "{body}: {text}");
    }
}

#[test]
fn headings_have_rules() {
    for (body, line, why) in [
        ("Hello\n# A\nLook.\n", 1, "before the first heading"),
        ("# A.b\nLook.\n", 1, "has to be letters"),
        ("# A\nLook.\n# a\nLook.\n", 3, "already used on line 5"),
        ("# A\n### B\nLook.\n", 2, "one level above"),
        ("", 0, "there is no step"),
    ] {
        let (at, text) = wrong(body);
        assert!(text.contains(why), "{body}: {text}");
        assert_eq!(at, line, "{body}");
    }
}

#[test]
fn the_front_matter_has_rules() {
    for (front, why) in [
        ("description: x", "`name` is missing"),
        ("name: x", "`description` is missing"),
        ("name: Big\ndescription: x", "a lowercase letter"),
        (
            "name: x\ndescription: x\ninput: {}",
            "did you mean `inputs`",
        ),
        ("name: x\ndescription: x\nsetup: make {{a}}", "`setup`"),
        (
            "name: x\ndescription: x\nuses: { agent: [a] }",
            "did you mean `agents`",
        ),
        (
            "name: x\ndescription: x\nuses: { agents: a }",
            "needs a list",
        ),
        ("name: x\ndescription: x\nuses: a", "`uses` needs"),
        ("name: x\ndescription: x\nlimits: 10", "`limits` needs"),
        (
            "name: x\ndescription: x\nlimits: { cost: 0 }",
            "the limit `cost` needs a number",
        ),
        (
            "name: x\ndescription: x\nlimits: { time: 3 }",
            "needs `8 hours`",
        ),
        (
            "name: x\ndescription: x\nlimits: { money: 3 }",
            "`money` is not a limit",
        ),
        (
            "name: x\ndescription: x\ninputs: a",
            "`inputs` needs one line",
        ),
        (
            "name: x\ndescription: x\ninputs:\n  A (text): b",
            "the input `A (text)`",
        ),
        (
            "name: x\ndescription: x\ninputs:\n  a (list, default b): b",
            "cannot have a default",
        ),
        (
            "name: x\ndescription: x\ninputs:\n  a (number, default b): b",
            "the default has to be",
        ),
        (
            "name: x\ndescription: x\ninputs:\n  a (text): b\n  a (number): b",
            "is there twice",
        ),
        ("name: x\ndescription: a\nsetup: a: b", "needs quotes"),
    ] {
        let problems = parse(&format!("---\n{front}\n---\n# A\nLook.\n")).expect_err(front);
        assert!(problems[0].text.contains(why), "{front}: {problems:?}");
    }
    assert!(
        parse("# A\n").expect_err("no front")[0]
            .text
            .contains("begin with `---`")
    );
    assert!(
        parse("---\nname: a\n").expect_err("open")[0]
            .text
            .contains("is not closed")
    );
}

#[test]
fn everything_wrong_is_told_at_once_in_the_order_of_the_file() {
    let body = "# A\n- worktre\n- model:\n\nLook.\n# B\n";
    let problems = parse(&format!("{FRONT}{body}")).expect_err("three");
    let lines: Vec<u32> = problems.iter().map(|problem| problem.line).collect();
    assert_eq!(lines, [6, 7, 10]);
    assert_eq!(problems[2].step.as_deref(), Some("B"));
}

#[test]
fn only_a_step_that_changes_something_gets_a_worktree() {
    for (setting, why) in [
        ("read only", "changes nothing"),
        ("ask: a, b", "cannot have `worktree`"),
        ("run: ls", "cannot have `worktree`"),
    ] {
        let text = format!(
            "---\nname: sample\ndescription: A sample\n---\n# A\n- worktree\n- {setting}\n\nDo it.\n"
        );
        let wrong = parse(&text).unwrap_err();
        let told = wrong
            .iter()
            .any(|wrong| wrong.line == 6 && wrong.text.contains(why));
        assert!(told, "{wrong:?}");
    }
}

#[test]
fn a_script_and_another_workflow_have_their_settings() {
    let text = "---\nname: x\ndescription: x\nsetup: make\nuses: { workflows: [a] }\n---\n\
                # Try\n- next: next.py --fast\n- at most: {{n}} steps\n- outputs: best (text)\n\
                ## One\n- inputs: from (text), size (number)\nGo.\n\
                # Use\n- workflow: a\n- with: topic = a, b, count = 3, all = {{all One.x}}\n";
    let workflow = parse(text).expect("it is right");
    assert_eq!(workflow.workflows, ["a"]);
    assert_eq!(workflow.setup, Some(("make".to_owned(), 4)));
    let Kind::Group {
        next: Some(next), ..
    } = &workflow.steps[0].kind
    else {
        panic!("{:?}", workflow.steps[0].kind);
    };
    assert_eq!(next.line, "next.py --fast");
    assert_eq!(next.most, Count::Input("n".to_owned()));
    let takes = &workflow.steps[0].steps()[0].takes;
    assert_eq!(takes[1].ty, Type::Number);
    let Kind::Uses { name, with, .. } = &workflow.steps[1].kind else {
        panic!("{:?}", workflow.steps[1].kind);
    };
    assert_eq!(name, "a");
    assert_eq!(
        with[0],
        ("topic".to_owned(), With::Written("a, b".to_owned()))
    );
    assert_eq!(with[1], ("count".to_owned(), With::Written("3".to_owned())));
    assert!(matches!(&with[2].1, With::Result(_, true)));
}

#[test]
fn their_settings_are_refused_where_they_mean_nothing() {
    for (body, why) in [
        ("# A\n- next: n.py\nGo.\n", "next"),
        ("# A\n- next: n.py\n## B\nGo.\n", "at most"),
        ("# A\n- at most: 3 steps\n## B\nGo.\n", "at most"),
        ("# A\n- next: n.py\n- at most: 3\n## B\nGo.\n", "at most"),
        (
            "# A\n- next: n.py\n- at most: 3 steps\n- steps: in parallel\n## B\nGo.\n",
            "steps",
        ),
        ("# A\n- inputs: x (text)\nGo.\n", "inputs"),
        ("# A\n## B\n- inputs: x (text)\nGo.\n", "inputs"),
        ("# A\n- workflow: b\nGo.\n", "text"),
        ("# A\n- workflow: b\n## C\nGo.\n", ""),
        ("# A\n- with: a = 1\nGo.\n", "with"),
        (
            "# A\n- workflow: b\n- with: a\n",
            "topic = {{topic}}, count = 3",
        ),
        (
            "# A\n- workflow: b\n- with: a = 1, a = 2\n",
            "`a` is there twice",
        ),
        ("# A\n- workflow: b\n- with: a =\n", "`a` has no value"),
        ("# A\n- workflow: b\n- with: a = x {{b}}\n", "a"),
        ("# A\n- workflow: ../b\n", "workflow"),
    ] {
        let problems = parse(&format!("{FRONT}{body}")).expect_err(body);
        let all: Vec<&str> = problems.iter().map(|problem| &*problem.text).collect();
        assert!(all.join("\n").contains(why), "{body}: {all:?}");
    }
}

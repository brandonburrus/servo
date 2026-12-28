use std::sync::Arc;

use super::*;
use crate::live;
use crate::testing::{Reply, Stage};

const TEXT: &str = "\
---
name: sort-out
description: Find problems and fix them
inputs:
  goal (text, optional): What to look at
---

# Find
- outputs: files (list), size (one of small, big)

Find them.

# Ship it
- if: Find.size = big

Ship it.

# Work
- for each: file in Find.files

## Fix
- outputs: note (text)

Fix {{file}}.

## Test
- run: printf 'one\\ntwo'

# Tell

Tell how it went.
";

/// It waits for the repair of one step, while another works.
async fn blocked() -> Arc<Stage> {
    let stage = Stage::new("sort-out", TEXT, |step, spec| match step {
        "Find" => Reply::Gives("files=a.rs\nfiles=b.rs\nfiles=c.rs\nsize=small"),
        _ if spec.task.contains("a.rs") => Reply::Gives("note=a line"),
        _ if spec.task.contains("b.rs") => Reply::Says("I cannot do this."),
        _ => Reply::Works,
    });
    let (code, said) = stage.workflow(&["start", "sort-out"]).await;
    assert_eq!(code, 0, "{said}");
    let settled = || {
        let moment = live::of(stage.as_ref()).unwrap().moment();
        let run = &moment.run;
        run.repairs().len() == 1 && run.working().len() == 1 && moment.stored.steps.len() >= 5
    };
    for _ in 0..500 {
        if settled() {
            return stage;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("it is {}", stage.workflow(&["show"]).await.1);
}

/// Text without the times in it, and with one space for many.
fn timeless(text: &str) -> String {
    let is_time = |word: &str| {
        let word = word.trim_end_matches(',');
        word.ends_with('s') && word.starts_with(|c: char| c.is_ascii_digit())
    };
    let lines = text.lines().map(|line| {
        let words = line.split_whitespace();
        let words = words.map(|word| if is_time(word) { "TIME" } else { word });
        words.collect::<Vec<_>>().join(" ")
    });
    lines.collect::<Vec<_>>().join("\n")
}

#[tokio::test]
async fn a_run_is_shown_as_a_table() {
    let stage = blocked().await;
    let (_, table) = stage.workflow(&["show"]).await;
    let table = timeless(&table);
    for part in [
        "sort-out: running, TIME",
        "STEP STATE AGENT TIME RESULTS",
        "Find finished 1 TIME 3 files, size small",
        "Fix#2 failed 3 TIME",
        "for b.rs: it ended without handing back its results",
        "for a.rs: note a line",
        "Tell waiting",
    ] {
        assert!(table.contains(part), "{part} is not in\n{table}");
    }
}

#[tokio::test]
async fn one_step_is_shown_in_full() {
    let stage = blocked().await;
    let show = async |step: &str| stage.workflow(&["show", step]).await;
    let (code, find) = show("find").await;
    assert_eq!(code, 0);
    assert_eq!(
        find.trim_end(),
        "Find: finished\n\nAGENT\n1\n\nTASK\nFind them.\n\nRESULTS\nfiles: a.rs\nb.rs\nc.rs\nsize: \
         small\n\nLAST WORDS\ndone"
            .replace("files: a.rs", "files:\na.rs")
    );
    let (_, test) = show("Test").await;
    assert!(test.contains("COMMAND\nprintf"), "{test}");
    assert!(test.contains("RESULTS\none\ntwo"), "{test}");
    // One that ran several times has to be named in full.
    let (code, many) = show("Fix").await;
    assert_eq!(code, 2);
    assert!(
        many.contains("Fix was started several times: Fix"),
        "{many}"
    );
    let failed = live::of(stage.as_ref()).unwrap().moment();
    let failed = failed.run.name(failed.repairs()[0]);
    let (_, fix) = show(&failed).await;
    assert!(fix.contains("failed, because it ended without"), "{fix}");
    assert!(fix.contains("ENTRY\nb.rs"), "{fix}");
    assert!(fix.contains("LAST WORDS\nI cannot do this."), "{fix}");
    for (step, says) in [
        ("Tell", "Tell has not started"),
        ("Ship it", "Ship it did not run"),
        ("Dance", "no step is called Dance"),
    ] {
        let (code, said) = show(step).await;
        assert_eq!(code, 2);
        assert!(said.contains(says), "{said}");
    }
}

#[tokio::test]
async fn the_state_beside_a_message_has_no_words_of_a_step() {
    let stage = blocked().await;
    let moment = live::of(stage.as_ref()).unwrap().moment();
    let text = timeless(&beside_message(&moment));
    let failed = moment.run.name(moment.repairs()[0]);
    let running = moment.run.name(moment.run.working()[0]);
    assert_eq!(
        text,
        format!(
            "Workflow sort-out: running for TIME\nFind finished\nShip it skipped\nWork 3 \
             entries: 1 finished, 2 running\nTell waiting\nRunning now: \
             {running}\nFailed, needs you or the user: {failed}\nFor more: workflow show, or \
             workflow show {failed}"
        )
    );
    // Over the prompt it is the group, of which one has ended.
    assert_eq!(at(&moment.run), Some(WorkflowAt::new("Work 1 of 3", true)));
    for word in ["b.rs", "cannot", "a line"] {
        assert!(!text.contains(word), "{word} is in\n{text}");
    }
}

#[tokio::test]
async fn a_run_is_printed_for_programs() {
    let stage = blocked().await;
    let (_, json) = stage.workflow(&["show", "--json"]).await;
    let json: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(json["workflow"], "sort-out");
    assert_eq!(json["state"], "running");
    let steps = json["steps"].as_array().unwrap();
    let find = |state: &str| steps.iter().filter(|step| step["state"] == state).count();
    assert_eq!((find("failed"), find("finished")), (1, 4), "{json:#}");
    let fix = steps
        .iter()
        .find(|step| step["entry"] == "b.rs" && step["agent"].is_string());
    assert!(
        fix.unwrap()["reason"]
            .as_str()
            .unwrap()
            .contains("without handing back")
    );
    let tell = steps.iter().find(|step| step["id"] == "Tell").unwrap();
    assert_eq!(
        tell["after"],
        serde_json::json!(["Work#1", "Work#2", "Work#3"])
    );
    let tests = steps.iter().filter(|step| step["kind"] == "command");
    let after: Vec<_> = tests
        .map(|step| step["after"][0].as_str().unwrap())
        .collect();
    assert_eq!(after, ["Fix#1", "Fix#2", "Fix#3"], "{json:#}");
    assert_eq!(steps[0]["outputs"]["size"], "small");
}

#[test]
fn long_texts_are_cut() {
    assert_eq!(brief("one\ntwo", 80), "one...");
    assert_eq!(brief(&"a".repeat(90), 80).chars().count(), 80);
    assert_eq!(quoted("Ship it"), "\"Ship it\"");
    assert_eq!(quoted("Find"), "Find");
}

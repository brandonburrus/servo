use std::sync::Arc;

use servo_agent_plugin_sdk::{PageAct, PageContent, SessionHandle};

use super::*;
use crate::live;
use crate::page::tests::{convert, screen};
use crate::page::visualize;
use crate::testing::{Desk, Reply, Stage};

/// The Mermaid of a diagram without its clocks.
fn text(diagram: &Diagram) -> String {
    let mut diagram = diagram.clone();
    let is_clock =
        |text: &str| text.ends_with('s') && text.starts_with(|it: char| it.is_ascii_digit());
    for cell in diagram.boxes.iter_mut().flat_map(|each| &mut each.state) {
        if is_clock(&cell.text) {
            cell.text = "time".to_owned();
        }
    }
    diagram.mermaid()
}

#[tokio::test]
async fn each_entry_has_boxes_of_its_own() {
    let stage = convert().await;
    let moment = live::of(stage.as_ref()).unwrap().moment();
    let (diagram, folds) = screen(&stage).chart(&moment, None);
    assert!(!folds);
    assert_eq!(
        text(&diagram),
        "\
flowchart LR
  b0[\"Find<br/>✓ time\"]
  b7[\"Tell<br/>○ waiting\"]
  subgraph g0[\"Convert: 1 of 3 ended\"]
    b1[\"Rewrite: a.js<br/>✓ time\"]
    b2[\"Test: a.js<br/>✓ time\"]
    b3[\"Rewrite: b.js<br/>✓ time\"]
    b4[\"Test: b.js<br/>✕ failed\"]
    b5[\"Rewrite: c.js<br/>◆ time\"]
    b6[\"Test<br/>○ waiting\"]
  end
  b1 --> b2
  b3 --> b4
  b5 --> b6
  b0 --> g0
  g0 --> b7"
    );
    assert_eq!(diagram.start, 4, "it opens on the one that failed");
    let failed = &diagram.boxes[4];
    assert_eq!(failed.about.text, "it exited with code 1");
    let actions: Vec<&str> = failed.actions.iter().map(|it| it.id.as_str()).collect();
    assert_eq!(actions, [OPEN, REDO, SKIP]);
    let actions: Vec<&str> = diagram.actions.iter().map(|it| it.id.as_str()).collect();
    assert_eq!(actions, [FOLD, STOP, crate::page::DEFINITION]);
}

#[tokio::test]
async fn folded_entries_are_counted() {
    let stage = convert().await;
    let moment = live::of(stage.as_ref()).unwrap().moment();
    let (diagram, _) = screen(&stage).chart(&moment, Some(true));
    assert_eq!(
        text(&diagram),
        "\
flowchart LR
  b0[\"Find<br/>✓ time\"]
  b3[\"Tell<br/>○ waiting\"]
  subgraph g0[\"Convert: 1 of 3 ended\"]
    b1[\"Rewrite<br/>✓2 ◆1\"]
    b2[\"Test<br/>✓1 ✕1\"]
  end
  b1 --> b2
  b0 --> g0
  g0 --> b3"
    );
}

const LOOP: &str = "\
---
name: improve
description: Judge and fix until it is good
---

# Improve
- repeat: up to 5 times, until Judge.score >= 8

## Judge
- outputs: score (number)

Score it.

## Fix

Fix it.

# Search
- for each: place in docs, issues

Look in {{place}}.

# Count
- run: wc -l notes.md
";

#[tokio::test]
async fn a_loop_has_an_arrow_back() {
    let stage = Stage::new("improve", LOOP, |step, _| {
        match step.split('#').next().unwrap_or(step) {
            "Judge" => Reply::Gives("score=5"),
            _ => Reply::Works,
        }
    });
    // From the file, before it runs.
    let (desk, acts) = Desk::new();
    drop(acts);
    let session: Arc<dyn SessionHandle> = Arc::clone(&stage) as _;
    let none = visualize(&stage.workflows, &desk, Arc::clone(&session), "").await;
    assert!(
        none.unwrap_err()
            .message()
            .contains("no workflow is running")
    );
    visualize(&stage.workflows, &desk, Arc::clone(&session), "improve")
        .await
        .unwrap();
    let drawn = |desk: &Desk| {
        let pages = desk.seen.pages.lock().unwrap();
        match &pages.last().unwrap().content {
            PageContent::Diagram(diagram) => text(diagram),
            _ => panic!("another page"),
        }
    };
    assert_eq!(
        drawn(&desk),
        "\
flowchart LR
  b2[\"Search<br/>for each of docs, issues\"]
  b3{{\"Count<br/>wc -l notes.md\"}}
  subgraph g0[\"Improve: up to 5 times\"]
    b0[\"Judge<br/>agent\"]
    b1[\"Fix<br/>agent\"]
  end
  b0 --> b1
  b1 --> b0
  g0 --> b2
  b2 --> b3"
    );

    stage.workflow(&["start", "improve"]).await;
    for _ in 0..200 {
        if stage
            .tasks()
            .iter()
            .any(|(step, _)| step.starts_with("Fix"))
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let (desk, acts) = Desk::new();
    drop(acts);
    visualize(&stage.workflows, &desk, Arc::clone(&session), "")
        .await
        .unwrap();
    let running = drawn(&desk);
    assert!(running.contains("Improve: round 1 of 5"), "{running}");
    assert!(running.contains("Fix<br/>◆ time"), "{running}");
    assert!(running.contains("Search<br/>○ waiting"), "{running}");

    // A surface without pages gets it as text.
    let desk = Desk::plain();
    visualize(&stage.workflows, &desk, session, "")
        .await
        .unwrap();
    let printed = desk.seen.printed.lock().unwrap().join("");
    assert!(
        printed.starts_with("```mermaid\nflowchart LR\n"),
        "{printed}"
    );
}

#[tokio::test]
async fn the_person_folds_repairs_and_reads_an_output() {
    let stage = convert().await;
    let (desk, acts) = Desk::new();
    let moment = live::of(stage.as_ref()).unwrap().moment();
    let (diagram, _) = screen(&stage).chart(&moment, None);
    let failed = vec![diagram.boxes[4].id.clone()];
    for (action, on) in [(FOLD, Vec::new()), (OPEN, failed.clone()), (SKIP, failed)] {
        acts.send(PageAct::new(action, on)).unwrap();
    }
    drop(acts);
    let session: Arc<dyn SessionHandle> = Arc::clone(&stage) as _;
    visualize(&stage.workflows, &desk, session, "convert-files")
        .await
        .unwrap();

    let pages = desk.seen.pages.lock().unwrap();
    let boxes: Vec<usize> = pages
        .iter()
        .filter_map(|page| match &page.content {
            PageContent::Diagram(diagram) => Some(diagram.boxes.len()),
            _ => None,
        })
        .collect();
    assert_eq!(boxes, [8, 4, 4, 4]);
    let output = pages.iter().find_map(|page| match &page.content {
        PageContent::Parts(parts) => Some((page.title.clone(), format!("{parts:?}"))),
        _ => None,
    });
    let (title, output) = output.expect("the output of the test");
    assert_eq!(title, "Test: b.js");
    assert!(output.contains("$ echo testing"), "{output}");
    assert_eq!(desk.seen.said.lock().unwrap().len(), 1);
}

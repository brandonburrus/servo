use std::time::Duration;

use servo_agent_plugin_sdk::{PageAct, PageAnswer, PageContent, SessionHandle, WorkflowState};

use super::*;
use crate::live;
use crate::testing::{Desk, LATER, Reply, Stage};

const CONVERT: &str = "\
---
name: convert-files
description: Move files to TypeScript
inputs:
  folder (text, default src): Where they are
---

# Find
- outputs: files (list)

List the files in {{folder}}.

# Convert
- for each: file in Find.files
- at once: 3

## Rewrite

Rewrite {{file}}.

## Test
- run: echo testing {{file}}; test {{file}} != b.js

# Tell

Say how it went.
";

pub(super) async fn convert() -> Arc<Stage> {
    let stage = Stage::new("convert-files", CONVERT, |step, spec| {
        match step.split('#').next().unwrap_or(step) {
            "Find" => Reply::Gives("files=a.js\nfiles=b.js\nfiles=c.js"),
            "Rewrite" if spec.task.contains("c.js") => Reply::Works,
            _ => Reply::Says("Done with it."),
        }
    });
    let (code, said) = stage.workflow(&["start", "convert-files"]).await;
    assert_eq!(code, 0, "{said}");
    for _ in 0..500 {
        let live = live::of(stage.as_ref()).expect("a run");
        let moment = live.moment();
        let tested = show::rows(&moment.run);
        let tested = tested.iter().filter(|row| row.name.starts_with("Test#"));
        let ended = tested.filter(|row| row.state != Progress::Running && row.work.is_some());
        if ended.count() == 2 {
            return stage;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the tests of a.js and b.js did not end");
}

fn browser(page: &Page) -> &Browser {
    match &page.content {
        PageContent::Browser { browser, .. } => browser,
        _ => panic!("another page"),
    }
}

fn rows(page: &Page) -> Vec<String> {
    let rows = browser(page).rows.iter();
    let rows = rows.map(|row| {
        let says = row.cells.first().map(|cell| cell.text.as_str());
        // A clock is another one each time.
        let says = says.filter(|says| !says.ends_with('s') || says.contains(' '));
        let inside = if row.within.is_some() { "  " } else { "" };
        let line = format!(
            "{inside}{} {} {}",
            row.mark.text,
            row.text,
            says.unwrap_or("")
        );
        // A heading has no sign.
        let line = line
            .strip_prefix(' ')
            .filter(|_| row.mark.text.is_empty())
            .unwrap_or(&line);
        line.trim_end().to_owned()
    });
    rows.collect()
}

pub(super) fn screen(stage: &Stage) -> Screen {
    let moment = live::of(stage).expect("a run").moment();
    let found = stage.workflows.list().found;
    let working = moment.run.working();
    let heard = working.iter().map(|work| (*work, "one\n\ntwo".to_owned()));
    Screen::new(
        vec![Arc::new(moment)],
        Arc::new(found),
        heard.collect(),
        Arc::new(str::to_owned),
    )
}

fn said(parts: &[PagePart]) -> String {
    let lines = parts.iter().filter_map(|part| match part {
        PagePart::Text { text, .. } | PagePart::Note { text } => Some(text.clone()),
        PagePart::Heading { text, .. } => Some(format!("[{text}]")),
        PagePart::Field { name, value, .. } => Some(format!("{name}: {value}")),
        PagePart::Command { text } => Some(format!("$ {text}")),
        PagePart::Preview { title, text } => Some(format!("<{title}> {text}")),
        _ => None,
    });
    lines.collect::<Vec<_>>().join("\n")
}

#[tokio::test]
async fn the_page_opens_on_the_step_that_needs_a_decision() {
    let stage = convert().await;
    let page = screen(&stage).opening();
    assert_eq!(
        rows(&page),
        [
            "Running",
            "◆ Convert Files 4 finished, 1 running, 1 failed",
            "  ✓ Find",
            "  ✓ Convert: a.js",
            "  ✓   Rewrite: a.js",
            "  ✓   Test: a.js",
            "  ◆ Convert: b.js",
            "  ✓   Rewrite: b.js",
            "  ✕   Test: b.js needs your input",
            "  ◆ Convert: c.js",
            "  ◆   Rewrite: c.js",
            "  ○   Test",
            "  ○ Tell",
            "You can start",
            "❯ Convert Files",
        ]
    );
    let start = &browser(&page).rows[browser(&page).start];
    assert_eq!(start.text, "  Test: b.js");
    assert_eq!(start.cells[0].text, "needs your input");
    let actions: Vec<&str> = start.actions.iter().map(|it| it.id.as_str()).collect();
    assert_eq!(actions, [REDO, SKIP]);
    assert_eq!(browser(&page).actions[0].id, STOP);
}

#[tokio::test]
async fn a_question_that_waits_is_what_the_page_opens_on() {
    let text = "---\nname: ask\ndescription: Ask\n---\n\n# Look\n- run: echo 3 files\n\n\
                # Approve\n- ask: go ahead, change it\n\nMerge {{Look.output}}?\n";
    let stage = Stage::new("ask", text, |_, _| Reply::Works);
    stage.answers.lock().unwrap().push_back(LATER);
    stage.workflow(&["start", "ask"]).await;
    stage.stands(WorkflowState::Blocked).await;
    let screen = screen(&stage);
    let page = screen.opening();
    let row = &browser(&page).rows[browser(&page).start];
    assert_eq!(
        (row.mark.text.as_str(), row.text.as_str()),
        ("?", "Approve")
    );
    assert_eq!(row.cells[0].text, "needs your input");
    assert!(
        row.actions.is_empty(),
        "the question itself takes the answer"
    );
    let details = said(&screen.work_details(&screen.runs[0], 1));
    for says in [
        "State: Waits for your answer",
        "[Question]\nMerge 3 files?",
        "Choices: go ahead, change it",
    ] {
        assert!(details.contains(says), "{details}");
    }
    let moment = live::of(stage.as_ref()).unwrap().moment();
    let (diagram, _) = screen.chart(&moment, None);
    assert_eq!(
        diagram.boxes.last().unwrap().state[1].text,
        "needs your input"
    );

    // A stop takes the question away.
    live::of(stage.as_ref()).unwrap().stop_for_owner().await;
    stage.stands(WorkflowState::Stopped).await;
}

#[tokio::test]
async fn the_details_say_what_a_step_does_and_how_it_goes() {
    let stage = convert().await;
    let screen = screen(&stage);
    let details = |text: &str| {
        let row = screen.rows.iter().position(|row| row.text == text);
        said(&screen.read(row.unwrap_or_else(|| panic!("no {text}")), Sheet::Details))
    };
    let failed = details("  Test: b.js");
    assert!(failed.contains("State: Failed"), "{failed}");
    assert!(failed.contains("exited with code 1"), "{failed}");
    assert!(failed.contains("$ echo testing 'b.js'"), "{failed}");
    assert!(failed.contains("<Output> testing b.js"), "{failed}");
    assert!(failed.contains("r runs it again"), "{failed}");

    let works = details("  Rewrite: c.js");
    assert!(works.contains("Rewrite c.js."), "{works}");
    assert!(works.contains("<Transcript> one\ntwo"), "{works}");

    let ended = details("Find");
    assert!(ended.contains("[Results]"), "{ended}");
    assert!(ended.contains("<Last words> done"), "{ended}");

    let waits = details("Tell");
    assert_eq!(waits, "State: Waiting for its turn");

    let group = details("Convert: b.js");
    assert!(group.contains("Test: b.js: failed"), "{group}");

    let run = details("Convert Files");
    assert!(run.contains("folder: src"), "{run}");

    assert_eq!(screen.find("exited with code 1").len(), 1);
}

#[tokio::test]
async fn the_person_repairs_opens_and_stops() {
    let stage = convert().await;
    let (desk, acts) = Desk::new();
    let seen = Arc::clone(&desk.seen);
    *seen.answer.lock().unwrap() = Some(PageAnswer::Chosen(1));
    let page = screen(&stage).opening();
    let id = |text: &str| {
        let row = browser(&page).rows.iter().find(|row| row.text == text);
        vec![row.unwrap_or_else(|| panic!("no {text}")).id.clone()]
    };
    for (action, row) in [
        (OPEN, "  Rewrite: c.js"),
        (SKIP, "  Test: b.js"),
        // It is not failed any more.
        (REDO, "  Test: b.js"),
        (STOP, "Find"),
    ] {
        acts.send(PageAct::new(action, id(row))).unwrap();
    }
    drop(acts);
    let session: Arc<dyn SessionHandle> = Arc::clone(&stage) as _;
    assert!(attend(&stage.workflows, &desk, session).await);

    assert_eq!(seen.agents.lock().unwrap().len(), 1);
    let said = seen.said.lock().unwrap().clone();
    assert!(said[0].starts_with("Skipped Test #"), "{said:?}");
    assert!(said[1].contains("does not wait for a repair"), "{said:?}");
    assert_eq!(said.last().unwrap(), "Stopped the workflow");
    assert_eq!(
        seen.questions.lock().unwrap()[0].title,
        "Stop the workflow?"
    );
    let logged = stage.logged();
    assert!(
        logged.contains(&"workflow.repaired".to_owned()),
        "{logged:?}"
    );
    assert_eq!(logged.last().unwrap(), "workflow.ended");
    let last = rows(seen.pages.lock().unwrap().last().unwrap());
    assert!(last.contains(&"Past runs".to_owned()), "{last:?}");
}

#[tokio::test]
async fn the_person_goes_on_with_a_run_that_was_cut_off() {
    let stage = convert().await;
    stage.reopen().await;
    let (desk, acts) = Desk::new();
    let seen = Arc::clone(&desk.seen);
    acts.send(PageAct::new(RESUME, Vec::new())).unwrap();
    drop(acts);
    let session: Arc<dyn SessionHandle> = Arc::clone(&stage) as _;
    assert!(attend(&stage.workflows, &desk, session).await);
    let pages = seen.pages.lock().unwrap();
    let actions = &browser(&pages[0]).actions;
    assert!(actions.iter().any(|it| it.id == RESUME), "{actions:?}");
    assert_eq!(seen.said.lock().unwrap()[0], "The workflow goes on");
    assert!(stage.logged().contains(&"workflow.resumed".to_owned()));
}

#[tokio::test]
async fn a_surface_without_pages_is_said_so() {
    let stage = Stage::new("convert-files", CONVERT, |_, _| Reply::Works);
    let session: Arc<dyn SessionHandle> = Arc::clone(&stage) as _;
    assert!(!attend(&stage.workflows, &Desk::plain(), session).await);
}

/// The files page that `row` leads to, from the list or from the diagram of a run.
async fn files_of(stage: &Arc<Stage>, row: String, from_diagram: bool) -> Page {
    let (desk, acts) = Desk::new();
    acts.send(PageAct::new(DEFINITION, vec![row])).unwrap();
    drop(acts);
    let session: Arc<dyn SessionHandle> = Arc::clone(stage) as _;
    match from_diagram {
        true => visualize(&stage.workflows, &desk, session, "")
            .await
            .unwrap(),
        false => assert!(attend(&stage.workflows, &desk, session).await),
    }
    let pages = desk.seen.pages.lock().unwrap();
    let is_files = |page: &&Page| match &page.content {
        PageContent::Browser { browser, .. } => browser.workflow.is_some(),
        _ => false,
    };
    pages.iter().find(is_files).expect("the files").clone()
}

fn read(page: &Page, name: &str) -> PagePart {
    let PageContent::Browser { browser, sheets } = &page.content else {
        panic!("another page");
    };
    let row = browser.rows.iter().position(|row| row.text == name);
    let parts = sheets.read(row.expect("the file"), Sheet::Details);
    parts.into_iter().next().expect("what is in it")
}

#[tokio::test]
async fn the_definition_is_shown_with_every_file_that_belongs_to_it() {
    let text = CONVERT.replace("- outputs: files", "- agent: judge\n- outputs: files");
    let stage = Stage::new("convert-files", &text, |_, _| Reply::Works);
    let folder = stage.path("project/.servo/workflows/convert-files");
    std::fs::create_dir_all(folder.join("scripts")).unwrap();
    std::fs::write(folder.join("scripts/list.py"), "print(1)\n").unwrap();
    std::fs::create_dir_all(stage.path("home/agents")).unwrap();
    std::fs::write(stage.path("home/agents/judge.md"), "Be strict.\n").unwrap();
    let page = files_of(&stage, format!("{WORKFLOW}convert-files"), false).await;
    assert_eq!(page.title, "Convert Files workflow");
    assert_eq!(
        rows(&page),
        [
            "In the workflow".to_owned(),
            format!("· WORKFLOW.md {} lines", text.lines().count()),
            "· scripts/list.py 1 line".to_owned(),
            "From elsewhere".to_owned(),
            "· ~/home/agents/judge.md 1 line".to_owned(),
        ]
    );
    assert_eq!((browser(&page).start, browser(&page).open), (1, false));
    let script = PagePart::Source {
        text: "print(1)\n".to_owned(),
        language: Some("py".to_owned()),
        line: None,
    };
    assert_eq!(read(&page, "scripts/list.py"), script);
    let PageContent::Browser { sheets, .. } = &page.content else {
        panic!("another page");
    };
    assert_eq!(sheets.find("be STRICT"), [4]);
}

#[tokio::test]
async fn the_definition_of_a_run_is_the_one_it_goes_by_at_the_step() {
    let stage = convert().await;
    let file = stage.path("project/.servo/workflows/convert-files/WORKFLOW.md");
    std::fs::write(file, "Something else").unwrap();
    let opening = screen(&stage).opening();
    let mut row = browser(&opening).rows.iter();
    let row = row.rfind(|row| row.text == "  Test: b.js");
    let row = row.expect("the step").id.clone();
    let line = CONVERT.lines().position(|line| line == "## Test");
    for from_diagram in [false, true] {
        let page = files_of(&stage, row.clone(), from_diagram).await;
        assert!(browser(&page).open, "there is no other file");
        let PagePart::Source { text, line: at, .. } = read(&page, "WORKFLOW.md") else {
            panic!("no file");
        };
        assert_eq!(text, CONVERT);
        assert_eq!(at, line.map(|line| line + 1));
    }
    // A workflow that cannot be read can still be looked at.
    let page = files_of(&stage, format!("{WORKFLOW}convert-files"), false).await;
    let PagePart::Source { text, .. } = read(&page, "WORKFLOW.md") else {
        panic!("no file");
    };
    assert_eq!(text, "Something else");
}

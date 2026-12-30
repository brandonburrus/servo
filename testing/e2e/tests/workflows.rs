//! Workflows through the real program: the model starts one, its steps run as agents and
//! commands, and its end reaches the session.

#![cfg(unix)]

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{
    Terminal, Workspace, after, messages, never, runs, says, stderr, text, to, tool_result,
};
use servo_agent_e2e::common::mock::Mock;

const FIX: &str = "\
---
name: fix
description: Fix one thing and check it
inputs:
  what (text): What to fix
---

# Plan
- outputs: parts (list)

Plan how to fix {{what}}.

# Work
- for each: part in Plan.parts

Do the part {{part}}.

# Check
- run: printf 'checked %s' {{what}}
";

/// The user's own workflow, which needs no trusted project, and a session that may start it.
fn workspace() -> Workspace {
    let workspace = Workspace::new();
    let folder = workspace.home.join("workflows/fix");
    std::fs::create_dir_all(&folder).expect("a folder");
    std::fs::write(folder.join("WORKFLOW.md"), FIX).expect("a workflow");
    workspace.configure(&json!({
        "sandbox": {"mode": "none"},
        "permissions": {"commands": {"workflow start fix": "allow"}},
    }));
    workspace
}

fn prompt(request: &Value) -> String {
    text(&messages(request)[0])
}

#[test]
fn a_model_starts_a_workflow_and_hears_of_its_end() {
    let mock = Mock::start(vec![
        to("make it work", runs("workflow start fix 'what=the cart'")),
        to(
            "Plan how to fix the cart.",
            runs("workflow finish parts=one parts=two"),
        ),
        to("Plan how to fix the cart.", says("planned")),
        to("Do the part one.", says("first done")),
        to("Do the part two.", says("second done")),
        to("make it work", says("it is running")),
        to("make it work", says("all is fixed")),
    ]);
    let workspace = workspace();
    let output = workspace.succeeds(&mock, &["run", "make it work"]);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "it is running\nall is fixed\n"
    );

    let coordinator = mock.requests_to("make it work");
    assert!(prompt(&coordinator[0]).contains("- fix (what): Fix one thing and check it"));
    let started = tool_result(&coordinator[1]);
    assert!(started.contains("Started fix."), "{started}");
    let last = messages(coordinator.last().expect("a request"));
    let told = last.iter().map(text).collect::<Vec<_>>().join("\n");
    assert!(
        told.contains("The workflow fix has finished after"),
        "{told}"
    );
    assert!(told.contains("checked the cart"), "{told}");

    let planner = mock.requests_to("Plan how to fix the cart.");
    assert!(
        !prompt(&planner[0]).contains("runs one of these"),
        "a step starts none"
    );
    let task = prompt(&planner[0]);
    assert!(
        task.contains("workflow finish parts=<text> parts=<text>..."),
        "{task}"
    );
    let handed = tool_result(&planner[1]);
    assert!(handed.contains("Handed back."), "{handed}");
}

#[test]
fn nobody_can_say_yes_without_a_terminal() {
    let mock = Mock::start(vec![
        runs("workflow start fix what=it; echo code $?"),
        says("no"),
    ]);
    let workspace = workspace();
    workspace.configure(&json!({"sandbox": {"mode": "none"}}));
    workspace.servo(&mock, &["run", "make it work"]);
    assert_eq!(mock.requests().len(), 2, "no step has run");
    let refused = tool_result(&mock.requests()[1]);
    assert!(!refused.contains("Started"), "{refused}");
}

/// The check before a start has a question too, about a step that nothing keeps from writing.
#[test]
fn a_run_with_nobody_there_does_not_wait_for_an_answer() {
    let mock = Mock::start(vec![
        runs("workflow start fix what=it; echo code $?"),
        says("no"),
    ]);
    let workspace = workspace();
    let file = workspace.home.join("workflows/fix/WORKFLOW.md");
    let text = FIX.replace(
        "- outputs: parts (list)",
        "- read only\n- outputs: parts (list)",
    );
    std::fs::write(&file, text).expect("a workflow");
    workspace.succeeds(&mock, &["run", "--max-time", "20s", "make it work"]);
    assert_eq!(mock.requests().len(), 2, "no step has run");
    let refused = tool_result(&mock.requests()[1]);
    assert!(refused.contains("Plan should only read"), "{refused}");
    assert!(refused.contains("code 2"), "{refused}");
}

#[test]
fn the_shell_lists_shows_and_checks_workflows() {
    let mock = Mock::start(Vec::new());
    let workspace = workspace();
    let said = |args: &[&str]| {
        let output = workspace.succeeds(&mock, args);
        String::from_utf8(output.stdout).expect("text")
    };
    let list = said(&["workflow"]);
    assert!(list.starts_with("NAME") && list.contains("fix"), "{list}");
    let listed: Value = serde_json::from_str(&said(&["workflow", "ls", "--json"])).expect("JSON");
    assert_eq!(listed["workflows"][0]["inputs"][0]["name"], "what");
    let shown = said(&["workflow", "show", "fix"]);
    assert!(
        shown.contains("  Work: for each part in Plan.parts"),
        "{shown}"
    );
    assert_eq!(said(&["workflow", "check", "fix"]), "fix is right.\n");

    let wrong = FIX.replace(
        "- outputs: parts (list)",
        "- outputs: parts (list)\n- agent: nobody",
    );
    workspace.write("drafts/fix/WORKFLOW.md", &wrong);
    let output = workspace.servo(&mock, &["workflow", "check", "./drafts/fix"]);
    assert_eq!(output.status.code(), Some(1));
    let said = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        said.starts_with("fix/WORKFLOW.md:") && said.contains("nobody"),
        "{said}"
    );
    let output = workspace.servo(&mock, &["workflow", "show", "none"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("there is no workflow called none"),
        "{output:?}"
    );
}

#[test]
fn nothing_is_left_of_them_without_the_plugin() {
    let mock = Mock::start(vec![runs("workflow list; echo code $?"), says("no")]);
    let workspace = workspace();
    let off = "workflows.disabled=true";
    workspace.succeeds(&mock, &["-c", off, "run", "make it work"]);
    let requests = mock.requests();
    assert!(
        !prompt(&requests[0]).contains("workflow"),
        "{}",
        prompt(&requests[0])
    );
    let result = tool_result(&requests[1]);
    assert!(result.contains("code 127"), "{result}");
    let output = workspace.servo(&mock, &["-c", off, "workflow", "ls"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("servo plugin enable workflows"),
        "{output:?}"
    );
}

/// What a person at a terminal sees of a run: the form, the start, the page, the diagram, and
/// the end.
#[test]
fn a_person_starts_one_and_watches_it() {
    let mock = Mock::start(vec![
        to(
            "Plan how to fix the cart.",
            runs("workflow finish parts=one parts=two"),
        ),
        to("Plan how to fix the cart.", says("planned")),
        to("Do the part one.", says("first done")),
        to("Do the part two.", never()),
    ])
    .answering_titles("Fixing");
    let workspace = workspace();
    let mut terminal = workspace.terminal(&mock, &[]);
    let shown = |terminal: &Terminal, wanted: &str| {
        terminal.wait_for(wanted);
        if std::env::var_os("SHOW_SCREENS").is_some() {
            std::thread::sleep(std::time::Duration::from_millis(300));
            println!("=== {wanted}\n{}", terminal.text());
        }
    };
    // At the pace of a person: a box takes no `Enter` in its first half second, and a page
    // no letter until the command behind it has heard of the last one.
    let press = |terminal: &mut Terminal, keys: &str| {
        std::thread::sleep(std::time::Duration::from_millis(600));
        terminal.press(keys);
    };
    terminal.enter("/fix");
    shown(&terminal, "What to fix");
    press(&mut terminal, "the cart");
    shown(&terminal, "the cart");
    press(&mut terminal, "\r");
    shown(&terminal, "Started Fix workflow");
    assert!(terminal.text().contains("◆ /fix what=\"the cart\""));
    shown(&terminal, "Workflow: Fix");
    terminal.enter("/workflows");
    shown(&terminal, "Work: two");
    press(&mut terminal, "v");
    shown(&terminal, "c Copy as Mermaid");
    press(&mut terminal, "\u{1b}");
    // The diagram names the step too.
    terminal.wait_until_gone("c Copy as Mermaid");
    shown(&terminal, "Work: two");
    press(&mut terminal, "x");
    shown(&terminal, "Stop the workflow?");
    press(&mut terminal, "\u{1b}[B\r");
    shown(&terminal, "Stopped");
    press(&mut terminal, "\u{1b}");
    shown(&terminal, "Past runs");
    press(&mut terminal, "\u{1b}");
    terminal.wait_until_gone("Past runs");
}

/// The check before a start asks about a step that nothing keeps from writing. The owner runs
/// it anyway, the step is told not to write, and the plan stands above the start.
#[test]
fn a_person_runs_one_anyway_that_the_check_found_something_in() {
    let mock = Mock::start(vec![to("Look at the cart.", never())]).answering_titles("Looking");
    let workspace = workspace();
    let file = workspace.home.join("workflows/fix/WORKFLOW.md");
    let text = "---\nname: fix\ndescription: Look\n---\n\n# Look\n- read only\n\nLook at the \
                cart.\n\n# Check\n- run: npm test\n";
    std::fs::write(&file, text).expect("a workflow");
    let mut terminal = workspace.terminal(&mock, &[]);
    terminal.enter("/fix");
    terminal.wait_for("Look should only read");
    terminal.wait_for("Run anyway");
    terminal.wait_for("Cancel");
    assert!(mock.requests_to("Look at the cart.").is_empty());
    std::thread::sleep(std::time::Duration::from_millis(600));
    // The choice above the one that it opens on, with a sandbox and without.
    terminal.press("k\r");
    terminal.wait_for("before the start");
    terminal.wait_for("Started Fix workflow: Look, Check");
    terminal.wait_for("npm test");
    let text = terminal.text();
    let (line, check) = (text.find("◆ /fix"), text.find("before the start"));
    assert!(line.is_some() && line < check, "{text}");
    terminal.wait_for("Workflow: Fix (Look)");
    if std::env::var_os("SHOW_SCREENS").is_some() {
        println!("{}", terminal.text());
    }
}

/// "Fix it for me" has the model look at the file, with what was found and the line that was
/// typed.
#[test]
fn a_person_has_one_fixed_that_is_broken() {
    let mock = Mock::start(vec![runs("workflow check fix"), says("it is seen to")])
        .answering_titles("Fixing");
    let workspace = workspace();
    let file = workspace.home.join("workflows/fix/WORKFLOW.md");
    std::fs::write(&file, FIX.replace("fix {{what}}", "fix {{waht}}")).expect("a workflow");
    let mut terminal = workspace.terminal(&mock, &[]);
    terminal.enter("/fix what=cart");
    terminal.wait_for("Fix it for me");
    assert!(!terminal.text().contains("Run anyway"));
    std::thread::sleep(std::time::Duration::from_millis(600));
    terminal.press("\r");
    terminal.wait_for("before the start");
    terminal.wait_for("it is seen to");
    let asked = mock.requests();
    let told = messages(&asked[0]).iter().map(text).collect::<String>();
    assert!(told.contains("waht"), "{told}");
    assert!(told.contains("/fix what=cart"), "{told}");
}

/// The model writes a workflow as `workflow guide` says, in the temporary folder of the
/// session, and one in the project, and starts each after a yes.
#[test]
fn a_model_writes_a_workflow_and_starts_it() {
    let text = |name: &str| {
        format!(
            "---\\nname: {name}\\ndescription: Look\\ninputs:\\n  note (file): What to read\\n---\\n\
             # Look\\n\\nLook at it as {name}.\\n"
        )
    };
    let write = |folder: &str, name: &str| {
        let text = text(name);
        format!("mkdir -p {folder}/{name} && printf -- '{text}' > {folder}/{name}/WORKFLOW.md")
    };
    let own = [
        write("$TMPDIR", "first"),
        "echo x > $TMPDIR/note.txt".to_owned(),
        "workflow check $TMPDIR/first".to_owned(),
        "workflow read $TMPDIR/first".to_owned(),
        "workflow start $TMPDIR/first note=$TMPDIR/note.txt".to_owned(),
    ];
    let project = [
        write(".servo/workflows", "second"),
        "workflow start second note=$TMPDIR/note.txt".to_owned(),
    ];
    // An end that comes before the session has read what its command printed wakes nobody, so
    // each agent answers after that.
    let mock = Mock::start(vec![
        to("write them", runs(&own.join(" && "))),
        after(3, to("Look at it as first.", says("first is looked at"))),
        to("write them", says("the first runs")),
        to("write them", runs(&project.join(" && "))),
        after(6, to("Look at it as second.", says("second is looked at"))),
        to("write them", says("the second runs")),
        to("write them", says("both are done")),
    ])
    .answering_titles("Writing");
    let workspace = workspace();
    workspace.configure(&json!({
        "sandbox": {"mode": "none"},
        "permissions": {"mode": "all"},
    }));
    workspace.succeeds(&mock, &["trust", "grant"]);
    let mut terminal = workspace.terminal(&mock, &[]);
    terminal.enter("write them");
    for name in ["first", "second"] {
        terminal.wait_for(&format!("Start the workflow {name}?"));
        std::thread::sleep(std::time::Duration::from_millis(600));
        terminal.press("\u{1b}[B\r");
        terminal.wait_for(&format!("Started {} workflow", title(name)));
    }
    terminal.wait_for("both are done");
    let started = mock.requests_to("write them");
    let printed = tool_result(&started[1]);
    assert!(printed.contains("first is right."), "{printed}");
    assert!(printed.contains("description: Look"), "{printed}");
}

fn title(name: &str) -> String {
    name[..1].to_uppercase() + &name[1..]
}

//! Workflows through the real program: the model starts one, its steps run as agents and
//! commands, and its end reaches the session.

#![cfg(unix)]

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::text as message_text;
use servo_agent_e2e::common::agents::{
    Terminal, Workspace, after, git, messages, never, runs, says, stderr, text, to, tool_result,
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
        terminal.wait_for(&format!("Start {} workflow?", title(name)));
        std::thread::sleep(std::time::Duration::from_millis(600));
        terminal.press("\r");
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

/// The question of a step stays up when the turn that it came in ends.
#[test]
fn a_question_of_a_step_outlives_the_turn() {
    let own = [
        "mkdir $TMPDIR/color",
        "printf -- '---\\nname: color\\ndescription: Ask for a color\\n---\\n\\n# Pick\\n- ask: blue, \
         red\\n\\nWhich color?\\n' > $TMPDIR/color/WORKFLOW.md",
        "workflow start $TMPDIR/color && sleep 1",
    ];
    let mock = Mock::start(vec![
        to("ask me", runs(&own.join(" && "))),
        to("ask me", says("the question is up")),
        to("ask me", says("they have answered")),
    ])
    .answering_titles("Asking");
    let workspace = workspace();
    workspace.configure(&json!({
        "sandbox": {"mode": "none"},
        "permissions": {"mode": "all"},
    }));
    let mut terminal = workspace.terminal(&mock, &[]);
    terminal.enter("ask me");
    terminal.wait_for("Start Color workflow?");
    std::thread::sleep(std::time::Duration::from_millis(600));
    terminal.press("\r");
    terminal.wait_for("Which color?");
    terminal.wait_for("the question is up");
    std::thread::sleep(std::time::Duration::from_millis(600));
    terminal.press("\u{1b}[B\r");
    terminal.wait_for("Color workflow finished");
    terminal.wait_for("they have answered");
}

/// Opening a session again brings back neither the run nor its question by itself. Resuming the
/// run asks again, and the answer finishes it.
#[test]
fn a_run_that_is_resumed_asks_its_question_again() {
    let mock = Mock::start(vec![
        to("ask me", runs("workflow start color && sleep 1")),
        to("ask me", says("the question is up")),
        to("go on", runs("workflow resume && sleep 1")),
        to("go on", says("it is up again")),
        to("go on", says("they have answered")),
    ])
    .answering_titles("Asking");
    let workspace = workspace();
    let text = "---\nname: color\ndescription: Ask for a color\n---\n\n# Pick\n\
                - ask: blue, red\n\nWhich color?\n";
    let folder = workspace.home.join("workflows/color");
    std::fs::create_dir_all(&folder).expect("a folder");
    std::fs::write(folder.join("WORKFLOW.md"), text).expect("a workflow");
    let mut terminal = workspace.terminal(&mock, &[]);
    terminal.enter("ask me");
    terminal.wait_for("Start Color workflow?");
    std::thread::sleep(std::time::Duration::from_millis(600));
    terminal.press("\r");
    terminal.wait_for("the question is up");
    terminal.wait_for("Tab to add additional context");
    terminal.kill();

    let session = workspace.session_of("ask me");
    let mut terminal = workspace.terminal(&mock, &["session", "resume", &session]);
    terminal.wait_for("the question is up");
    terminal.enter("go on");
    terminal.wait_for("it is up again");
    terminal.wait_for("Tab to add additional context");
    std::thread::sleep(std::time::Duration::from_millis(600));
    terminal.press("\u{1b}[B\r");
    terminal.wait_for("Color workflow finished");
    terminal.wait_for("they have answered");
}

/// One agent does both rounds, in one conversation, and hands its results back in each.
#[test]
fn a_step_that_keeps_its_agent_goes_on_with_it() {
    let mock = Mock::start(vec![
        to("make it work", runs("workflow start fix what='the cart'")),
        after(
            3,
            to("Improve the cart.", runs("workflow finish note=first")),
        ),
        to("Improve the cart.", says("one round is done")),
        to("make it work", says("it is running")),
        to("Improve the cart.", runs("workflow finish note=second")),
        to("Improve the cart.", says("both rounds are done")),
        to("make it work", says("all is improved")),
    ]);
    let workspace = workspace();
    let text = "---\nname: fix\ndescription: Improve it\ninputs:\n  what (text): What\n---\n\
                # Loop\n- repeat: 2 times\n\n## Improve\n- keep agent\n- outputs: note\n\n\
                Improve {{what}}.\n\n# Report\n- run: echo it said {{Improve.note}}\n";
    std::fs::write(workspace.home.join("workflows/fix/WORKFLOW.md"), text).expect("a workflow");
    workspace.succeeds(&mock, &["run", "make it work"]);

    let asked = mock.requests_to("Improve the cart.");
    assert_eq!(asked.len(), 4);
    let handed = tool_result(&asked[3]);
    assert!(handed.contains("Handed back."), "{handed}");
    let all = messages(&asked[3])
        .iter()
        .map(message_text)
        .collect::<String>();
    assert!(all.contains("one round is done"), "{all}");
    let last = mock.requests_to("make it work");
    let told = messages(last.last().expect("a request"));
    let told = told.iter().map(message_text).collect::<String>();
    assert!(told.contains("it said second"), "{told}");
}

#[test]
fn a_shell_runs_a_workflow_and_gets_the_answer_of_its_session() {
    let mock = Mock::start(vec![
        to(
            "Plan how to fix the cart.",
            runs("workflow finish parts=one"),
        ),
        to("Plan how to fix the cart.", says("planned")),
        to("Do the part one.", says("first done")),
        to("checked the cart", says("the cart is fixed")),
    ]);
    let workspace = workspace();
    let run = ["run", "--workflow", "fix", "--input", "what=the cart"];
    let output = workspace.succeeds(&mock, &run);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "the cart is fixed\n"
    );
}

#[test]
fn a_shell_is_told_when_a_workflow_does_not_finish() {
    let workspace = workspace();
    let text = "---\nname: fix\ndescription: Fix it\n---\n# Check\n- run: exit 3\n";
    let file = workspace.home.join("workflows/fix/WORKFLOW.md");
    std::fs::write(&file, text).expect("a workflow");
    let mock = Mock::start(vec![says("I cannot repair this")]);
    let run = ["run", "--workflow", "fix"];
    let output = workspace.servo(&mock, &run);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(output.stdout, b"I cannot repair this\n");
    assert!(
        stderr(&output).contains("the workflow is blocked"),
        "{output:?}"
    );

    let limited = text.replace("# Check", "# Look\n\nLook.\n\n# Check");
    std::fs::write(&file, limited).expect("a workflow");
    let mock = Mock::start(vec![to("Look.", runs("true"))]);
    let output = workspace.servo(&mock, &[&run[..], &["--max-requests", "1"]].concat());
    assert_eq!(output.status.code(), Some(4), "{output:?}");
}

#[test]
fn a_workflow_that_cannot_run_is_refused_before_there_is_a_session() {
    let workspace = workspace();
    let mock = Mock::start(Vec::new());
    let refused = |args: &[&str], why: &str| {
        let output = workspace.servo(&mock, &[&["run", "--workflow"], args].concat());
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(stderr(&output).contains(why), "{output:?}");
    };
    refused(&["none"], "there is no workflow called none");
    refused(&["fix"], "what is missing");
    refused(
        &["fix", "--input", "what=it", "a task"],
        "cannot be used with a task",
    );
    let asks = FIX.replace(
        "# Check\n- run:",
        "# Sure\n- ask: yes, no\n\nSure?\n\n# Check\n- run:",
    );
    let file = workspace.home.join("workflows/fix/WORKFLOW.md");
    std::fs::write(file, asks).expect("a workflow");
    refused(
        &["fix", "--input", "what=it"],
        "asks the user something at Sure",
    );
    assert!(!workspace.home.join("sessions").exists() || workspace.logs().is_empty());
}

/// The steps of a group share a worktree, a step hands an image on to a model, and the
/// project's own files stay as they were.
#[test]
fn a_group_works_in_a_worktree_and_an_image_is_handed_on() {
    let workspace = workspace();
    workspace.configure(&json!({
        "sandbox": {"mode": "none"},
        "permissions": {"commands": {"workflow start fix": "allow"}},
        "providers": {"mock": {"capabilities": {"parts": ["text", "image"]}}},
    }));
    let project = &workspace.project;
    git(project, &["init", "-q", "-b", "main"]);
    git(project, &["add", "-A"]);
    git(project, &["commit", "-q", "--allow-empty", "-m", "one"]);
    let text = "---\nname: fix\ndescription: Draw it\n---\n\
                # Work\n- worktree\n\n\
                ## Draw\n- outputs: picture (image)\n\nDraw the cart.\n\n\
                ## Keep\n- run: test -f cart.png && git add . && git -c user.name=A -c user.email=a@b.c commit -qm cart\n\n\
                # Look\nLook at {{Draw.picture}}.\n\n\
                # Report\n- run: echo it is on {{Work.branch}}\n";
    let file = workspace.home.join("workflows/fix/WORKFLOW.md");
    std::fs::write(file, text).expect("a workflow");
    // The first bytes say that it is a PNG.
    let draws =
        "printf '\\211PNG\\r\\n\\032\\nrest' > cart.png && workflow finish picture=cart.png";
    let mock = Mock::start(vec![
        to("make it work", runs("workflow start fix")),
        to("Draw the cart.", runs(draws)),
        to("Draw the cart.", says("drawn")),
        // It is asked about the picture, and leaves it for the next step.
        to("Draw the cart.", says("drawn, for the next step")),
        to("Look at", says("it is a cart")),
        to("make it work", says("it is running")),
        to("make it work", says("all is drawn")),
    ]);
    workspace.succeeds(&mock, &["run", "make it work"]);

    let looks = mock.requests_to("Look at");
    let content = messages(&looks[0]).last().expect("a task")["content"].to_string();
    assert!(
        content.contains("data:image/png;base64,iVBORw0KGgpyZXN0"),
        "{content}"
    );
    let last = mock.requests_to("make it work");
    let told: String = messages(last.last().expect("a request"))
        .iter()
        .map(message_text)
        .collect();
    assert!(told.contains("it is on agents/fix-work"), "{told}");
    assert!(!project.join("cart.png").exists());
    let files = git(project, &["ls-tree", "--name-only", "agents/fix-work"]);
    assert!(files.contains("cart.png"), "{files}");
    // Its commits are on the branch, so the worktree has gone.
    assert!(!workspace.worktree("fix-work").exists());
}

/// A script decides how often a step runs, `setup` made a file that it reads, and what it
/// chose goes on to a workflow of this one's own folder.
#[test]
fn a_script_decides_and_a_workflow_is_a_step() {
    let workspace = workspace();
    let folder = workspace.home.join("workflows/search");
    let write = |name: &str, text: &str| {
        let file = folder.join(name);
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
        std::fs::write(file, text).expect("a file");
    };
    write(
        "WORKFLOW.md",
        "---\nname: search\ndescription: Look for the best\nsetup: printf 2 > rounds.txt\n---\n\
         # Search\n- next: next.py\n- at most: 5 steps\n- outputs: best (number)\n\n\
         ## Try\n- inputs: number (number)\n- outputs: score (number)\n\
         - run: score.py {{number}}\n\n\
         # Report\n- workflow: tell\n- with: best = {{Search.best}}\n",
    );
    write(
        "scripts/score.py",
        "import sys\nprint('{\"score\": %s}' % sys.argv[1])\n",
    );
    write(
        "scripts/next.py",
        "from servo_workflow import run\n\
         print('asked')\n\
         done = run.done('Try')\n\
         rounds = int(open('rounds.txt').read())\n\
         if len(done) < rounds:\n    run.start('Try', number=len(done) + 7)\n\
         else:\n    run.finish(best=run.highest('Try', by='score')[0].score)\n",
    );
    write(
        "workflows/tell/WORKFLOW.md",
        "---\nname: tell\ndescription: Tell it\ninputs:\n  best (number): The best\n---\n\
         # Say\n\nReport that {{best}} was the best.\n",
    );
    let nobody = Mock::start(Vec::new());
    let shown = workspace.succeeds(&nobody, &["workflow", "check", "search"]);
    assert!(shown.status.success(), "{shown:?}");
    let ready = workspace.succeeds(&nobody, &["workflow", "setup", "search"]);
    assert!(stderr(&ready).contains("search is prepared."), "{ready:?}");
    let cache = workspace.home.join("cache/workflows");
    let prepared = || std::fs::read_dir(&cache).expect("a cache").count();
    let before = prepared();

    let mock = Mock::start(vec![
        to("Report that 8 was the best.", says("it is told")),
        after(1, says("the best is 8")),
    ]);
    let output = workspace.succeeds(&mock, &["run", "--workflow", "search"]);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "the best is 8\n");
    assert_eq!(prepared(), before, "it was prepared once");
}

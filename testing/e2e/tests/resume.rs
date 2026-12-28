//! Bringing a stored session back across real processes: from the terminal and from
//! `servo run`, by id, by the words of a title, and from another folder.

#![cfg(unix)]

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::json;
use servo_agent_e2e::common::agents::{Terminal, Workspace, says};
use servo_agent_e2e::common::mock::Mock;

/// `servo -r` opens the session its words, its id, or nothing at all names, with the
/// conversation it already had, and `servo session resume` does the same.
#[test]
fn a_session_opens_in_the_terminal_by_title_by_id_and_as_the_latest() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![
        says("The parser is fixed."),
        says("The docs are tidy."),
    ]);
    work.succeeds(&mock, &["trust", "grant"]);
    work.succeeds(&mock, &["run", "repair the parser"]);
    work.succeeds(&mock, &["run", "tidy the docs"]);
    let parser = work.session_of("repair the parser");

    // First, because reopening the other session makes that one the latest.
    for args in [&["-r"][..], &["session", "resume"][..]] {
        work.terminal(&mock, args).wait_for("The docs are tidy.");
    }
    for args in [
        &["-r", "parser"][..],
        &["-r", &parser][..],
        &["session", "resume", "parser"][..],
    ] {
        let terminal = work.terminal(&mock, args);
        terminal.wait_for("The parser is fixed.");
        assert!(!terminal.text().contains("The docs are tidy."), "{args:?}");
    }
    assert_eq!(work.logs().len(), 2, "a resume starts no session");
}

/// A run continues the session named after `-r`, and a forgotten task sends nothing.
#[test]
fn a_run_continues_the_session_named_after_the_flag() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![says("one"), says("two"), says("three")]);
    work.succeeds(&mock, &["run", "repair the parser"]);
    work.succeeds(&mock, &["run", "tidy the docs"]);
    let parser = work.session_of("repair the parser");

    let lower = parser.to_lowercase();
    work.succeeds(&mock, &["run", "-r", &lower, "run the tests"]);

    let log = serde_json::to_string(&work.log_of("repair the parser")).expect("a log");
    assert!(log.contains("run the tests"), "{log}");

    let alone = work.servo(&mock, &["run", "-r", &parser]);
    let said = String::from_utf8_lossy(&alone.stderr).into_owned();
    assert_eq!(alone.status.code(), Some(2), "{said}");
    assert!(said.contains("looks like a session id"), "{said}");
    assert_eq!(mock.requests().len(), 3, "the lone id was not sent");
}

/// What `servo session ls` lists from `folder` with `flags`, as `id cwd`.
fn listed(work: &Workspace, mock: &Mock, folder: &Path, flags: &[&str]) -> Vec<(String, String)> {
    let mut command = work.command(mock);
    command
        .current_dir(folder)
        .args(["session", "ls", "--json"])
        .args(flags);
    let output = command.output().expect("servo runs");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| {
            let row: serde_json::Value = serde_json::from_str(line).expect("a row");
            let field = |name: &str| row[name].as_str().expect("text").to_owned();
            (field("id"), field("cwd"))
        })
        .collect()
}

/// `--limit` keeps the newest of what the listing would have shown.
#[test]
fn a_limited_listing_shows_the_newest_sessions() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![says("one"), says("two"), says("three")]);
    for task in ["repair the parser", "tidy the docs", "run the tests"] {
        work.succeeds(&mock, &["run", task]);
    }
    let all = listed(&work, &mock, &work.project, &[]);
    assert_eq!(all.len(), 3);
    let two = listed(&work, &mock, &work.project, &["--limit", "2"]);
    assert_eq!(two, all[..2]);
    assert_eq!(two[0].0, work.session_of("run the tests"));
    let more = listed(&work, &mock, &work.project, &["--limit", "9"]);
    assert_eq!(more, all);
}

/// Any folder of a checkout lists the sessions of the whole repository, newest first. A
/// headless run still continues the latest of its own checkout, where that one started.
#[test]
fn a_subfolder_lists_the_repository_and_continues_the_latest_of_its_checkout() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![says("one"), says("two"), says("three")]);
    work.write("api/main.rs", "");
    work.succeeds(&mock, &["run", "repair the parser"]);
    let parser = work.session_of("repair the parser");
    work.succeeds(&mock, &["run", "--worktree=fix", "tidy the docs"]);
    let api = work.project.join("api");

    let docs = work.session_of("tidy the docs");
    let ids = |folder: &Path| -> Vec<String> {
        let rows = listed(&work, &mock, folder, &[]);
        rows.into_iter().map(|(id, _)| id).collect()
    };

    assert_eq!(ids(&api), [docs.clone(), parser.clone()]);
    let mut run = work.command(&mock);
    run.current_dir(&api).args(["run", "-r", "run the tests"]);
    let output = run.output().expect("servo runs");
    assert_eq!(output.status.code(), Some(0), "{output:?}");

    let log = serde_json::to_string(&work.log_of("repair the parser")).expect("a log");
    assert!(log.contains("run the tests"), "{log}");
    assert_eq!(ids(&work.worktree("fix")), [parser, docs]);
}

/// `--cwd` is the folder a person would have gone to first: the session is that
/// project's, and so is the latest one a bare `-r` continues. The file it sends is
/// still the one the person's own shell completed.
#[test]
fn a_run_works_in_the_folder_it_is_given_with_the_callers_files() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![says("{\"done\": true}"), says("two"), says("three")]);
    let caller = work.home.join("notes");
    std::fs::create_dir_all(&caller).expect("a folder");
    std::fs::write(caller.join("spec.pdf"), "%PDF-1.4\n%%EOF\n").expect("a file");
    let project = work.project.to_str().expect("utf8");
    let from_caller = |args: &[&str]| {
        let mut command = work.command(&mock);
        let output = command.current_dir(&caller).args(args).output();
        let output = output.expect("servo runs");
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
    };

    from_caller(&[
        "run",
        "--cwd",
        project,
        "--attach",
        "spec.pdf",
        "repair the parser",
    ]);
    let created = work.log_of("repair the parser")[0].clone();
    assert_eq!(created["cwd"], project);

    from_caller(&["run", "note the plan"]);
    from_caller(&["--cwd", project, "run", "-r", "run the tests"]);
    let log = serde_json::to_string(&work.log_of("repair the parser")).expect("a log");
    assert!(log.contains("run the tests"), "{log}");

    let named = work.servo(&mock, &["--cwd", project, "-r", "parser"]);
    assert_eq!(named.status.code(), Some(2), "{named:?}");
}

/// The options a run takes about its session mean the same in the terminal, for a new
/// session and for one brought back.
#[test]
fn a_terminal_session_starts_and_resumes_on_what_the_command_line_asks() {
    let work = Workspace::repo();
    work.configure(&json!({
        "providers": { "mock": { "capabilities": {
            "reasoning": { "efforts": ["low", "high"] }
        } } }
    }));
    let mock = Mock::start(vec![says("The parser is fixed."), says("The tests pass.")]);
    work.succeeds(&mock, &["trust", "grant"]);

    let mut fresh = work.terminal(
        &mock,
        &["-m", "mock/chosen", "--effort", "high", "--worktree=fix"],
    );
    fresh.wait_for("Working in worktree");
    fresh.enter("repair the parser");
    fresh.wait_for("The parser is fixed.");
    fresh.kill();
    let created = work.log_of("repair the parser")[0].clone();
    assert_eq!(created["cwd"], work.worktree("fix").to_str().expect("utf8"));

    let mut resumed = work.terminal(
        &mock,
        &[
            "session",
            "resume",
            "parser",
            "-m",
            "mock/other",
            "--effort",
            "low",
            "--permissions",
            "manual",
        ],
    );
    resumed.wait_for("The parser is fixed.");
    resumed.enter("run the tests");
    resumed.wait_for("The tests pass.");

    let sent: Vec<_> = mock
        .requests()
        .iter()
        .map(|request| {
            (
                request["model"].clone(),
                request["reasoning_effort"].clone(),
            )
        })
        .collect();
    assert_eq!(
        sent,
        [
            (json!("chosen"), json!("high")),
            (json!("other"), json!("low"))
        ]
    );
    let log = serde_json::to_string(&work.log_of("repair the parser")).expect("a log");
    assert!(log.contains("\"manual\""), "the mode is saved: {log}");

    // What only opening the session can refuse reads as it does on a run.
    for (option, problem) in [
        (
            "--effort=medium",
            "supported: low, high (from your config)\n",
        ),
        ("--worktree=Bad", "Error: Bad is not a worktree name"),
    ] {
        let refused = work.servo(&mock, &[option]);
        let said = String::from_utf8_lossy(&refused.stderr).into_owned();
        assert_eq!(refused.status.code(), Some(2), "{said}");
        assert!(said.contains(problem), "{said}");
        assert_eq!(said.matches("Hint: ").count(), 1, "{said}");
        let run = work.servo(&mock, &["run", option, "x"]);
        assert_eq!(said, String::from_utf8_lossy(&run.stderr), "{option}");
    }
}

/// A session cannot run where nothing is any more. Saying so costs no request, from the
/// terminal, a run, and `/resume` alike, and putting the folder back is enough.
#[test]
fn a_session_whose_folder_is_gone_is_refused_until_it_is_back() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![says("one"), says("two"), says("three")]);
    let api = work.home.join("api");
    std::fs::create_dir_all(&api).expect("a folder");
    let from_api = |args: &[&str]| {
        let mut command = work.command(&mock);
        let output = command.current_dir(&api).args(args).output();
        assert!(output.expect("servo runs").status.success(), "{args:?}");
    };
    from_api(&["run", "repair the parser"]);
    let id = work.session_of("repair the parser");
    let moved = work.home.join("moved");
    std::fs::rename(&api, &moved).expect("the folder moves");

    for args in [
        &["-r", &id][..],
        &["session", "resume", &id][..],
        &["run", "-r", &id, "run the tests"][..],
    ] {
        let refused = work.servo(&mock, args);
        let said = String::from_utf8_lossy(&refused.stderr).into_owned();
        assert_eq!(refused.status.code(), Some(2), "{args:?}: {said}");
        let named = format!("runs in {}, which no longer exists", work.shown(&api));
        assert!(said.contains(&named), "{args:?}: {said}");
        assert!(said.contains("Hint: "), "{args:?}: {said}");
    }
    work.succeeds(&mock, &["trust", "grant"]);
    let mut terminal = work.terminal(&mock, &[]);
    terminal.wait_for("mock/");
    terminal.enter(&format!("/resume {id}"));
    terminal.wait_for("no longer exists");
    terminal.kill();
    assert_eq!(mock.requests().len(), 1, "nothing was sent for a refusal");

    std::fs::rename(&moved, &api).expect("the folder comes back");
    work.succeeds(&mock, &["run", "-r", &id, "run the tests"]);
    let log = serde_json::to_string(&work.log_of("repair the parser")).expect("a log");
    assert!(log.contains("run the tests"), "{log}");
}

/// `servo -p` sends its text as if it had been typed in the field: a message starts a
/// turn, in the worktree a first message is moved to, while `!` and `/` lines run here.
#[test]
fn a_first_message_is_read_as_a_typed_line() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![says("The parser is fixed."), says("The tests pass.")]);
    work.succeeds(&mock, &["trust", "grant"]);

    let shell = work.terminal(&mock, &["-p", "!echo out-$((20 + 3))"]);
    shell.wait_for("out-23");
    drop(shell);
    let auto = ["-c", "worktree.auto=true"];
    let slash = [&auto[..], &["--prompt", "/rename Night shift"]].concat();
    let named = work.terminal(&mock, &slash);
    named.wait_for("Night shift");
    drop(named);
    let checkouts = work.git(&["worktree", "list"]);
    assert_eq!(checkouts.lines().count(), 1, "a command makes no worktree");
    assert!(mock.requests().is_empty(), "neither line was sent");

    let message = [&auto[..], &["-p", "repair the parser"]].concat();
    let opened = work.terminal(&mock, &message);
    opened.wait_for("The parser is fixed.");
    drop(opened);
    let created = work.log_of("repair the parser")[0].clone();
    assert_ne!(created["cwd"], work.project.to_str().expect("utf8"));

    let parser = work.session_of("repair the parser");
    let again = work.terminal(&mock, &["-r", &parser, "-p", "run the tests"]);
    again.wait_for("The tests pass.");
    drop(again);
    let log = serde_json::to_string(&work.log_of("repair the parser")).expect("a log");
    assert!(log.contains("run the tests"), "{log}");
}

/// The trust question comes before a first message, and leaving there sends nothing.
#[test]
fn a_first_message_waits_for_the_trust_question() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![says("The parser is fixed.")]);
    let ask = || {
        let mut command = work.command(&mock);
        command.args(["-p", "repair the parser"]);
        let terminal = Terminal::start(&command);
        terminal.wait_for("Trust this project?");
        terminal
    };

    let mut declined = ask();
    declined.press("\x1b");
    declined.wait_to_end();
    assert!(mock.requests().is_empty(), "nothing was sent");
    assert!(work.logs().is_empty(), "and no session started");

    let mut trusted = ask();
    // Nothing is marked at first, and a key sent before the question has stood a moment is
    // ignored, so the arrow is pressed until the mark is up.
    let give_up = Instant::now() + Duration::from_secs(20);
    while !trusted.text().contains("\u{203a} Trust") {
        assert!(Instant::now() < give_up, "{}", trusted.text());
        trusted.press("\x1b[B");
        std::thread::sleep(Duration::from_millis(700));
    }
    trusted.enter("");
    trusted.wait_for("The parser is fixed.");
}

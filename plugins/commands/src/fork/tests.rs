use serde_json::json;
use servo_agent_sdk::protocol::{ForkWorkspace, ForkedFiles};
use servo_agent_sdk::{PriceTable, ResumeTarget};

use super::*;
use crate::builtins;
use crate::testing::{Fake, Manager, Said, does_its_work, named};

/// `/fork` copies this session at its latest finished turn, opens the copy,
/// and shows it, saying how to come back to the source.
#[tokio::test]
async fn a_fork_is_made_opened_and_shown() {
    let manager = Arc::new(Manager::opening(&["a plugin had something to say"]));
    let surface = Said::over(manager.clone());
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "fork").expect("`/fork` is a command");

    command
        .run("", &surface, Fake::worked())
        .await
        .expect("a fork is not an error");

    assert_eq!(manager.forked(), vec![ForkOpts::new("fake")]);
    assert_eq!(
        manager.resumed(),
        vec![ResumeTarget::Id("forked".to_owned())],
        "the fork is what is opened"
    );
    assert_eq!(surface.switched(), vec!["fake".to_owned()]);
    assert_eq!(
        surface.warned(),
        vec!["a plugin had something to say".to_owned()],
        "what the fork's session warned of is a warning"
    );
    assert_eq!(
        surface.said(),
        vec!["Forked fake at turn 2 into forked; /resume fake goes back to the source".to_owned(),]
    );
}

/// Its turn goes on without the surface, which only looks at the copy.
#[tokio::test]
async fn a_session_in_a_process_of_its_own_is_forked_during_a_turn() {
    let manager = Arc::new(Manager::opening(&[]));
    let surface = Said::over(manager.clone());
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "fork").expect("`/fork` is a command");
    command
        .run("", &surface, Fake::in_a_later_turn(true))
        .await
        .expect("a fork is not an error");
    assert_eq!(manager.forked(), vec![ForkOpts::new("fake")]);
    assert_eq!(surface.switched(), vec!["fake".to_owned()]);
}

/// A turn named on the line is the turn the fork ends on, and a turn that
/// did not simply complete is said to have ended the way it did.
#[tokio::test]
async fn a_fork_at_a_named_turn_says_how_that_turn_ended() {
    let manager = Arc::new(Manager::opening(&[]));
    let surface = Said::over(manager.clone());
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "fork").expect("`/fork` is a command");

    command
        .run(" 1 ", &surface, Fake::worked())
        .await
        .expect("a fork is not an error");

    assert_eq!(manager.forked(), vec![ForkOpts::new("fake").at(1)]);
    assert_eq!(
        surface.said(),
        vec![
            "Forked fake at turn 1 (interrupted) into forked; /resume fake goes back to the source"
                .to_owned()
        ]
    );
}

/// What `/fork` cannot do is said in the transcript, and nothing is forked or
/// switched to: a line that is not a turn, a session in the middle of one, and
/// a session with no finished turn.
#[tokio::test]
async fn a_fork_that_cannot_be_made_here_says_why() {
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "fork").expect("`/fork` is a command");
    let usage = USAGE;
    let first_turn = Arc::into_inner(Fake::mid_turn()).expect("nobody else has it");
    let first_turn = Arc::new(Fake {
        surfaces: Some(1),
        ..first_turn
    });
    let cases: [(&str, Arc<Fake>, &str); 11] = [
        ("two", Fake::worked(), usage),
        ("0", Fake::worked(), usage),
        ("1 2", Fake::worked(), usage),
        ("--here --here", Fake::worked(), usage),
        ("--there", Fake::worked(), usage),
        ("--files", Fake::worked(), usage),
        ("--files then", Fake::worked(), usage),
        ("--files now --files now", Fake::worked(), usage),
        (
            "",
            Fake::in_a_later_turn(false),
            "This session is running a turn; interrupt it with Esc, then fork",
        ),
        ("", first_turn, "This session has no finished turn to fork"),
        (
            "",
            Fake::ready(),
            "This session has no finished turn to fork",
        ),
    ];
    for (args, session, said) in cases {
        let manager = Arc::new(Manager::opening(&[]));
        let surface = Said::over(manager.clone());
        command
            .run(args, &surface, session)
            .await
            .expect("a refusal is not an error");
        assert_eq!(surface.said(), vec![said.to_owned()], "{args:?}");
        assert!(manager.forked().is_empty(), "{args:?}");
        assert!(surface.switched().is_empty(), "{args:?}");
    }
}

/// A refused fork is the command's error, and a fork the manager made but
/// could not open is still named, so it is not lost behind the failure.
#[tokio::test]
async fn a_fork_the_store_refuses_or_cannot_open_is_reported() {
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "fork").expect("`/fork` is a command");

    let refusing = Arc::new(Manager {
        fork_fails: Some("cannot fork fake: turn 3 has not finished".to_owned()),
        ..Manager::empty()
    });
    let surface = Said::over(refusing.clone());
    let error = command
        .run("3", &surface, Fake::worked())
        .await
        .expect_err("a refused fork is an error");
    assert!(
        format!("{error}").contains("turn 3 has not finished"),
        "{error}"
    );
    assert!(refusing.resumed().is_empty());
    assert!(surface.switched().is_empty());

    let unopened = Arc::new(Manager::failing(Error::Other("the disk is full".into())));
    let surface = Said::over(unopened.clone());
    command
        .run("", &surface, Fake::worked())
        .await
        .expect("the fork was made");
    assert_eq!(
        surface.said(),
        vec![
            "Forked fake at turn 2 into forked, but it could not be opened: the disk is full"
                .to_owned()
        ]
    );
    assert!(surface.switched().is_empty());
}

/// A working directory that is gone fails the resume that follows the fork, and
/// by then the fork is stored with nothing said about it: it is read first, so
/// nothing is made. The test changes the process's directory, which is only its
/// own because the suite runs each test in a process of its own.
#[tokio::test]
async fn a_working_directory_that_is_gone_makes_no_fork() {
    let gone = std::env::temp_dir().join(format!("servo-fork-cwd-{}", std::process::id()));
    std::fs::create_dir_all(&gone).expect("a directory");
    std::env::set_current_dir(&gone).expect("move into it");
    std::fs::remove_dir(&gone).expect("remove it");
    let manager = Arc::new(Manager::opening(&[]));
    let surface = Said::over(manager.clone());
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "fork").expect("`/fork` is a command");

    let result = command.run("", &surface, Fake::worked()).await;

    assert!(result.is_err(), "the command reports it cannot start");
    assert!(manager.forked().is_empty(), "no fork was made");
    assert!(manager.resumed().is_empty());
}

#[test]
fn a_turn_that_did_not_complete_says_how_it_ended() {
    assert_eq!(ended(TurnReason::Error), " (ended in an error)");
    assert_eq!(ended(TurnReason::Stopped), " (stopped by a plugin)");
}

/// Switching to the fork is what shows that one was made, and every refusal is a word.
#[tokio::test]
async fn a_fork_that_was_not_made_is_not_work_done() {
    for (args, session) in [
        ("zero", Fake::ready()),
        ("", Fake::mid_turn()),
        ("", Fake::ready()),
    ] {
        let surface = Said::new();
        assert!(
            !does_its_work("fork", args, &surface, session).await,
            "/fork {args}: {:?}",
            surface.said()
        );
        assert!(surface.switched().is_empty(), "/fork {args}");
    }
}

/// Where the copy works is said with it, and so is why it has no folder of its own.
#[tokio::test]
async fn a_fork_says_where_it_works() {
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "fork").expect("`/fork` is a command");
    let own = ForkWorkspace::own("/work", "/trees/otter", "otter", "abc", ForkedFiles::Now);
    let cases = [
        (
            "1",
            own,
            vec!["Its worktree is not trusted.".to_owned()],
            "Forked fake at turn 1 (interrupted) into forked, in /trees/otter on branch otter; \
             /resume fake goes back to the source\nIts worktree is not trusted.",
        ),
        (
            "--here 1",
            ForkWorkspace::here("/work"),
            Vec::new(),
            "Forked fake at turn 1 (interrupted) into forked; /resume fake goes back to the source",
        ),
    ];
    for (args, place, notes, said) in cases {
        let manager = Arc::new(Manager {
            fork_place: Some((place, notes)),
            ..Manager::opening(&[])
        });
        let surface = Said::over(manager.clone());
        command
            .run(args, &surface, Fake::worked())
            .await
            .expect("a fork is not an error");
        assert_eq!(surface.said(), vec![said.to_owned()], "{args}");
        let asked = ForkOpts::new("fake").at(1).with_here(args.contains("here"));
        assert_eq!(manager.forked(), vec![asked]);
    }
}

/// Run `/fork` with `args` where there is `start` to choose from, taking the row `takes`.
/// Gives back the surface and the files each fork was asked with.
async fn choosing(
    args: &str,
    start: ForkStart,
    takes: Option<usize>,
) -> (Said, Vec<Option<ForkFiles>>) {
    let manager = Arc::new(Manager {
        fork_start: start,
        ..Manager::opening(&[])
    });
    let mut surface = Said::over(manager.clone());
    surface.takes = takes;
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "fork").expect("`/fork` is a command");
    command
        .run(args, &surface, Fake::worked())
        .await
        .expect("a fork is not an error");
    let files = manager.forked().iter().map(|opts| opts.files).collect();
    (surface, files)
}

fn changed(names: &[(&str, ChangeStatus)]) -> ForkStart {
    let files = names
        .iter()
        .map(|(name, status)| ChangedFile::new(*name, *status))
        .collect();
    ForkStart::new(1).with_changed(files)
}

/// The files of the turn come first, and what changed since is named. Backing out, by the
/// row or by leaving the menu, makes nothing.
#[tokio::test]
async fn a_fork_asks_which_files_it_gets_when_they_changed() {
    let start = changed(&[
        ("src/a.rs", ChangeStatus::Modified),
        ("b\u{1b}.rs", ChangeStatus::Added),
        ("c.md", ChangeStatus::Deleted),
    ]);
    for (row, files) in [
        (Some(0), vec![Some(ForkFiles::Turn)]),
        (Some(1), vec![Some(ForkFiles::Now)]),
        (Some(2), Vec::new()),
        (None, Vec::new()),
    ] {
        let (surface, asked) = choosing("1", start.clone(), row).await;
        assert_eq!(asked, files, "{row:?}");
        assert_eq!(surface.switched().is_empty(), files.is_empty(), "{row:?}");
        assert_eq!(
            *surface.offered.lock().expect("not poisoned"),
            ["Fork from turn 1: 3 files have changed since then"]
        );
        let rows = surface.rows.lock().expect("not poisoned").clone();
        let labels: Vec<&str> = rows.iter().map(|(label, _)| label.as_str()).collect();
        assert_eq!(
            labels,
            ["Files as of turn 1", "Files as they are now", "Cancel"]
        );
        let named = rows[1].1.clone().expect("what changed");
        assert!(named.starts_with("M src/a.rs, A b"), "{named}");
        assert!(named.ends_with(", D c.md"), "{named}");
        assert!(!named.contains('\u{1b}'), "{named}");
    }
}

#[tokio::test]
async fn only_the_first_files_that_changed_are_named() {
    let names: Vec<String> = (0..9).map(|name| format!("{name}")).collect();
    let files: Vec<_> = names
        .iter()
        .map(|name| (name.as_str(), ChangeStatus::Modified))
        .collect();
    let (surface, _) = choosing("1", changed(&files), None).await;
    let rows = surface.rows.lock().expect("not poisoned").clone();
    assert_eq!(
        rows[1].1.as_deref(),
        Some("M 0, M 1, M 2, M 3, M 4, M 5, 3 more")
    );
}

/// Without a copy of the turn's files there is one answer, and why.
#[tokio::test]
async fn files_that_are_not_known_are_not_offered() {
    let start = ForkStart::new(1).with_unknown(Some("they were removed".to_owned()));
    let (surface, asked) = choosing("1", start, Some(0)).await;
    assert_eq!(asked, [Some(ForkFiles::Now)]);
    let rows = surface.rows.lock().expect("not poisoned").clone();
    assert_eq!(
        rows,
        [
            (
                "Files as they are now".to_owned(),
                Some("The files as of turn 1 are not known: they were removed".to_owned())
            ),
            ("Cancel".to_owned(), None)
        ]
    );
}

/// `--files` answers the question before it is asked.
#[tokio::test]
async fn files_named_on_the_line_are_not_asked_about() {
    let start = changed(&[("a", ChangeStatus::Modified)]);
    for (args, files) in [
        ("1 --files turn", ForkFiles::Turn),
        ("--files now 1", ForkFiles::Now),
    ] {
        let (surface, asked) = choosing(args, start.clone(), None).await;
        assert_eq!(asked, [Some(files)], "{args}");
        assert!(surface.offered.lock().expect("not poisoned").is_empty());
    }
}

/// A fork that has the files of its turn says so.
#[tokio::test]
async fn a_fork_says_that_its_files_are_those_of_the_turn() {
    let own = ForkWorkspace::own("/work", "/trees/otter", "otter", "abc", ForkedFiles::Turn);
    let manager = Arc::new(Manager {
        fork_place: Some((own, Vec::new())),
        ..Manager::opening(&[])
    });
    let surface = Said::over(manager);
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "fork").expect("`/fork` is a command");
    command
        .run("--files turn", &surface, Fake::worked())
        .await
        .expect("a fork is not an error");
    assert!(
        surface.said()[0].contains("on branch otter, with the files as of that turn;"),
        "{:?}",
        surface.said()
    );
}

/// A session with four turns: one that was steered, one that failed, one that nobody
/// typed, and one that still runs.
fn with_turns() -> Arc<Fake> {
    let events = [
        json!({"type": "user.message", "msg_id": "m1", "typed": "\n Fix the login\nplease",
            "content": [{"type": "text", "text": "<file>"}]}),
        json!({"type": "turn.started", "turn_id": "t1"}),
        json!({"type": "user.message", "msg_id": "m2", "steered": true,
            "content": [{"type": "text", "text": "and the logout"}]}),
        json!({"type": "turn.finished", "turn_id": "t1", "reason": "completed"}),
        json!({"type": "outside.message", "msg_id": "m3", "from": "Mail",
            "content": [{"type": "text", "text": "<"}, {"type": "text", "text": "Add docs"},
                {"type": "text", "text": ">"}]}),
        json!({"type": "turn.started", "turn_id": "t2"}),
        json!({"type": "turn.finished", "turn_id": "t2", "reason": "error"}),
        json!({"type": "developer.message", "msg_id": "m4", "content": "a job ended"}),
        json!({"type": "turn.started", "turn_id": "t3"}),
        json!({"type": "turn.finished", "turn_id": "t3", "reason": "completed"}),
        json!({"type": "user.message", "msg_id": "m5",
            "content": [{"type": "text", "text": "Fix the rest"}]}),
        json!({"type": "turn.started", "turn_id": "t4"}),
    ];
    let log = events
        .into_iter()
        .zip(1..)
        .map(|(mut event, seq)| {
            event["seq"] = json!(seq);
            event["ts"] = json!("2026-12-26T00:00:00Z");
            serde_json::from_value(event).expect("an event")
        })
        .collect();
    let session = Arc::into_inner(Fake::ready()).expect("nobody else has it");
    Arc::new(Fake { log, ..session })
}

async fn offers(typed: &str) -> Vec<(String, String, String)> {
    let surface = Said::over(Arc::new(Manager::opening(&[])));
    Fork.completions(typed, &surface, with_turns())
        .await
        .into_iter()
        .map(|row| (row.value, row.label.unwrap_or_default(), row.detail))
        .collect()
}

#[tokio::test]
async fn the_finished_turns_are_offered_by_number_with_what_each_was_asked() {
    let row = |value: &str, label: &str, detail: &str| {
        (value.to_owned(), label.to_owned(), detail.to_owned())
    };
    assert_eq!(
        offers("").await,
        [
            row("3", "3  Started without a message", ""),
            row("2", "2  From Mail: Add docs", "ended in an error"),
            row("1", "1  Fix the login", ""),
        ]
    );
}

#[tokio::test]
async fn turns_are_narrowed_by_number_or_by_the_words_of_the_message() {
    for (typed, found) in [
        ("2", "2"),
        ("LOGIN", "1"),
        ("logout", ""),
        ("4", ""),
        ("rest", ""),
    ] {
        let numbers: String = offers(typed).await.into_iter().map(|row| row.0).collect();
        assert_eq!(numbers, found, "{typed:?}");
    }
}

#[tokio::test]
async fn a_session_with_no_turns_offers_none() {
    let surface = Said::over(Arc::new(Manager::opening(&[])));
    let rows = Fork.completions("", &surface, Fake::ready()).await;
    assert!(rows.is_empty(), "{rows:?}");
}

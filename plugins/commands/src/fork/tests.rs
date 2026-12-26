use serde_json::json;
use servo_agent_sdk::protocol::{ForkWorkspace, ForkedFiles};
use servo_agent_sdk::{ChangeStatus, ChangedFile, ForkStart, PriceTable, ResumeTarget};

use super::*;
use crate::builtins;
use crate::testing::{Fake, Manager, Said, does_its_work, named, shown};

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
        vec![
            "Forked at turn 2. This is the copy. It works in the same folder.\n\
             /resume fake goes back."
                .to_owned()
        ]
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
            "Forked at turn 1 (interrupted). This is the copy. It works in the same folder.\n\
             /resume fake goes back."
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
            "Forked at turn 1 (interrupted). This is the copy, on branch otter\n\
             Folder: /trees/otter\nFiles: as they are now\nIts worktree is not trusted.\n\
             /resume fake goes back. /fork take brings changes back.",
        ),
        (
            "--here 1",
            ForkWorkspace::here("/work"),
            Vec::new(),
            "Forked at turn 1 (interrupted). This is the copy. It works in the same folder.\n\
             /resume fake goes back.",
        ),
        (
            "1",
            ForkWorkspace::here("/work"),
            vec!["It works in the same folder as its source, because git is busy.".to_owned()],
            "Forked at turn 1 (interrupted). This is the copy.\n\
             It works in the same folder as its source, because git is busy.\n\
             /resume fake goes back.",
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

/// Run `/fork` with `args` where there is `start` to choose from, with Enter on the row
/// `takes`. Gives back the surface and the files each fork was asked with.
async fn choosing(
    args: &str,
    start: ForkStart,
    takes: Option<&'static str>,
) -> (Said, Vec<Option<ForkFiles>>) {
    let manager = Arc::new(Manager {
        fork_start: start,
        ..Manager::opening(&[])
    });
    let surface = Said::over(manager.clone());
    let acts = takes.map(|row| ("fork", row));
    surface.acts.lock().expect("not poisoned").extend(acts);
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

/// The files of the turn come first, and each choice names what changed since. Leaving the
/// page makes nothing.
#[tokio::test]
async fn a_fork_asks_which_files_it_gets_when_they_changed() {
    let start = changed(&[
        ("src/a.rs", ChangeStatus::Modified),
        ("b.rs", ChangeStatus::Added),
        ("c.md", ChangeStatus::Deleted),
    ]);
    for (row, files) in [
        (Some("turn"), vec![Some(ForkFiles::Turn)]),
        (Some("now"), vec![Some(ForkFiles::Now)]),
        (None, Vec::new()),
    ] {
        let (surface, asked) = choosing("1", start.clone(), row).await;
        assert_eq!(asked, files, "{row:?}");
        assert_eq!(surface.switched().is_empty(), files.is_empty(), "{row:?}");
        let up = surface.up.lock().expect("not poisoned");
        let (title, rows, read) = shown(&up[0]);
        assert_eq!(title, "Fork from turn 1");
        assert_eq!(rows, ["Files as of turn 1", "Files as they are now"]);
        assert!(read[1][0].contains("may remember older versions"));
        for read in read {
            let named = [
                "3 files changed since turn 1",
                "Changed: src/a.rs",
                "New: b.rs",
                "Deleted: c.md",
            ];
            assert_eq!(read[1..], named);
        }
    }
}

/// Without a copy of the turn's files there is one answer, and why.
#[tokio::test]
async fn files_that_are_not_known_are_not_offered() {
    let start = ForkStart::new(1).with_unknown(Some("they were removed".to_owned()));
    let (surface, asked) = choosing("1", start, Some("now")).await;
    assert_eq!(asked, [Some(ForkFiles::Now)]);
    let up = surface.up.lock().expect("not poisoned");
    let (_, rows, read) = shown(&up[0]);
    assert_eq!(rows, ["Files as they are now"]);
    assert_eq!(
        read,
        [[
            "The files as of turn 1 are not known: they were removed. The copy starts with your \
             files as they are now, uncommitted changes included."
        ]]
    );
}

/// A surface with no pages says how to answer without one.
#[tokio::test]
async fn files_are_chosen_on_the_line_where_there_are_no_pages() {
    let manager = Arc::new(Manager {
        fork_start: changed(&[("a", ChangeStatus::Modified)]),
        ..Manager::opening(&[])
    });
    let surface = Said::over(manager.clone()).without_pages();
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "fork").expect("`/fork` is a command");
    let refused = command.run("", &surface, Fake::worked()).await;
    let error = refused.expect_err("nothing was chosen").to_string();
    assert!(error.contains("--files turn"), "{error}");
    assert!(manager.forked().is_empty());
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
        assert!(surface.up.lock().expect("not poisoned").is_empty());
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
        surface.said()[0].contains("\nFiles: as they were at the end of turn 2\n"),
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
async fn take_is_offered_as_it_is_typed_and_no_turn_after_it() {
    let first = |rows: Vec<(String, String, String)>| rows.first().map(|row| row.0.clone());
    assert_eq!(first(offers("ta").await).as_deref(), Some("take"));
    assert_eq!(first(offers("take").await).as_deref(), Some("take"));
    assert!(offers("take ").await.is_empty());
}

#[tokio::test]
async fn a_session_with_no_turns_offers_none() {
    let surface = Said::over(Arc::new(Manager::opening(&[])));
    let rows = Fork.completions("", &surface, Fake::ready()).await;
    assert!(rows.is_empty(), "{rows:?}");
}

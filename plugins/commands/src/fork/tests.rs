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
    let cases: [(&str, Arc<Fake>, &str); 8] = [
        ("two", Fake::worked(), usage),
        ("0", Fake::worked(), usage),
        ("1 2", Fake::worked(), usage),
        ("--here --here", Fake::worked(), usage),
        ("--there", Fake::worked(), usage),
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

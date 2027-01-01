use servo_agent_plugin_sdk::testing::FakeSession;
use servo_agent_plugin_sdk::{
    Event, PermissionAccess, PermissionEntry, PermissionModeSource, PermissionPattern,
    PermissionVerdict, PriceTable, ProjectMode, SessionDriver, SessionSnapshot, Transcript,
};

use super::*;
use crate::builtins;
use crate::testing::{Fake, Said, does_its_work, named};

mod reviewer;
mod screen;

fn fold(events: Vec<Event>) -> SessionSnapshot {
    Transcript::from_events(events).into_snapshot()
}

/// What `/permissions <args>` left on the surface: what it said, then what it warned of
/// with the hint.
async fn ran(session: &Arc<FakeSession>, args: &str) -> (String, Vec<(String, String)>) {
    let surface = Said::new();
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "permissions").expect("a command");
    command
        .run(args, &surface, session.clone())
        .await
        .expect("it says what is wrong itself");
    let said = surface.said();
    assert_eq!(surface.noted(), said, "nothing is printed");
    let warned = surface
        .warnings()
        .into_iter()
        .map(|warning| (warning.message, warning.hint))
        .collect();
    (said.join("\n"), warned)
}

fn plain() -> Arc<FakeSession> {
    Arc::new(FakeSession::new(fold))
}

fn full() -> PermissionReport {
    let mut report = PermissionReport::default();
    report.mode = PermissionMode::Manual;
    report.mode_source = PermissionModeSource::Config("/home/me/.servo/config.json".to_owned());
    report.entries = vec![
        PermissionEntry::new(
            PermissionPattern::command("git | push"),
            PermissionVerdict::Ask,
            Some("/work/.servo.json".to_owned()),
        ),
        PermissionEntry::new(
            PermissionPattern::file("**/*.pem", PermissionAccess::Read),
            PermissionVerdict::Deny,
            Some("-c".to_owned()),
        ),
        PermissionEntry::new(
            PermissionPattern::command("cargo test"),
            PermissionVerdict::Allow,
            None,
        ),
    ];
    report.answers = vec![
        PermissionPattern::command("npm ci"),
        PermissionPattern::file("/work/a.sql", PermissionAccess::Write),
    ];
    report.read_only_commands = vec!["ls".to_owned(), "git status".to_owned()];
    report.files_enforced = true;
    report
}

#[tokio::test]
async fn a_mode_is_set_by_its_name() {
    let mut report = PermissionReport::default();
    report.project_mode = Some(ProjectMode::new(
        PermissionMode::Manual,
        "/work/.servo.json",
    ));
    let session = Arc::new(FakeSession::new(fold).with_permissions(report));
    let (said, warned) = ran(&session, "manual").await;
    assert!(warned.is_empty(), "{warned:?}");
    assert!(said.contains("Permission mode is now `manual`"), "{said}");
    assert!(!said.contains("project"), "{said}");
    assert_eq!(
        session.permissions().await.expect("a report").mode,
        PermissionMode::Manual
    );

    let (said, _) = ran(&session, "all").await;
    assert!(said.contains("Permission mode is now `all`"), "{said}");
    assert!(
        said.contains("The project asks for `manual` in /work/.servo.json"),
        "a looser mode than the project's is named: {said}"
    );
}

#[tokio::test]
async fn a_mode_can_be_set_while_a_turn_runs() {
    let session = Arc::new(FakeSession::with_script(
        fold,
        [servo_agent_plugin_sdk::testing::FakeTurn::new("go", "done")],
    ));
    session
        .send(servo_agent_plugin_sdk::Input::new("go"))
        .await
        .expect("a turn");
    assert!(session.is_busy());
    let (said, _) = ran(&session, "manual").await;
    assert!(said.contains("now `manual`"), "{said}");
}

#[tokio::test]
async fn a_word_that_is_not_a_mode_is_refused() {
    let session = plain();
    let (said, warned) = ran(&session, "strict").await;
    assert_eq!(said, "");
    assert_eq!(warned.len(), 1);
    assert!(
        warned[0].0.contains("/permissions does not take strict"),
        "{warned:?}"
    );
    assert!(warned[0].1.contains("all, auto, or manual"), "{warned:?}");
    assert_eq!(
        session.permissions().await.expect("a report").mode,
        PermissionMode::All
    );
}

/// Whether `/permissions <args>` says that it did its work.
async fn did_its_work(session: &Arc<FakeSession>, args: &str) -> bool {
    does_its_work("permissions", args, &Said::new(), session.clone()).await
}

#[tokio::test]
async fn a_change_it_made_is_work_done() {
    for args in ["manual", "auto", "all", "forget npm ci", "forget --all"] {
        let session = Arc::new(FakeSession::new(fold).with_permissions(full()));
        assert!(did_its_work(&session, args).await, "/permissions {args}");
    }
}

/// A line sent behind it was typed for the change, so one that was not made sends
/// nothing.
#[tokio::test]
async fn a_change_it_did_not_make_is_not_work_done() {
    for args in ["revoke", "sideways", "forget", "forget cargo build"] {
        let session = Arc::new(FakeSession::new(fold).with_permissions(full()));
        assert!(!did_its_work(&session, args).await, "/permissions {args}");
    }
    assert!(
        !did_its_work(&plain(), "forget --all").await,
        "nothing to forget"
    );

    let refusing = Arc::new(FakeSession::new(fold).with_permissions(full()));
    refusing.refusing_permissions("the log cannot be written");
    for args in ["manual", "forget --all"] {
        assert!(!did_its_work(&refusing, args).await, "/permissions {args}");
    }
}

/// That there is nothing to report is the answer to what was asked.
#[tokio::test]
async fn saying_that_there_is_nothing_to_report_is_work_done() {
    let surface = Said::new();
    assert!(
        does_its_work("permissions", "", &surface, Fake::ready()).await,
        "{:?}",
        surface.said()
    );
}

#[tokio::test]
async fn forgetting_says_how_many_answers_were_dropped() {
    for verb in ["forget", "rm", "remove", "delete"] {
        let session = Arc::new(FakeSession::new(fold).with_permissions(full()));
        let (said, warned) = ran(&session, &format!("{verb} npm   ci")).await;
        assert!(warned.is_empty(), "{warned:?}");
        assert!(said.contains("Forgot 1 answer"), "{verb}: {said}");
        assert_eq!(
            session.permissions().await.expect("a report").answers.len(),
            1
        );
        let (said, _) = ran(&session, &format!("{verb} --all")).await;
        assert!(said.contains("Forgot 1 answer"), "{verb}: {said}");
        assert!(
            session
                .permissions()
                .await
                .expect("a report")
                .answers
                .is_empty()
        );
    }
    let session = Arc::new(FakeSession::new(fold).with_permissions(full()));
    let (said, _) = ran(&session, "forget --all").await;
    assert!(said.contains("Forgot 2 answers"), "{said}");
}

#[tokio::test]
async fn forgetting_what_was_never_allowed_says_so() {
    let session = Arc::new(FakeSession::new(fold).with_permissions(full()));
    let (said, warned) = ran(&session, "forget git push").await;
    assert_eq!(said, "");
    assert!(
        warned[0]
            .0
            .contains("no answer in this session is spelled git push"),
        "{warned:?}"
    );
    assert!(warned[0].1.contains("/permissions"), "{warned:?}");

    let (said, warned) = ran(&plain(), "forget --all").await;
    assert_eq!(said, "");
    assert!(warned[0].0.contains("nothing"), "{warned:?}");
    assert!(!warned[0].1.is_empty());
}

#[tokio::test]
async fn anything_else_is_refused_with_the_ways_to_ask() {
    let session = plain();
    for args in ["nope", "manual now", "ls all", "forget", "Manual"] {
        let (said, warned) = ran(&session, args).await;
        assert_eq!(said, "", "{args}");
        assert_eq!(warned.len(), 1, "{args}");
        assert!(warned[0].0.contains(args), "{args}: {warned:?}");
        for way in ["/permissions", "all", "manual", "forget <glob>", "--all"] {
            assert!(warned[0].1.contains(way), "{args}: {warned:?}");
        }
    }
    assert_eq!(
        session.permissions().await.expect("a report").mode,
        PermissionMode::All
    );
}

#[tokio::test]
async fn a_change_the_session_refuses_is_reported_with_a_hint() {
    let session = Arc::new(FakeSession::new(fold).with_permissions(full()));
    session.refusing_permissions("the session log could not be written");
    for args in ["all", "forget npm ci", "forget --all"] {
        let (said, warned) = ran(&session, args).await;
        assert_eq!(said, "", "{args}");
        assert!(warned[0].0.contains("could not be written"), "{warned:?}");
        assert!(!warned[0].1.is_empty(), "{args}");
    }
}

/// A session cannot be changed from inside the command it is running, which trying
/// again does not get past.
#[test]
fn a_change_asked_from_inside_the_session_says_how_to_go_on() {
    let warning = refused("no", &Error::Reentrant("it is running".to_owned()));
    assert_eq!(warning.message, "no: Reentrant: it is running");
    assert!(warning.hint.contains("child session"), "{}", warning.hint);
}

/// Every spelling a person can type is one `/help permissions` names.
#[test]
fn help_names_each_spelling() {
    let command = Permissions;
    let details = command.details();
    for spelling in [
        "`ls`", "`list`", "`forget`", "`rm`", "`remove`", "`delete`", "`--all`",
    ] {
        assert!(details.contains(spelling), "{spelling}: {details}");
    }
    let named: Vec<(String, Vec<String>)> = command
        .subcommands()
        .into_iter()
        .map(|doc| (doc.name, doc.aliases))
        .collect();
    assert_eq!(
        named,
        [
            ("ls".to_owned(), vec!["list".to_owned()]),
            ("all".to_owned(), vec![]),
            ("auto".to_owned(), vec![]),
            ("manual".to_owned(), vec![]),
            (
                "forget".to_owned(),
                vec!["rm".to_owned(), "remove".to_owned(), "delete".to_owned()]
            ),
        ]
    );
}

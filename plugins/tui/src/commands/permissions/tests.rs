use servo_agent_sdk::testing::{FakeManager, FakeSession};
use servo_agent_sdk::{
    ApprovalPolicy, Capabilities, Escalation, Event, FrontendHost, PermissionEntry,
    PermissionVerdict, PolicyEntry, ReviewedLine, SessionDriver, SessionSnapshot, Transcript,
};

use super::*;
use crate::app::{App, Block, NoteKind};
use crate::history::History;
use crate::surface::Shared;

fn fold(events: Vec<Event>) -> SessionSnapshot {
    Transcript::from_events(events).into_snapshot()
}

/// What `/permissions <args>` left on the surface: what it said, then what it warned of
/// with the hint. A report is printed, and what it did is a feedback message.
async fn ran(session: &Arc<FakeSession>, args: &str) -> (String, Vec<(String, String)>) {
    let shared = Shared::detached_with(
        App::new("a/model".to_owned(), History::at(None)),
        FrontendHost::new(Arc::new(FakeManager::new(fold))),
    );
    let commands = crate::commands::builtins();
    let command = crate::surface::named(&commands, "permissions").expect("a command");
    command
        .run(args, &shared, session.clone())
        .await
        .expect("it says what is wrong itself");
    let app = shared.app();
    let mut printed = Vec::new();
    let mut warned = Vec::new();
    for block in &app.blocks {
        match block {
            Block::Output(text) => {
                assert!(
                    text.starts_with("| | |"),
                    "only a report is printed: {text}"
                );
                printed.push(text.clone());
            }
            Block::Note {
                kind: NoteKind::Feedback,
                text,
            } => printed.push(text.clone()),
            Block::Warning { message, hint } => warned.push((message.clone(), hint.clone())),
            _ => panic!("nothing else is said"),
        }
    }
    (printed.join("\n"), warned)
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
async fn it_shows_everything_that_decides_a_command_with_its_source() {
    let session = Arc::new(FakeSession::new(fold).with_permissions(full()));
    let (bare, warned) = ran(&session, "").await;
    assert!(warned.is_empty(), "{warned:?}");
    for said in [
        "| Mode | `manual`, from /home/me/.servo/config.json |",
        "| `git \\| push` | ask | /work/.servo.json |",
        "| reading `**/*.pem` | deny | -c |",
        "| `cargo test` | allow | allowed always in this session |",
        "| `npm ci` |",
        "| writing `/work/a.sql` |",
        "`ls`, `git status`",
        "| File rules | held by the sandbox while a command runs |",
    ] {
        assert!(bare.contains(said), "{said}:\n{bare}");
    }
    for spelling in ["ls", "list", "  list  "] {
        assert_eq!(ran(&session, spelling).await.0, bare, "{spelling}");
    }
}

/// A session with nothing set says so in as many words, and says what file rules
/// are worth without a sandbox.
#[tokio::test]
async fn it_says_what_is_not_there() {
    let (said, _) = ran(&plain(), "").await;
    for line in [
        "| Mode | `all`, the default |",
        "| Entries | none |",
        "| Allowed for this session | nothing |",
        "| Read-only commands | off |",
        "| File rules | checked only where a command names a path; no sandbox holds them |",
    ] {
        assert!(said.contains(line), "{line}:\n{said}");
    }
}

#[tokio::test]
async fn it_names_where_the_mode_came_from_and_what_the_project_asks_for() {
    for (source, said) in [
        (PermissionModeSource::Session, "chosen for this session"),
        (
            PermissionModeSource::Parent,
            "from the session that started this one",
        ),
        (PermissionModeSource::Config("-c".to_owned()), "from -c"),
    ] {
        let mut report = PermissionReport::default();
        report.mode_source = source;
        report.project_mode = Some((PermissionMode::Manual, "/work/.servo.json".to_owned()));
        let session = Arc::new(FakeSession::new(fold).with_permissions(report));
        let (text, _) = ran(&session, "ls").await;
        assert!(
            text.contains(&format!("| Mode | `all`, {said} |")),
            "{text}"
        );
        assert!(
            text.contains("| The project asks for | `manual`, in /work/.servo.json |"),
            "{text}"
        );
    }
}

#[tokio::test]
async fn a_mode_is_set_by_its_name() {
    let mut report = PermissionReport::default();
    report.project_mode = Some((PermissionMode::Manual, "/work/.servo.json".to_owned()));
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
        [servo_agent_sdk::testing::FakeTurn::new("go", "done")],
    ));
    session
        .send(servo_agent_sdk::Input::new("go"))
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

/// Whether `/permissions <args>` was seen to do its work, which is what a line held
/// behind it goes on.
async fn did_its_work(session: &Arc<FakeSession>, args: &str) -> bool {
    let (_, seen) = crate::seen::watch(ran(session, args)).await;
    seen.did_its_work()
}

#[tokio::test]
async fn a_change_it_made_is_work_done() {
    for args in ["manual", "auto", "all", "forget npm ci", "forget --all"] {
        let session = Arc::new(FakeSession::new(fold).with_permissions(full()));
        assert!(did_its_work(&session, args).await, "/permissions {args}");
    }
}

/// A held line was typed for the change, so one that was not made sends nothing.
#[tokio::test]
async fn a_change_it_did_not_make_is_not_work_done() {
    for args in ["sideways", "forget", "forget cargo build"] {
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

/// `--help` after the command or any of its forms explains it and changes nothing.
#[test]
fn the_help_flag_explains_each_form() {
    let docs = [CommandDoc::new("permissions", Permissions.summary())
        .with_details(Permissions.details())
        .with_subcommands(Permissions.subcommands())];
    for (args, path) in [
        ("--help", "permissions"),
        ("manual -h", "permissions manual"),
        ("rm --help", "permissions forget"),
        ("list --help", "permissions ls"),
    ] {
        let asked = crate::commands::help_path(&docs, "permissions", args);
        assert_eq!(asked.as_deref(), Some(path), "{args}");
        let page = crate::commands::help_page(&docs, path);
        assert!(page.contains(&format!("/{path}")), "{args}: {page}");
    }
    assert_eq!(
        crate::commands::help_path(&docs, "permissions", "forget git --help"),
        None,
        "a glob can hold the flag"
    );
}

fn record(
    decision: ApprovalDecision,
    by: ApprovalBy,
    grant: Option<Capabilities>,
) -> ApprovalRecord {
    ApprovalRecord::new(
        "apr_1".into(),
        "call_1".into(),
        Escalation::new(Some(1), Vec::new(), grant),
        Some((decision, by)),
    )
}

#[test]
fn the_reruns_list_each_grant_with_its_extent_and_no_refusals() {
    use std::path::PathBuf;

    let report = ApprovalReport::new(ApprovalPolicy::Never)
        .with_asks(true)
        .with_roots(vec![PathBuf::from("/opt/out")])
        .with_hosts(vec!["example.test".to_owned()]);
    let grant = Some(Capabilities::new(
        vec!["/opt/out".to_owned()],
        Some(NetworkGrant::Open),
    ));

    let said = reruns_markdown(
        report,
        &[
            record(ApprovalDecision::AllowOnce, ApprovalBy::User, grant.clone()),
            record(ApprovalDecision::AllowUnsandboxed, ApprovalBy::User, None),
            record(ApprovalDecision::Deny, ApprovalBy::Policy, grant),
        ],
    );

    assert!(said.contains("| A refused command asks | you |"), "{said}");
    assert!(said.contains("| Headless policy | `never` |"), "{said}");
    assert!(
        said.contains("| Headless write roots | `/opt/out` |"),
        "{said}"
    );
    assert!(
        said.contains("| Headless hosts | `example.test` |"),
        "{said}"
    );
    assert!(
        said.contains("| Granted by you, one run | write /opt/out, network access |"),
        "{said}"
    );
    assert!(
        said.contains("| Granted by you, one run | no sandbox |"),
        "{said}"
    );
    assert_eq!(said.matches("Granted by").count(), 2, "{said}");
}

#[test]
fn the_reruns_name_a_hook_as_the_granter() {
    let report = ApprovalReport::new(ApprovalPolicy::Never).with_asks(true);

    let said = reruns_markdown(
        report,
        &[record(
            ApprovalDecision::AllowOnce,
            ApprovalBy::Hook,
            Some(Capabilities::new(vec!["/opt/out".to_owned()], None)),
        )],
    );

    assert!(
        said.contains("| Granted by hook, one run | write /opt/out |"),
        "{said}"
    );
}

#[test]
fn reruns_with_nothing_granted_says_so() {
    let report = ApprovalReport::new(ApprovalPolicy::Always);

    let said = reruns_markdown(report, &[]);

    assert!(said.contains("the headless policy"), "{said}");
    assert!(said.contains("| Headless write roots | none |"), "{said}");
    assert!(said.contains("| Headless hosts | none |"), "{said}");
    assert!(
        said.contains("| Granted this session | nothing |"),
        "{said}"
    );
}

fn reviewer() -> ReviewerReport {
    let mut reviewer = ReviewerReport::default();
    reviewer.model = "jev/jev-1.13".to_owned();
    reviewer.chosen_by = "model.permissions".to_owned();
    reviewer.flag_above = Some("0.22".to_owned());
    reviewer.allow = vec![PolicyEntry::new(
        "Running | tests",
        Some("/me.json".to_owned()),
    )];
    reviewer.flag = vec![PolicyEntry::new(
        "Migrations",
        Some("/work/.servo.json".to_owned()),
    )];
    let score = |id: &str, probability| ReviewAnswer::new(id, false, Some(probability));
    reviewer.reviews = vec![
        ReviewedLine::new(
            "npm ci",
            ReviewResult::Allow,
            None,
            vec![
                score("a", 0.01),
                score("b", 0.2),
                score("c", 0.1),
                score("d", 0.05),
            ],
        ),
        ReviewedLine::new(
            "git push -f",
            ReviewResult::Flag,
            Some("it rewrites history".to_owned()),
            vec![
                ReviewAnswer::new("harm.rewrites_history", true, None),
                ReviewAnswer::new("harm.publishes", false, None),
            ],
        ),
        ReviewedLine::new(
            "rm local.db",
            ReviewResult::Flag,
            Some("It cannot be undone.".to_owned()),
            vec![ReviewAnswer::new("harm.destroys_data", true, None)],
        ),
        ReviewedLine::new(
            "make",
            ReviewResult::Failed,
            Some("there was no answer within 30 s".to_owned()),
            Vec::new(),
        ),
    ];
    reviewer
}

#[tokio::test]
async fn it_shows_who_reviews_commands_and_what_came_of_it() {
    let mut report = PermissionReport::default();
    report.mode = PermissionMode::Auto;
    report.reviewer = Some(reviewer());
    let session = Arc::new(FakeSession::new(fold).with_permissions(report.clone()));
    let (said, _) = ran(&session, "").await;
    for line in [
        "| Mode | `auto`, the default |",
        "| Model | `jev/jev-1.13`, from `model.permissions` |",
        "| Sees | `commands`: the command, what you typed, facts about the project, and the \
         earlier commands |",
        "| Flags at | `0.22` and above, an estimate that has not been measured |",
        "| Fine | Running \\| tests | /me.json |",
        "| Careful | Migrations | /work/.servo.json |",
        "| `npm ci` | ran | `b` 0.20, `c` 0.10, `d` 0.05 |",
        "| `git push -f` | flagged | it rewrites history. Yes to `harm.rewrites_history` |",
        "| `rm local.db` | flagged | It cannot be undone. Yes to `harm.destroys_data` |",
        "| `make` | no answer | there was no answer within 30 s |",
    ] {
        assert!(said.contains(line), "{line}:\n{said}");
    }

    let mut other = ReviewerReport::default();
    other.context = ReviewContext::Scripts;
    other.problem = Some("$K is not set".to_owned());
    report.reviewer = Some(other);
    let session = Arc::new(FakeSession::new(fold).with_permissions(report));
    let (said, _) = ran(&session, "").await;
    assert!(said.contains("| Problem | $K is not set |"), "{said}");
    assert!(
        said.contains("try to talk the reviewer into a yes"),
        "{said}"
    );
    for absent in ["Flags at", "Your policy", "Latest reviews"] {
        assert!(!said.contains(absent), "{absent}:\n{said}");
    }
}

use super::*;
use crate::config::{Transport, ValueSource};
use crate::error::Kind;
use crate::testing::server::Fixture;
use crate::testing::{Fake, Step, entry, resolved, shadowed};
use serde_json::json;
use std::collections::BTreeMap;
use std::time::Duration;
use tokio::time::Instant;

const USER_FILE: &str = "/home/me/.servo/config.json";
const PROJECT_FILE: &str = "/repo/.servo.json";
const NESTED_FILE: &str = "/repo/pkg/.servo.json";

fn cwd() -> &'static Path {
    Path::new("/work")
}

fn fixture_tool_count() -> usize {
    Fixture::new(Arc::new(|| {})).tools().len()
}

/// Rows for `resolved`, probed over `fake`.
async fn probe(resolved: &Resolved, fake: &Arc<Fake>) -> Vec<Row> {
    let connections = Connections::new(resolved.clone(), &SecretsHandle::new(), fake.clone());
    rows(&connections, resolved).await
}

fn stdio_def(name: &str) -> ServerDef {
    ServerDef {
        start: crate::config::Start::Lazy,
        name: name.to_owned(),
        transport: Transport::Stdio {
            command: "run-it".to_owned(),
            args: vec!["--quiet".to_owned()],
            env: BTreeMap::from([("MODE".to_owned(), ValueSource::Plain("ro".to_owned()))]),
            cwd: None,
        },
        description: Some("Does a thing.".to_owned()),
        timeout_s: None,
        disabled: false,
        packaged: None,
        template: None,
    }
}

/// `github` in each of `files`, farthest first, so the last one wins.
fn github_in(files: &[(ConfigScope, &str)]) -> Resolved {
    let mut resolved = Resolved::default();
    for (scope, file) in files {
        let winner = entry("github", *scope, file);
        if let Some(lost) = resolved.servers.insert("github".to_owned(), winner) {
            resolved.shadowed.push(shadowed(
                "github",
                lost.scope,
                lost.file.to_str().expect("UTF-8"),
                file,
            ));
        }
    }
    resolved
}

#[tokio::test]
async fn every_server_is_a_row_with_its_scope_file_and_status_in_name_order() {
    let mut resolved = resolved(&["zulu", "alpha"]);
    resolved.servers.insert(
        "alpha".to_owned(),
        entry("alpha", ConfigScope::Project, PROJECT_FILE),
    );
    let fake = Arc::new(Fake::serving());

    let rows = probe(&resolved, &fake).await;

    let ready = RowStatus::Ready {
        tools: fixture_tool_count(),
    };
    assert_eq!(
        rows,
        [
            Row {
                name: "alpha".to_owned(),
                transport: "stdio",
                scope: ConfigScope::Project,
                file: PathBuf::from(PROJECT_FILE),
                status: ready.clone(),
            },
            Row {
                name: "zulu".to_owned(),
                transport: "stdio",
                scope: ConfigScope::User,
                file: PathBuf::from(USER_FILE),
                status: ready,
            },
        ]
    );
}

#[tokio::test]
async fn a_shadowed_definition_is_a_row_after_the_one_that_won() {
    let mut resolved = resolved(&["alpha", "beta"]);
    resolved.shadowed.push(shadowed(
        "beta",
        ConfigScope::User,
        "/old/config.json",
        USER_FILE,
    ));
    resolved.shadowed.push(shadowed(
        "alpha",
        ConfigScope::Project,
        "/repo/.servo.json",
        USER_FILE,
    ));
    let fake = Arc::new(Fake::serving());

    let rows = probe(&resolved, &fake).await;

    let order: Vec<(&str, &str)> = rows
        .iter()
        .map(|row| (row.name.as_str(), row.status.word()))
        .collect();
    assert_eq!(
        order,
        [
            ("alpha", "ready"),
            ("alpha", "shadowed"),
            ("beta", "ready"),
            ("beta", "shadowed"),
        ]
    );
    assert_eq!(
        rows[1],
        Row {
            name: "alpha".to_owned(),
            transport: "stdio",
            scope: ConfigScope::Project,
            file: PathBuf::from("/repo/.servo.json"),
            status: RowStatus::Shadowed {
                by: PathBuf::from(USER_FILE)
            },
        },
        "a loser keeps its own scope and file, and the winner's file is named"
    );
}

#[tokio::test]
async fn a_name_that_lost_twice_has_both_losers_after_the_winner_in_the_order_they_were_read() {
    let resolved = github_in(&[
        (ConfigScope::User, USER_FILE),
        (ConfigScope::Project, PROJECT_FILE),
        (ConfigScope::Project, NESTED_FILE),
    ]);
    let fake = Arc::new(Fake::serving());

    let rows = probe(&resolved, &fake).await;

    let files: Vec<(&str, &Path)> = rows
        .iter()
        .map(|row| (row.status.word(), row.file.as_path()))
        .collect();
    assert_eq!(
        files,
        [
            ("ready", Path::new(NESTED_FILE)),
            ("shadowed", Path::new(USER_FILE)),
            ("shadowed", Path::new(PROJECT_FILE)),
        ]
    );
    assert_eq!(fake.attempts(), 1, "a shadowed definition is never started");
}

#[tokio::test]
async fn a_server_that_is_down_is_a_failed_row_and_one_that_wants_a_login_says_so() {
    let resolved = resolved(&["alpha", "beta", "gamma"]);
    let fake = Arc::new(
        Fake::serving()
            .with_server("beta", Step::Refuse { retry: false })
            .with_server("gamma", Step::NeedsLogin),
    );

    let rows = probe(&resolved, &fake).await;

    assert!(matches!(rows[0].status, RowStatus::Ready { .. }));
    assert_eq!(
        rows[1].status,
        RowStatus::Failed(
            "mcp server beta could not be reached: the fixture refused to start".to_owned()
        )
    );
    assert_eq!(rows[2].status, RowStatus::NeedsLogin);
}

#[tokio::test]
async fn an_unapproved_project_server_is_listed_without_being_started() {
    let mut resolved = github_in(&[(ConfigScope::Project, PROJECT_FILE)]);
    resolved.servers.get_mut("github").expect("github").approved = false;
    let fake = Arc::new(Fake::serving());

    let rows = probe(&resolved, &fake).await;

    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, RowStatus::NeedsApproval);
    assert_eq!(rows[0].status.word(), "needs_approval");
    assert_eq!(fake.attempts(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_server_that_does_not_answer_is_failed_after_the_probe_limit_and_probes_run_together() {
    let resolved = resolved(&["alpha", "stuck-one", "stuck-two"]);
    let fake = Arc::new(
        Fake::serving()
            .with_server("stuck-one", Step::Hang)
            .with_server("stuck-two", Step::Hang),
    );
    let started = Instant::now();

    let rows = probe(&resolved, &fake).await;

    assert!(matches!(rows[0].status, RowStatus::Ready { .. }));
    for stuck in &rows[1..] {
        assert_eq!(
            stuck.status,
            RowStatus::Failed("it did not answer in time".to_owned())
        );
    }
    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_secs(10), "{elapsed:?}");
    assert!(
        elapsed < Duration::from_secs(11),
        "two stuck servers took {elapsed:?}, so they were probed one after the other"
    );
}

#[tokio::test]
async fn no_configured_servers_is_no_rows() {
    let fake = Arc::new(Fake::serving());

    assert_eq!(probe(&Resolved::default(), &fake).await, []);
    assert_eq!(
        overview(&Resolved::default(), &SecretsHandle::new(), cwd(), None).await,
        []
    );
}

#[test]
fn each_status_has_its_json_word() {
    assert_eq!(RowStatus::Ready { tools: 3 }.word(), "ready");
    assert_eq!(RowStatus::NeedsLogin.word(), "needs_login");
    assert_eq!(RowStatus::NeedsApproval.word(), "needs_approval");
    assert_eq!(RowStatus::Failed("x".to_owned()).word(), "failed");
    assert_eq!(
        RowStatus::Shadowed {
            by: PathBuf::from("/x")
        }
        .word(),
        "shadowed"
    );
}

#[tokio::test]
async fn asking_for_the_tools_of_an_unknown_server_names_the_configured_ones() {
    let resolved = resolved(&["beta", "alpha"]);

    let error = tools(&resolved, "gamma", &SecretsHandle::new(), cwd(), None)
        .await
        .expect_err("there is no gamma");

    assert_eq!(error.kind(), Kind::Usage);
    assert_eq!(error.problem(), "there is no mcp server called gamma");
    assert_eq!(error.hint(), "the configured servers are alpha, beta");
}

#[tokio::test]
async fn asking_for_the_tools_of_a_server_when_none_is_configured_points_to_add() {
    let error = tools(
        &Resolved::default(),
        "gamma",
        &SecretsHandle::new(),
        cwd(),
        None,
    )
    .await
    .expect_err("nothing is configured");

    assert_eq!(error.kind(), Kind::Usage);
    assert_eq!(
        error.hint(),
        "no mcp servers are configured; add one with servo mcp add"
    );
}

#[test]
fn adding_a_new_name_is_a_set_of_its_entry_under_servers() {
    let def = stdio_def("github");

    for scope in [ConfigScope::User, ConfigScope::Project] {
        let edit = add_edit(&Resolved::default(), &def, scope).expect("adds");

        assert_eq!(
            edit,
            SettingEdit::new(
                "mcp",
                vec!["servers".to_owned(), "github".to_owned()],
                SettingChange::Set(def.to_json()),
                scope
            )
        );
    }
}

#[test]
fn adding_a_name_that_the_scope_already_defines_is_refused_with_the_way_to_remove_it() {
    let resolved = github_in(&[(ConfigScope::User, USER_FILE)]);

    let error =
        add_edit(&resolved, &stdio_def("github"), ConfigScope::User).expect_err("duplicate");

    assert_eq!(error.kind(), Kind::Usage);
    assert_eq!(
        error.problem(),
        format!("the mcp server github is already defined in {USER_FILE}")
    );
    assert_eq!(
        error.hint(),
        "remove it first with servo mcp rm github --scope user"
    );
}

#[test]
fn adding_a_name_the_other_scope_defines_is_allowed() {
    let resolved = github_in(&[(ConfigScope::User, USER_FILE)]);

    let edit = add_edit(&resolved, &stdio_def("github"), ConfigScope::Project).expect("adds");
    assert_eq!(edit.scope, ConfigScope::Project);

    let resolved = github_in(&[(ConfigScope::Project, PROJECT_FILE)]);
    let edit = add_edit(&resolved, &stdio_def("github"), ConfigScope::User).expect("adds");
    assert_eq!(edit.scope, ConfigScope::User);
}

#[test]
fn a_definition_that_lost_to_a_nearer_file_still_counts_as_defined_in_its_scope() {
    let resolved = github_in(&[
        (ConfigScope::User, USER_FILE),
        (ConfigScope::Project, PROJECT_FILE),
    ]);

    let error = add_edit(&resolved, &stdio_def("github"), ConfigScope::User)
        .expect_err("the user file still defines it");

    assert!(error.problem().contains(USER_FILE), "{}", error.problem());
    assert!(error.hint().contains("--scope user"));
}

#[test]
fn a_duplicate_from_settings_that_came_from_no_file_says_the_config() {
    let resolved = github_in(&[(ConfigScope::User, "")]);

    let error =
        add_edit(&resolved, &stdio_def("github"), ConfigScope::User).expect_err("duplicate");

    assert_eq!(
        error.problem(),
        "the mcp server github is already defined in the config"
    );
}

#[test]
fn removing_from_user_scope_edits_the_user_file_without_naming_one() {
    let resolved = github_in(&[(ConfigScope::User, USER_FILE)]);

    let edit = remove_edit(&resolved, "github", ConfigScope::User).expect("removes");

    assert_eq!(
        edit,
        SettingEdit::new(
            "mcp",
            vec!["servers".to_owned(), "github".to_owned()],
            SettingChange::Remove,
            ConfigScope::User
        )
    );
}

#[test]
fn removing_from_project_scope_edits_the_nearest_project_file_that_defines_it() {
    let resolved = github_in(&[
        (ConfigScope::User, USER_FILE),
        (ConfigScope::Project, PROJECT_FILE),
        (ConfigScope::Project, NESTED_FILE),
    ]);

    let edit = remove_edit(&resolved, "github", ConfigScope::Project).expect("removes");

    assert_eq!(edit.scope, ConfigScope::Project);
    assert_eq!(edit.change, SettingChange::Remove);
    assert_eq!(edit.file, Some(PathBuf::from(NESTED_FILE)));
}

#[test]
fn removing_from_project_scope_finds_a_file_that_a_user_definition_does_not_hide() {
    let resolved = github_in(&[
        (ConfigScope::User, USER_FILE),
        (ConfigScope::Project, PROJECT_FILE),
    ]);

    let project = remove_edit(&resolved, "github", ConfigScope::Project).expect("removes");
    let user = remove_edit(&resolved, "github", ConfigScope::User).expect("removes");

    assert_eq!(project.file, Some(PathBuf::from(PROJECT_FILE)));
    assert_eq!(user.file, None, "the user's file is the host's to find");
}

#[test]
fn removing_from_a_scope_that_does_not_define_it_names_where_it_is_defined() {
    let resolved = github_in(&[(ConfigScope::User, USER_FILE)]);

    let error = remove_edit(&resolved, "github", ConfigScope::Project).expect_err("not there");

    assert_eq!(error.kind(), Kind::Usage);
    assert_eq!(
        error.problem(),
        "the mcp server github is not defined in the project config"
    );
    assert_eq!(
        error.hint(),
        format!("it is defined in the user config ({USER_FILE}); use --scope user")
    );
}

#[test]
fn removing_a_project_definition_from_user_scope_points_at_the_project_file() {
    let resolved = github_in(&[(ConfigScope::Project, PROJECT_FILE)]);

    let error = remove_edit(&resolved, "github", ConfigScope::User).expect_err("not there");

    assert_eq!(
        error.hint(),
        format!("it is defined in the project config ({PROJECT_FILE}); use --scope project")
    );
}

#[test]
fn removing_a_name_nothing_defines_points_to_the_listing() {
    let error =
        remove_edit(&Resolved::default(), "github", ConfigScope::User).expect_err("not there");

    assert_eq!(
        error.problem(),
        "the mcp server github is not defined in the user config"
    );
    assert_eq!(
        error.hint(),
        "run servo mcp ls to see the configured servers"
    );
}

#[test]
fn a_definition_that_came_from_no_file_is_named_without_one() {
    let resolved = github_in(&[(ConfigScope::User, "")]);

    let error = remove_edit(&resolved, "github", ConfigScope::Project).expect_err("not there");

    assert_eq!(
        error.hint(),
        "it is defined in the user config; use --scope user"
    );
}

#[tokio::test]
async fn an_unapproved_project_server_cannot_be_probed_for_tools_or_logged_in() {
    let mut resolved = github_in(&[(ConfigScope::Project, PROJECT_FILE)]);
    resolved.servers.get_mut("github").expect("github").approved = false;
    let fake = Arc::new(Fake::serving());

    let error = tools(&resolved, "github", &SecretsHandle::new(), cwd(), None)
        .await
        .expect_err("tools refused");
    assert_eq!(error.kind(), Kind::NeedsApproval);
    assert!(error.hint().contains("servo mcp approve github"));

    let error = login(&resolved, "github", &SecretsHandle::new(), &|_| {
        panic!("an unapproved server must not open a login")
    })
    .await
    .expect_err("login refused");
    assert_eq!(error.kind(), Kind::NeedsApproval);
    assert_eq!(fake.attempts(), 0);
}

#[tokio::test]
async fn logging_in_to_an_unknown_server_names_the_configured_ones() {
    let error = login(
        &resolved(&["alpha"]),
        "gamma",
        &SecretsHandle::new(),
        &|_| {},
    )
    .await
    .expect_err("there is no gamma");

    assert_eq!(error.kind(), Kind::Usage);
    assert_eq!(error.problem(), "there is no mcp server called gamma");
    assert_eq!(error.hint(), "the configured servers are alpha");
}

#[tokio::test]
async fn logging_in_to_a_stdio_server_is_refused_and_points_to_env() {
    let error = login(
        &resolved(&["alpha"]),
        "alpha",
        &SecretsHandle::new(),
        &|_| {},
    )
    .await
    .expect_err("a stdio server has no login");

    assert_eq!(error.kind(), Kind::Usage);
    assert_eq!(
        error.problem(),
        "the mcp server alpha is a stdio server, which has no login"
    );
    assert!(error.hint().contains("env"), "{}", error.hint());
}

#[test]
fn only_http_and_https_urls_are_handed_to_the_browser_opener() {
    for url in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "ftp://h.example/file",
        "custom-app://launch",
        "not a url",
        "",
    ] {
        assert!(!open_browser(url), "{url:?} must not be opened");
    }
}

#[tokio::test]
async fn a_disabled_server_is_listed_as_disabled_and_never_started() {
    let mut resolved = resolved(&["off", "on"]);
    resolved
        .servers
        .get_mut("off")
        .expect("defined")
        .def
        .disabled = true;
    let fake = Arc::new(Fake::serving());

    let rows = probe(&resolved, &fake).await;

    assert_eq!(
        rows.iter()
            .map(|row| (row.name.as_str(), row.status.word()))
            .collect::<Vec<_>>(),
        [("off", "disabled"), ("on", "ready")]
    );
    assert_eq!(fake.attempts(), 1, "only the one in use is started");
    let refused = in_use(&resolved, "off").expect_err("refused");
    assert_eq!(refused.kind(), Kind::Disabled);
    assert!(
        refused.hint().contains("servo mcp enable off --scope user"),
        "{refused:?}"
    );
    assert!(in_use(&resolved, "on").is_ok());
    assert_eq!(
        in_use(&resolved, "gone").expect_err("unknown").kind(),
        Kind::Usage
    );
}

#[test]
fn a_toggle_writes_the_key_or_removes_it_in_the_scope_that_holds_the_entry() {
    let resolved = github_in(&[(ConfigScope::User, USER_FILE)]);
    let off = toggle_edit(&resolved, "github", ConfigScope::User, true).expect("an entry");
    let edit = off.edit.expect("a change");
    assert_eq!(edit.path, ["servers", "github", "disabled"]);
    assert_eq!(edit.change, SettingChange::Set(Value::Bool(true)));
    assert_eq!(off.shadowed_by, None);

    let on = toggle_edit(&resolved, "github", ConfigScope::User, false).expect("an entry");
    assert!(on.edit.is_none(), "already on");

    let mut disabled = resolved.clone();
    disabled
        .servers
        .get_mut("github")
        .expect("defined")
        .def
        .disabled = true;
    let on = toggle_edit(&disabled, "github", ConfigScope::User, false).expect("an entry");
    assert_eq!(on.edit.expect("a change").change, SettingChange::Remove);
}

#[test]
fn a_toggle_in_another_scope_says_where_the_entry_is() {
    let resolved = github_in(&[
        (ConfigScope::User, USER_FILE),
        (ConfigScope::Project, PROJECT_FILE),
    ]);
    let user = toggle_edit(&resolved, "github", ConfigScope::User, true).expect("an entry");
    assert_eq!(user.shadowed_by.as_deref(), Some(Path::new(PROJECT_FILE)));

    let only_user = github_in(&[(ConfigScope::User, USER_FILE)]);
    let fail = toggle_edit(&only_user, "github", ConfigScope::Project, true).expect_err("refused");
    assert!(fail.hint().contains(USER_FILE), "{fail:?}");
    assert!(toggle_edit(&only_user, "nothing", ConfigScope::User, true).is_err());
}

#[test]
fn an_entry_is_written_to_a_project_only_when_it_loads_from_there() {
    let resolved = Resolved::default();
    let def = |entry: Value| crate::config::parse_server("local", &entry, "").expect("parses");
    let variable = def(json!({ "command": "serve", "args": ["${API_KEY}"] }));
    let error = add_edit(&resolved, &variable, ConfigScope::Project).expect_err("is refused");
    assert!(error.problem().contains("API_KEY"), "{error}");
    let own = def(json!({ "command": "serve", "env": { "K": { "secret": "provider/acme" } } }));
    let error = add_edit(&resolved, &own, ConfigScope::Project).expect_err("is refused");
    assert!(error.problem().contains("provider/acme"), "{error}");
    for def in [variable, own] {
        assert!(add_edit(&resolved, &def, ConfigScope::User).is_ok());
    }
}

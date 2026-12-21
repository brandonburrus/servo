//! The operations behind `servo mcp` and `/mcp`, apart from how either prints them.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use servo_agent_sdk::{ConfigScope, SecretsHandle, SettingChange, SettingEdit};
use url::Url;

use crate::config::{Resolved, ServerDef, Transport};
use crate::connection::{Connections, Status, Transports};
use crate::error::McpError;
use crate::oauth::LoginPlan;

/// How long a listing waits for one server before reporting it as failed.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// How one configured server stands, as a listing shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowStatus {
    /// Connected, with this many tools.
    Ready {
        /// How many tools it offers.
        tools: usize,
    },
    /// The server wants a login that has not happened.
    NeedsLogin,
    /// The project defines it, but its exact definition is not approved.
    NeedsApproval,
    /// It could not be started or reached.
    Failed(String),
    /// A nearer file defines the same name, and this definition is not used.
    Shadowed {
        /// The file whose definition is in effect.
        by: PathBuf,
    },
}

impl RowStatus {
    /// The word `--json` uses: `ready`, `needs_login`, `needs_approval`, `failed`, or `shadowed`.
    #[must_use]
    pub fn word(&self) -> &'static str {
        match self {
            Self::Ready { .. } => "ready",
            Self::NeedsLogin => "needs_login",
            Self::NeedsApproval => "needs_approval",
            Self::Failed(_) => "failed",
            Self::Shadowed { .. } => "shadowed",
        }
    }
}

/// One line of a server listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// The server's name.
    pub name: String,
    /// `stdio`, `http`, or `sse`.
    pub transport: &'static str,
    /// Whether the definition is the user's or a project's.
    pub scope: ConfigScope,
    /// The file that defines it; empty when the settings did not come from a file.
    pub file: PathBuf,
    /// How it stands.
    pub status: RowStatus,
}

/// One tool a server offers.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolInfo {
    /// The tool's name.
    pub name: String,
    /// Its human title, when it has one.
    pub title: Option<String>,
    /// Its description.
    pub description: Option<String>,
    /// Its input JSON Schema.
    pub input_schema: Value,
}

/// Every server in effect, connected to and reported, then the definitions that lost.
///
/// Servers are probed together, each with a 10-second limit, and closed again before
/// this returns: a listing does not leave programs running.
pub async fn overview(resolved: &Resolved, secrets: &SecretsHandle, cwd: &Path) -> Vec<Row> {
    let connections = Connections::new(resolved.clone(), secrets, Arc::new(Transports));
    let rows = rows(&connections, resolved, cwd).await;
    connections.shutdown().await;
    rows
}

/// [`overview`] over connections that already exist, such as a session's.
pub(crate) async fn rows(connections: &Connections, resolved: &Resolved, cwd: &Path) -> Vec<Row> {
    let probes = connections.servers().map(|server| {
        let server = Arc::clone(server);
        let cwd = cwd.to_path_buf();
        async move {
            let status = tokio::time::timeout(PROBE_TIMEOUT, server.status(&cwd))
                .await
                .unwrap_or_else(|_| Status::Failed("it did not answer in time".to_owned()));
            let entry = server.entry();
            Row {
                name: entry.def.name.clone(),
                transport: entry.def.transport.kind(),
                scope: entry.scope,
                file: entry.file.clone(),
                status: match status {
                    Status::Ready { tools } => RowStatus::Ready { tools },
                    Status::NeedsLogin => RowStatus::NeedsLogin,
                    Status::NeedsApproval => RowStatus::NeedsApproval,
                    Status::Failed(problem) => RowStatus::Failed(problem),
                },
            }
        }
    });
    let mut rows = futures::future::join_all(probes).await;
    for lost in &resolved.shadowed {
        let transport = resolved
            .servers
            .get(&lost.name)
            .map_or("", |entry| entry.def.transport.kind());
        rows.push(Row {
            name: lost.name.clone(),
            transport,
            scope: lost.scope,
            file: lost.file.clone(),
            status: RowStatus::Shadowed {
                by: lost.by.clone(),
            },
        });
    }
    rows.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| shadow_rank(a).cmp(&shadow_rank(b)))
    });
    rows
}

fn shadow_rank(row: &Row) -> u8 {
    u8::from(matches!(row.status, RowStatus::Shadowed { .. }))
}

/// The tools of the server called `name`.
pub async fn tools(
    resolved: &Resolved,
    name: &str,
    secrets: &SecretsHandle,
    cwd: &Path,
) -> Result<Vec<ToolInfo>, McpError> {
    if !resolved.servers.contains_key(name) {
        return Err(unknown_server(resolved, name));
    }
    let connections = Connections::new(resolved.clone(), secrets, Arc::new(Transports));
    let server = connections.get(name).expect("the server was just found");
    let listed = server.tools(cwd).await;
    connections.shutdown().await;
    let mut tools: Vec<ToolInfo> = listed?
        .iter()
        .map(|tool| ToolInfo {
            name: tool.name.to_string(),
            title: tool.title.clone(),
            description: tool.description.as_deref().map(str::to_owned),
            input_schema: Value::Object((*tool.input_schema).clone()),
        })
        .collect();
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(tools)
}

/// The refusal for a server name nothing defines, with the names that are defined.
pub(crate) fn unknown_server(resolved: &Resolved, name: &str) -> McpError {
    let known: Vec<&str> = resolved.servers.keys().map(String::as_str).collect();
    let hint = if known.is_empty() {
        "no mcp servers are configured; add one with `servo mcp add`".to_owned()
    } else {
        format!("the configured servers are {}", known.join(", "))
    };
    McpError::usage(format!("there is no mcp server called `{name}`"), hint)
}

/// The config edit that adds `def` to a file of `scope`.
///
/// Refused when `resolved` already defines the name at that scope, so an add never
/// replaces an entry unseen; `servo mcp rm` it first.
pub fn add_edit(
    resolved: &Resolved,
    def: &ServerDef,
    scope: ConfigScope,
) -> Result<SettingEdit, McpError> {
    let existing = resolved
        .servers
        .get(&def.name)
        .map(|entry| (entry.scope, &entry.file))
        .into_iter()
        .chain(
            resolved
                .shadowed
                .iter()
                .filter(|lost| lost.name == def.name)
                .map(|lost| (lost.scope, &lost.file)),
        )
        .find(|(found, _)| *found == scope);
    if let Some((_, file)) = existing {
        let place = if file.as_os_str().is_empty() {
            "the config".to_owned()
        } else {
            file.display().to_string()
        };
        return Err(McpError::usage(
            format!(
                "the mcp server `{}` is already defined in {place}",
                def.name
            ),
            format!(
                "remove it first with `servo mcp rm {} --scope {}`",
                def.name,
                scope.as_str()
            ),
        ));
    }
    Ok(SettingEdit {
        plugin: "mcp".to_owned(),
        path: vec!["servers".to_owned(), def.name.clone()],
        change: SettingChange::Set(def.to_json()),
        scope,
        file: None,
    })
}

/// The config edit that removes the server called `name` from a file of `scope`.
///
/// For a project scope that is the nearest project file that defines it, and the
/// refusal names where the server is defined when `scope` does not hold it.
pub fn remove_edit(
    resolved: &Resolved,
    name: &str,
    scope: ConfigScope,
) -> Result<SettingEdit, McpError> {
    let defined: Vec<(ConfigScope, &PathBuf)> = resolved
        .servers
        .get(name)
        .map(|entry| (entry.scope, &entry.file))
        .into_iter()
        .chain(
            resolved
                .shadowed
                .iter()
                .filter(|lost| lost.name == name)
                .map(|lost| (lost.scope, &lost.file)),
        )
        .collect();
    // The nearest file is the last one read, and a winner is nearer than any loser.
    let found = defined
        .iter()
        .find(|(found, _)| *found == scope)
        .map(|(_, file)| (*file).clone());
    let Some(file) = found else {
        let hint = match defined.first() {
            Some((other, file)) => format!(
                "it is defined in the {} config{}; use `--scope {}`",
                other.as_str(),
                if file.as_os_str().is_empty() {
                    String::new()
                } else {
                    format!(" ({})", file.display())
                },
                other.as_str()
            ),
            None => "run `servo mcp ls` to see the configured servers".to_owned(),
        };
        return Err(McpError::usage(
            format!(
                "the mcp server `{name}` is not defined in the {} config",
                scope.as_str()
            ),
            hint,
        ));
    };
    Ok(SettingEdit {
        plugin: "mcp".to_owned(),
        path: vec!["servers".to_owned(), name.to_owned()],
        change: SettingChange::Remove,
        scope,
        file: (scope == ConfigScope::Project).then_some(file),
    })
}

/// Run the OAuth login for the server called `name` and return the scopes granted.
///
/// `announce` is told the authorization URL and anything else the person needs to see
/// while the flow waits. The browser is opened as well when the system can.
pub async fn login(
    resolved: &Resolved,
    name: &str,
    secrets: &SecretsHandle,
    announce: &(dyn Fn(&str) + Sync),
) -> Result<Vec<String>, McpError> {
    let entry = resolved
        .servers
        .get(name)
        .ok_or_else(|| unknown_server(resolved, name))?;
    if !entry.approved {
        return Err(McpError::needs_approval(name));
    }
    let (url, oauth) = match &entry.def.transport {
        Transport::Http { url, oauth, .. } | Transport::Sse { url, oauth, .. } => {
            (url, oauth.as_ref())
        }
        Transport::Stdio { .. } => {
            return Err(McpError::usage(
                format!("the mcp server `{name}` is a stdio server, which has no login"),
                "login applies to `http` and `sse` servers; a stdio server gets its credentials from `env`",
            ));
        }
    };
    let http =
        crate::http::oauth_http_client(url).map_err(|error| McpError::connect(name, error))?;
    let outcome = crate::oauth::login(LoginPlan {
        server: name,
        url,
        oauth,
        secrets,
        http,
        open_browser: &open_browser,
        announce,
    })
    .await?;
    Ok(outcome.scopes)
}

/// Ask the system to open `url` in the person's browser; whether it was asked.
///
/// The URL comes from a server's metadata, so only `http` and `https` are opened:
/// anything else handed to `open` could launch an application.
fn open_browser(url: &str) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let spawned = std::process::Command::new(program)
        .arg(parsed.as_str())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    match spawned {
        Ok(mut child) => {
            // Reaped on its own thread so a finished opener is not left a zombie.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            true
        }
        Err(_) => false,
    }
}

/// Delete the stored login for the server called `name`; whether there was one.
pub fn forget_login(name: &str, secrets: &SecretsHandle) -> Result<bool, McpError> {
    crate::oauth::forget(name, secrets)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Transport, ValueSource};
    use crate::error::Kind;
    use crate::testing::server::Fixture;
    use crate::testing::{Fake, Step, entry, resolved, shadowed};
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
        rows(&connections, resolved, cwd()).await
    }

    fn stdio_def(name: &str) -> ServerDef {
        ServerDef {
            name: name.to_owned(),
            transport: Transport::Stdio {
                command: "run-it".to_owned(),
                args: vec!["--quiet".to_owned()],
                env: BTreeMap::from([("MODE".to_owned(), ValueSource::Plain("ro".to_owned()))]),
                cwd: None,
            },
            description: Some("Does a thing.".to_owned()),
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
                "mcp server `beta` could not be reached: the fixture refused to start".to_owned()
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
    async fn a_server_that_does_not_answer_is_failed_after_the_probe_limit_and_probes_run_together()
    {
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
            overview(&Resolved::default(), &SecretsHandle::new(), cwd()).await,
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

        let error = tools(&resolved, "gamma", &SecretsHandle::new(), cwd())
            .await
            .expect_err("there is no gamma");

        assert_eq!(error.kind(), Kind::Usage);
        assert_eq!(error.problem(), "there is no mcp server called `gamma`");
        assert_eq!(error.hint(), "the configured servers are alpha, beta");
    }

    #[tokio::test]
    async fn asking_for_the_tools_of_a_server_when_none_is_configured_points_to_add() {
        let error = tools(&Resolved::default(), "gamma", &SecretsHandle::new(), cwd())
            .await
            .expect_err("nothing is configured");

        assert_eq!(error.kind(), Kind::Usage);
        assert_eq!(
            error.hint(),
            "no mcp servers are configured; add one with `servo mcp add`"
        );
    }

    #[test]
    fn adding_a_new_name_is_a_set_of_its_entry_under_servers() {
        let def = stdio_def("github");

        for scope in [ConfigScope::User, ConfigScope::Project] {
            let edit = add_edit(&Resolved::default(), &def, scope).expect("adds");

            assert_eq!(
                edit,
                SettingEdit {
                    plugin: "mcp".to_owned(),
                    path: vec!["servers".to_owned(), "github".to_owned()],
                    change: SettingChange::Set(def.to_json()),
                    scope,
                    file: None,
                }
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
            format!("the mcp server `github` is already defined in {USER_FILE}")
        );
        assert_eq!(
            error.hint(),
            "remove it first with `servo mcp rm github --scope user`"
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
            "the mcp server `github` is already defined in the config"
        );
    }

    #[test]
    fn removing_from_user_scope_edits_the_user_file_without_naming_one() {
        let resolved = github_in(&[(ConfigScope::User, USER_FILE)]);

        let edit = remove_edit(&resolved, "github", ConfigScope::User).expect("removes");

        assert_eq!(
            edit,
            SettingEdit {
                plugin: "mcp".to_owned(),
                path: vec!["servers".to_owned(), "github".to_owned()],
                change: SettingChange::Remove,
                scope: ConfigScope::User,
                file: None,
            }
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
            "the mcp server `github` is not defined in the project config"
        );
        assert_eq!(
            error.hint(),
            format!("it is defined in the user config ({USER_FILE}); use `--scope user`")
        );
    }

    #[test]
    fn removing_a_project_definition_from_user_scope_points_at_the_project_file() {
        let resolved = github_in(&[(ConfigScope::Project, PROJECT_FILE)]);

        let error = remove_edit(&resolved, "github", ConfigScope::User).expect_err("not there");

        assert_eq!(
            error.hint(),
            format!("it is defined in the project config ({PROJECT_FILE}); use `--scope project`")
        );
    }

    #[test]
    fn removing_a_name_nothing_defines_points_to_the_listing() {
        let error =
            remove_edit(&Resolved::default(), "github", ConfigScope::User).expect_err("not there");

        assert_eq!(
            error.problem(),
            "the mcp server `github` is not defined in the user config"
        );
        assert_eq!(
            error.hint(),
            "run `servo mcp ls` to see the configured servers"
        );
    }

    #[test]
    fn a_definition_that_came_from_no_file_is_named_without_one() {
        let resolved = github_in(&[(ConfigScope::User, "")]);

        let error = remove_edit(&resolved, "github", ConfigScope::Project).expect_err("not there");

        assert_eq!(
            error.hint(),
            "it is defined in the user config; use `--scope user`"
        );
    }

    #[tokio::test]
    async fn an_unapproved_project_server_cannot_be_probed_for_tools_or_logged_in() {
        let mut resolved = github_in(&[(ConfigScope::Project, PROJECT_FILE)]);
        resolved.servers.get_mut("github").expect("github").approved = false;
        let fake = Arc::new(Fake::serving());

        let error = tools(&resolved, "github", &SecretsHandle::new(), cwd())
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
        assert_eq!(error.problem(), "there is no mcp server called `gamma`");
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
            "the mcp server `alpha` is a stdio server, which has no login"
        );
        assert!(error.hint().contains("`env`"), "{}", error.hint());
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
}

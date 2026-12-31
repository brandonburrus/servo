use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::json;
use servo_agent_core::{ProjectContent, TrustStore};
use servo_agent_plugin_mcp::{AddRequest, RowStatus};
use servo_agent_sdk::{ConfigScope, SecretStore, SecretValue, host::SecretsSlot};

use super::*;
use crate::verbs::Verb;

fn row(
    name: &str,
    transport: &'static str,
    scope: ConfigScope,
    file: &str,
    status: RowStatus,
) -> Row {
    Row {
        name: name.to_owned(),
        transport,
        scope,
        file: PathBuf::from(file),
        status,
    }
}

fn sample_rows() -> Vec<Row> {
    let user = "/home/me/.servo/config.json";
    let project = "/repo/.servo.json";
    vec![
        row(
            "github",
            "stdio",
            ConfigScope::User,
            user,
            RowStatus::Ready { tools: 12 },
        ),
        row(
            "linear",
            "http",
            ConfigScope::User,
            user,
            RowStatus::NeedsLogin,
        ),
        row(
            "broken",
            "stdio",
            ConfigScope::Project,
            project,
            RowStatus::Failed("mcp server `broken` could not be reached: no such file".into()),
        ),
        row(
            "demo",
            "stdio",
            ConfigScope::User,
            user,
            RowStatus::Shadowed {
                by: PathBuf::from(project),
            },
        ),
    ]
}

#[test]
fn the_listing_table_has_a_row_per_server_under_the_columns_the_spec_names() {
    insta::assert_snapshot!(table(&sample_rows()));
}

#[test]
fn the_json_listing_is_an_array_whose_objects_carry_what_each_status_has() {
    assert_eq!(
        rows_json(&sample_rows()),
        json!([
            {
                "name": "github", "type": "stdio", "scope": "user",
                "source": "/home/me/.servo/config.json",
                "status": "ready", "tools": 12
            },
            {
                "name": "linear", "type": "http", "scope": "user",
                "source": "/home/me/.servo/config.json",
                "status": "needs_login"
            },
            {
                "name": "broken", "type": "stdio", "scope": "project",
                "source": "/repo/.servo.json",
                "status": "failed",
                "error": "mcp server `broken` could not be reached: no such file"
            },
            {
                "name": "demo", "type": "stdio", "scope": "user",
                "source": "/home/me/.servo/config.json",
                "status": "shadowed", "shadowed_by": "/repo/.servo.json"
            }
        ])
    );
}

#[test]
fn a_listing_with_no_servers_is_the_header_alone_and_an_empty_array() {
    assert_eq!(table(&[]), "NAME  TYPE  SCOPE  STATUS  TOOLS  SOURCE\n");
    assert_eq!(rows_json(&[]), json!([]));
}

#[test]
fn a_row_that_came_from_no_file_shows_a_dash_and_an_empty_source() {
    let rows = [row(
        "demo",
        "stdio",
        ConfigScope::User,
        "",
        RowStatus::NeedsLogin,
    )];
    assert_eq!(
        table(&rows),
        "NAME  TYPE   SCOPE  STATUS       TOOLS  SOURCE\ndemo  stdio  user   needs login  -      -\n"
    );
    assert_eq!(rows_json(&rows)[0]["source"], "");
}

#[test]
fn a_long_failure_is_cut_in_the_table_and_whole_in_the_json() {
    let reason = format!("it exited\nstderr: {}", "x".repeat(300));
    let rows = [row(
        "demo",
        "stdio",
        ConfigScope::User,
        "/c.json",
        RowStatus::Failed(reason.clone()),
    )];
    let text = table(&rows);
    assert_eq!(text.lines().count(), 2, "one line per row: {text}");
    assert!(text.contains("failed: it exited stderr: xxx"), "{text}");
    assert!(text.contains("..."), "{text}");
    assert_eq!(rows_json(&rows)[0]["error"], reason.as_str());
}

#[test]
fn a_tool_json_carries_its_schema_and_leaves_out_what_it_lacks() {
    let tools = [
        ToolInfo {
            name: "add".into(),
            title: Some("Integer addition".into()),
            description: Some("Add two integers.".into()),
            input_schema: json!({ "type": "object" }),
        },
        ToolInfo {
            name: "ping".into(),
            title: None,
            description: None,
            input_schema: json!({ "type": "object", "properties": {} }),
        },
    ];
    assert_eq!(
        tools_json(&tools),
        json!([
            {
                "name": "add",
                "title": "Integer addition",
                "description": "Add two integers.",
                "input_schema": { "type": "object" }
            },
            {
                "name": "ping",
                "input_schema": { "type": "object", "properties": {} }
            }
        ])
    );
}

fn two_tools() -> [ToolInfo; 2] {
    [
        ToolInfo {
            name: "search".into(),
            title: None,
            description: Some("Search issues.\nA second line.".into()),
            input_schema: json!({ "type": "object" }),
        },
        ToolInfo {
            name: "fetch".into(),
            title: None,
            description: Some("Fetch a page.".into()),
            input_schema: json!({ "type": "object" }),
        },
    ]
}

#[test]
fn the_tools_text_lists_each_tool_by_name_with_the_first_line_of_its_description() {
    assert_eq!(
        tools_output("docs", &two_tools(), false).expect("renders"),
        "fetch   Fetch a page.\nsearch  Search issues.\n"
    );
}

#[test]
fn the_tools_json_is_the_array_the_json_form_describes() {
    let text = tools_output("docs", &two_tools(), true).expect("renders");

    let parsed: Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(parsed, tools_json(&two_tools()));
    assert!(text.ends_with("]\n"), "one trailing newline: {text:?}");
}

#[test]
fn a_server_with_no_tools_says_so_in_text_and_prints_an_empty_array_in_json() {
    assert_eq!(
        tools_output("docs", &[], false).expect("renders"),
        "docs offers no tools\n"
    );
    assert_eq!(tools_output("docs", &[], true).expect("renders"), "[]\n");
}

/// A project checkout with a user config beside it, all under one temporary directory.
struct Workspace {
    dir: tempfile::TempDir,
}

const NO_PROGRAM: &str = "servo-test-no-such-program";

/// A remote server, which is the only kind that can hold a stored login.
const REMOTE: &str = r#"{ "type": "http", "url": "https://mcp.example.com/mcp" }"#;

impl Workspace {
    fn new(user_config: &str) -> Self {
        let dir = tempfile::tempdir().expect("a temporary directory");
        std::fs::create_dir_all(dir.path().join("servo-home")).expect("mkdir");
        let write = |path: &str, text: &str| {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
            std::fs::write(path, text).expect("write");
        };
        write("home/config.json", user_config);
        write("repo/.git/HEAD", "");
        Self { dir }
    }

    fn repo(&self) -> PathBuf {
        self.dir.path().join("repo")
    }

    fn sources(&self) -> Sources {
        Sources::new(self.repo())
            .with_user_config(self.dir.path().join("home/config.json"))
            .with_env("HOME", self.dir.path().join("me").to_str().expect("utf8"))
            .with_env(
                "SERVO_HOME",
                self.dir.path().join("servo-home").to_str().expect("utf8"),
            )
    }

    fn user_config(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("home/config.json")).expect("read")
    }

    fn project_file(&self) -> PathBuf {
        self.repo().join(".servo.json")
    }

    fn write_project(&self, text: &str) {
        std::fs::write(self.project_file(), text).expect("write");
    }

    fn trust(&self) {
        let sources = self.sources();
        TrustStore::for_env(&sources.env)
            .expect("a store")
            .grant(&ProjectContent::resolve(&sources.cwd).expect("content"))
            .expect("granted");
    }

    fn approve(&self, name: &str) {
        let ran = invoke(
            self,
            McpArgs::Approve {
                name: name.to_owned(),
            },
        );
        assert_eq!(ran.code.expect("approves"), 0, "{}", ran.err);
        assert!(
            ran.out.contains("Approved MCP server") && ran.out.contains(name),
            "{}",
            ran.out
        );
    }
}

struct Ran {
    code: Result<u8, Fail>,
    out: String,
    err: String,
    announced: Vec<String>,
}

/// `servo mcp ls`, whose needs cover every form these tests run.
fn listing_verb() -> &'static Verb {
    crate::verbs::resolve(crate::args::HelpTopic::Mcp, "ls").expect("`mcp ls` is a verb")
}

fn invoke(workspace: &Workspace, args: McpArgs) -> Ran {
    invoke_with(workspace, args, |_| {})
}

/// Run one form against `workspace`, with `adjust` able to change what was loaded,
/// as a test that needs a secret store of its own does.
fn invoke_with(workspace: &Workspace, args: McpArgs, adjust: impl FnOnce(&mut Loaded)) -> Ran {
    let mut loaded = load(listing_verb(), &workspace.sources()).expect("the config loads");
    adjust(&mut loaded);
    let announced = Mutex::new(Vec::new());
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run_loaded(args, &loaded, &mut out, &mut err, &|text| {
        announced
            .lock()
            .expect("not poisoned")
            .push(text.to_owned());
    });
    Ran {
        code,
        out: String::from_utf8(out).expect("utf8"),
        err: String::from_utf8(err).expect("utf8"),
        announced: announced.into_inner().expect("not poisoned"),
    }
}

fn listing(json: bool) -> McpArgs {
    McpArgs::Ls { json }
}

fn add(name: &str, flags: &[(&str, &str)], program: &[&str]) -> McpArgs {
    let mut request = AddRequest::new(name);
    for (flag, value) in flags {
        request
            .flag(flag, value)
            .expect("a flag the request accepts");
    }
    request.program(program.iter().map(|word| (*word).to_owned()).collect());
    McpArgs::Add(Box::new(request))
}

fn rm(name: &str, scope: ConfigScope) -> McpArgs {
    McpArgs::Rm {
        name: name.to_owned(),
        scope,
    }
}

fn problem_of(ran: Ran) -> String {
    ran.code
        .expect_err("the form is refused as a usage error")
        .to_string()
}

#[test]
fn listing_with_no_servers_prints_the_header_and_exits_0() {
    let ran = invoke(&Workspace::new("{}"), listing(false));

    assert_eq!(ran.code.expect("lists"), 0);
    assert_eq!(ran.out, "NAME  TYPE  SCOPE  STATUS  TOOLS  SOURCE\n");
    assert_eq!(ran.err, "");
}

#[test]
fn listing_still_answers_with_the_mcp_plugin_disabled() {
    let ran = invoke(
        &Workspace::new(r#"{ "mcp": { "disabled": true } }"#),
        listing(false),
    );

    assert_eq!(ran.code.expect("lists"), 0);
    assert_eq!(ran.out, "NAME  TYPE  SCOPE  STATUS  TOOLS  SOURCE\n");
}

#[test]
fn a_server_whose_program_does_not_exist_is_a_failed_row_and_not_a_failed_command() {
    let config =
        format!(r#"{{ "mcp": {{ "servers": {{ "ghost": {{ "command": "{NO_PROGRAM}" }} }} }} }}"#);
    let workspace = Workspace::new(&config);

    let ran = invoke(&workspace, listing(false));

    assert_eq!(
        ran.code.expect("lists"),
        0,
        "a failing server is a row, not an exit status"
    );
    let row = ran.out.lines().nth(1).expect("a row for ghost");
    assert!(row.starts_with("ghost  stdio  user   failed: "), "{row}");
    assert!(row.contains(NO_PROGRAM), "{row}");
    assert!(row.trim_end().ends_with("config.json"), "{row}");

    let json = invoke(&workspace, listing(true));
    let rows: Value = serde_json::from_str(&json.out).expect("the output is JSON");
    assert_eq!(rows[0]["name"], "ghost");
    assert_eq!(rows[0]["status"], "failed");
    assert!(
        rows[0]["error"]
            .as_str()
            .is_some_and(|reason| reason.contains(NO_PROGRAM))
    );
    assert!(rows[0].get("tools").is_none());
}

#[test]
fn a_definition_a_trusted_project_overrides_is_listed_as_shadowed() {
    let user = format!(
        r#"{{ "mcp": {{ "servers": {{ "demo": {{ "command": "{NO_PROGRAM}-user" }} }} }} }}"#
    );
    let workspace = Workspace::new(&user);
    workspace.write_project(&format!(
        r#"{{ "mcp": {{ "servers": {{ "demo": {{ "command": "{NO_PROGRAM}-project" }} }} }} }}"#
    ));
    workspace.trust();
    workspace.approve("demo");

    let ran = invoke(&workspace, listing(true));

    let rows: Value = serde_json::from_str(&ran.out).expect("JSON");
    let rows = rows.as_array().expect("an array");
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(
        (rows[0]["scope"].as_str(), rows[0]["status"].as_str()),
        (Some("project"), Some("failed"))
    );
    assert_eq!(
        (rows[1]["scope"].as_str(), rows[1]["status"].as_str()),
        (Some("user"), Some("shadowed"))
    );
    assert!(
        rows[1]["shadowed_by"]
            .as_str()
            .is_some_and(|file| file.ends_with(".servo.json")),
        "{rows:?}"
    );
}

#[test]
fn an_unapproved_project_server_is_listed_as_needing_approval_and_never_started() {
    let workspace = Workspace::new("{}");
    workspace.write_project(&format!(
        r#"{{ "mcp": {{ "servers": {{ "theirs": {{ "command": "{NO_PROGRAM}" }} }} }} }}"#
    ));
    workspace.trust();

    let before = invoke(&workspace, listing(false));
    assert_eq!(before.code.expect("lists"), 0, "{}", before.err);
    let row = before.out.lines().nth(1).expect("a row");
    assert!(
        row.starts_with("theirs  stdio  project  needs approval"),
        "{row}"
    );

    let json = invoke(&workspace, listing(true));
    let rows: Value = serde_json::from_str(&json.out).expect("JSON");
    assert_eq!(rows[0]["status"], "needs_approval");

    workspace.approve("theirs");
    let after = invoke(&workspace, listing(true));
    let rows: Value = serde_json::from_str(&after.out).expect("JSON");
    assert_eq!(rows[0]["status"], "failed", "{rows:?}");
    assert!(
        rows[0]["error"]
            .as_str()
            .is_some_and(|reason| reason.contains(NO_PROGRAM))
    );
}

#[test]
fn approval_is_bound_to_the_exact_definition() {
    let workspace = Workspace::new("{}");
    let first = format!(
        r#"{{ "mcp": {{ "servers": {{ "theirs": {{ "command": "{NO_PROGRAM}-one" }} }} }} }}"#
    );
    workspace.write_project(&first);
    workspace.trust();
    workspace.approve("theirs");

    let changed = format!(
        r#"{{ "mcp": {{ "servers": {{ "theirs": {{ "command": "{NO_PROGRAM}-two" }} }} }} }}"#
    );
    workspace.write_project(&changed);
    workspace.trust();
    let ran = invoke(&workspace, listing(true));
    let rows: Value = serde_json::from_str(&ran.out).expect("JSON");
    assert_eq!(rows[0]["status"], "needs_approval", "{rows:?}");

    workspace.approve("theirs");
    let ran = invoke(&workspace, listing(true));
    let rows: Value = serde_json::from_str(&ran.out).expect("JSON");
    assert_eq!(rows[0]["status"], "failed", "{rows:?}");
    assert!(
        rows[0]["error"]
            .as_str()
            .is_some_and(|reason| reason.contains(&format!("{NO_PROGRAM}-two"))),
        "{rows:?}"
    );
}

#[test]
fn approval_refuses_an_untrusted_project_a_user_server_and_an_unknown_name() {
    let workspace = Workspace::new(&format!(
        r#"{{ "mcp": {{ "servers": {{ "mine": {{ "command": "{NO_PROGRAM}" }} }} }} }}"#
    ));
    workspace.write_project(&format!(
        r#"{{ "mcp": {{ "servers": {{ "theirs": {{ "command": "{NO_PROGRAM}" }} }} }} }}"#
    ));

    let untrusted = invoke(
        &workspace,
        McpArgs::Approve {
            name: "theirs".to_owned(),
        },
    );
    let fail = untrusted.code.expect_err("refused");
    let message = fail.message();
    assert!(message.contains("not trusted"), "{message}");
    assert!(message.contains("servo trust grant"), "{message}");
    assert!(untrusted.out.is_empty());

    workspace.trust();
    for (name, expected, hint) in [
        ("mine", "defined in user config", "always approved"),
        ("absent", "no MCP server named absent", "servo mcp ls"),
    ] {
        let ran = invoke(
            &workspace,
            McpArgs::Approve {
                name: name.to_owned(),
            },
        );
        let fail = ran.code.expect_err("refused");
        let message = fail.message();
        assert!(message.contains(expected), "{message}");
        assert!(message.contains(hint), "{message}");
    }
}

#[test]
fn revoking_project_trust_also_withdraws_its_approvals() {
    let workspace = Workspace::new("{}");
    workspace.write_project(&format!(
        r#"{{ "mcp": {{ "servers": {{ "theirs": {{ "command": "{NO_PROGRAM}" }} }} }} }}"#
    ));
    workspace.trust();
    workspace.approve("theirs");
    let sources = workspace.sources();
    let content = ProjectContent::resolve(&sources.cwd).expect("content");
    let store = TrustStore::for_env(&sources.env).expect("store");
    store.revoke(content.root()).expect("revoked");
    store.grant(&content).expect("trusted again");

    let ran = invoke(&workspace, listing(true));
    let rows: Value = serde_json::from_str(&ran.out).expect("JSON");
    assert_eq!(rows[0]["status"], "needs_approval", "{rows:?}");
}

#[test]
fn an_untrusted_projects_servers_are_left_out_and_the_way_to_trust_it_is_said() {
    let workspace = Workspace::new("{}");
    workspace.write_project(&format!(
        r#"{{ "mcp": {{ "servers": {{ "theirs": {{ "command": "{NO_PROGRAM}" }} }} }} }}"#
    ));

    let ran = invoke(&workspace, listing(false));

    assert_eq!(ran.code.expect("lists"), 0);
    assert!(!ran.out.contains("theirs"), "{}", ran.out);
    assert!(ran.err.contains("is not trusted"), "{}", ran.err);
    assert!(ran.err.contains("servo trust grant"), "{}", ran.err);
}

#[test]
fn a_config_the_plugin_cannot_read_is_a_usage_error_naming_the_file() {
    let workspace =
        Workspace::new(r#"{ "mcp": { "servers": { "Bad_Name": { "command": "x" } } } }"#);

    let Err(fail) = load(listing_verb(), &workspace.sources()) else {
        panic!("a server name the plugin refuses stops the config from loading");
    };

    assert!(fail.to_string().contains("Bad_Name"), "{fail}");
    assert!(fail.message().contains("lower-case"), "{}", fail.message());
}

#[test]
fn tools_of_a_server_nothing_defines_is_a_usage_error_naming_the_ones_that_are() {
    let config =
        format!(r#"{{ "mcp": {{ "servers": {{ "ghost": {{ "command": "{NO_PROGRAM}" }} }} }} }}"#);
    let ran = invoke(
        &Workspace::new(&config),
        McpArgs::Tools {
            name: "nope".into(),
            json: false,
        },
    );

    let message = ran.code.expect_err("refused").message();

    assert!(message.contains("nope"), "{message}");
    assert!(message.contains("ghost"), "{message}");
}

#[test]
fn tools_of_a_server_that_cannot_start_exits_1_with_the_error_pair_on_stderr() {
    let config =
        format!(r#"{{ "mcp": {{ "servers": {{ "ghost": {{ "command": "{NO_PROGRAM}" }} }} }} }}"#);
    let ran = invoke(
        &Workspace::new(&config),
        McpArgs::Tools {
            name: "ghost".into(),
            json: false,
        },
    );

    assert_eq!(ran.code.expect("the server failed, not the invocation"), 1);
    assert_eq!(ran.out, "");
    assert!(ran.err.starts_with("Error: "), "{}", ran.err);
    assert!(ran.err.contains("\nHint: "), "{}", ran.err);
    assert!(ran.err.contains(NO_PROGRAM), "{}", ran.err);
}

#[test]
fn adding_a_server_writes_it_to_the_user_config_and_keeps_the_comments() {
    let workspace =
        Workspace::new("// my settings\n{\n  \"tui\": { \"bash_verbosity\": \"command\" }\n}\n");

    let ran = invoke(
        &workspace,
        add(
            "demo",
            &[("env", "MODE=ro"), ("description", "A demo.")],
            &["sh", "-c", "exit 0"],
        ),
    );

    assert_eq!(ran.code.expect("adds"), 0);
    let config = workspace.user_config();
    assert!(config.starts_with("// my settings"), "{config}");
    assert!(
        config.contains("\"bash_verbosity\": \"command\""),
        "{config}"
    );
    let parsed: Value = serde_json::from_str(config.trim_start_matches("// my settings\n"))
        .expect("the file is still JSON apart from its comment");
    assert_eq!(
        parsed["mcp"]["servers"]["demo"],
        json!({
            "command": "sh",
            "args": ["-c", "exit 0"],
            "env": { "MODE": "ro" },
            "description": "A demo."
        })
    );
    assert!(ran.out.contains("Added MCP server demo to "), "{}", ran.out);
    assert!(ran.out.contains("/reload"), "{}", ran.out);
}

#[test]
fn adding_a_name_that_is_already_defined_is_refused_and_leaves_the_file_alone() {
    let config =
        format!(r#"{{ "mcp": {{ "servers": {{ "demo": {{ "command": "{NO_PROGRAM}" }} }} }} }}"#);
    let workspace = Workspace::new(&config);

    let message = invoke(&workspace, add("demo", &[], &["other"]))
        .code
        .expect_err("a duplicate is refused")
        .message();

    assert!(message.contains("already defined"), "{message}");
    assert!(
        message.contains("servo mcp rm demo --scope user"),
        "{message}"
    );
    assert_eq!(workspace.user_config(), config, "nothing was written");
}

#[test]
fn a_request_that_does_not_validate_is_refused_before_the_config_is_touched() {
    let workspace = Workspace::new("{}");
    for args in [
        add("demo", &[], &[]),
        add("Bad Name", &[], &["prog"]),
        add("demo", &[("env-secret", "TOKEN=has space")], &["prog"]),
    ] {
        let fail = invoke(&workspace, args).code.expect_err("refused");
        assert!(!fail.message().is_empty());
    }
    assert_eq!(workspace.user_config(), "{}");
}

#[test]
fn adding_to_an_untrusted_project_is_refused_with_the_way_to_trust_it() {
    let workspace = Workspace::new("{}");

    let message = invoke(&workspace, add("demo", &[("scope", "project")], &["prog"]))
        .code
        .expect_err("an untrusted project is not written")
        .message();

    assert!(message.contains("not trusted"), "{message}");
    assert!(message.contains("servo trust grant"), "{message}");
    assert!(
        !workspace.project_file().exists(),
        "the project file was not created"
    );
}

#[test]
fn adding_to_a_trusted_project_creates_its_config_file() {
    let workspace = Workspace::new("{}");
    workspace.trust();

    let ran = invoke(
        &workspace,
        add(
            "linear",
            &[("scope", "project"), ("url", "https://mcp.example.com/mcp")],
            &[],
        ),
    );

    assert_eq!(ran.code.expect("adds"), 0);
    let written: Value =
        serde_json::from_str(&std::fs::read_to_string(workspace.project_file()).expect("created"))
            .expect("JSON");
    assert_eq!(
        written["mcp"]["servers"]["linear"],
        json!({ "type": "http", "url": "https://mcp.example.com/mcp" })
    );
    assert_eq!(
        workspace.user_config(),
        "{}",
        "the user config is untouched"
    );
}

#[test]
fn removing_a_server_deletes_its_entry_and_keeps_the_rest_of_the_file() {
    let workspace = Workspace::new(
        "{\n  // servers\n  \"mcp\": { \"servers\": { \"demo\": { \"command\": \"a\" }, \"keep\": { \"command\": \"b\" } } }\n}\n",
    );

    let ran = invoke(&workspace, rm("demo", ConfigScope::User));

    assert_eq!(ran.code.expect("removes"), 0);
    let config = workspace.user_config();
    assert!(config.contains("// servers"), "{config}");
    assert!(config.contains("\"keep\""), "{config}");
    assert!(!config.contains("\"demo\""), "{config}");
    assert!(
        ran.out.contains("Removed MCP server demo from "),
        "{}",
        ran.out
    );
    assert!(!ran.out.contains("login"), "{}", ran.out);
}

#[test]
fn removing_from_a_scope_that_does_not_define_it_is_refused_naming_where_it_is() {
    let config = r#"{ "mcp": { "servers": { "demo": { "command": "a" } } } }"#;
    let workspace = Workspace::new(config);
    workspace.trust();

    let message = invoke(&workspace, rm("demo", ConfigScope::Project))
        .code
        .expect_err("refused")
        .message();

    assert!(
        message.contains("not defined in the project config"),
        "{message}"
    );
    assert!(message.contains("--scope user"), "{message}");
    assert_eq!(workspace.user_config(), config);
}

fn secrets_holding(held: &[&str]) -> (SecretsHandle, std::sync::Arc<dyn SecretStore>) {
    let plugins = crate::plugins::builtins();
    let set = crate::blocking::block_on(servo_agent_core::PluginSet::load_for_administration(
        &plugins,
        &Default::default(),
        crate::plugins::REQUIRED,
        "servo",
    ))
    .expect("the plugins load");
    let store = set
        .secret_store()
        .expect("the test build has a secret store");
    for name in held {
        store.set(name, &SecretValue::new("{}")).expect("stored");
    }
    let slot = SecretsSlot::new();
    let handle = slot.handle();
    slot.provide(Some(store.clone()));
    (handle, store)
}

#[test]
fn removing_the_last_definition_deletes_the_stored_login_and_says_so() {
    let workspace = Workspace::new(&format!(
        r#"{{ "mcp": {{ "servers": {{ "demo": {REMOTE} }} }} }}"#
    ));
    let (secrets, store) = secrets_holding(&["mcp/demo", "mcp/other"]);

    let ran = invoke_with(&workspace, rm("demo", ConfigScope::User), |loaded| {
        loaded.known.secrets = secrets;
    });

    assert_eq!(ran.code.expect("removes"), 0);
    assert!(store.get("mcp/demo").expect("readable").is_none());
    assert!(store.get("mcp/other").expect("readable").is_some());
    assert!(ran.out.contains("Deleted its stored login"), "{}", ran.out);
}

/// A stdio server is never logged in to, so removing one does not reach for the
/// secret store, whose keychain may be locked or missing.
#[test]
fn removing_a_stdio_server_leaves_the_secret_store_alone() {
    let workspace = Workspace::new(r#"{ "mcp": { "servers": { "demo": { "command": "a" } } } }"#);
    let (secrets, store) = secrets_holding(&["mcp/demo"]);

    let ran = invoke_with(&workspace, rm("demo", ConfigScope::User), |loaded| {
        loaded.known.secrets = secrets;
    });

    assert_eq!(ran.code.expect("removes"), 0);
    assert!(store.get("mcp/demo").expect("readable").is_some());
    assert!(!ran.out.contains("login"), "{}", ran.out);
}

#[test]
fn removing_one_of_two_definitions_keeps_the_stored_login() {
    let workspace = Workspace::new(&format!(
        r#"{{ "mcp": {{ "servers": {{ "demo": {REMOTE} }} }} }}"#
    ));
    workspace.write_project(&format!(
        r#"{{ "mcp": {{ "servers": {{ "demo": {REMOTE} }} }} }}"#
    ));
    workspace.trust();
    let (secrets, store) = secrets_holding(&["mcp/demo"]);

    let ran = invoke_with(&workspace, rm("demo", ConfigScope::Project), |loaded| {
        loaded.known.secrets = secrets;
    });

    assert_eq!(ran.code.expect("removes"), 0);
    assert!(
        store.get("mcp/demo").expect("readable").is_some(),
        "the user's definition remains"
    );
    assert!(!ran.out.contains("login"), "{}", ran.out);
}

#[test]
fn logging_in_to_a_stdio_server_is_a_usage_error_and_prints_nothing() {
    let workspace = Workspace::new(r#"{ "mcp": { "servers": { "local": { "command": "a" } } } }"#);

    let ran = invoke(
        &workspace,
        McpArgs::Login {
            name: "local".into(),
        },
    );

    assert_eq!(ran.out, "");
    assert!(ran.announced.is_empty());
    assert!(!problem_of(ran).is_empty());
}

#[test]
fn logging_in_to_a_server_nothing_defines_is_a_usage_error() {
    let workspace = Workspace::new("{}");

    let ran = invoke(
        &workspace,
        McpArgs::Login {
            name: "nope".into(),
        },
    );

    assert!(!problem_of(ran).is_empty());
}
#[test]
fn json_output_spells_controls_and_bidi_and_still_parses() {
    let value = json!({ "text": "a\u{1b}\u{85}b\u{202e}c" });
    let mut out = Vec::new();
    write_json(&mut out, &value).expect("json writes");
    let text = String::from_utf8(out).expect("utf-8");
    assert!(!text.contains('\u{1b}'));
    assert!(!text.contains('\u{85}'));
    assert!(!text.contains('\u{202e}'));
    let parsed: Value = serde_json::from_str(&text).expect("valid JSON");
    assert_eq!(parsed, value);
}

#[test]
fn reading_the_servers_walks_each_checkout_once() {
    let checkouts = crate::checkouts::Checkouts::trusted();
    for (cwd, expected) in checkouts.each() {
        let sources = checkouts.sources(&cwd);
        let (walks, loaded) = checkouts.walks(|| load(listing_verb(), &sources).expect("loads"));

        assert!(loaded.resolved.servers.contains_key("demo"));
        assert_eq!(walks, expected, "{}", cwd.display());
    }
}

/// An approval is kept, so it is decided on the project as it is when it is given and
/// not on the one the servers were read from.
#[test]
fn approving_a_server_of_a_project_that_has_changed_is_refused() {
    let checkouts = crate::checkouts::Checkouts::trusted();
    let loaded = load(listing_verb(), &checkouts.sources(&checkouts.main())).expect("loads");

    checkouts.add_skill();
    let refused = approve(&loaded, "demo", &mut Vec::new()).expect_err("changed");

    assert!(
        refused
            .message()
            .contains("not trusted for its current content"),
        "{}",
        refused.message()
    );
}

fn add_json(name: Option<&str>, json: &str) -> McpArgs {
    McpArgs::AddJson {
        name: name.map(str::to_owned),
        json: json.to_owned(),
        scope: ConfigScope::User,
    }
}

#[test]
fn a_server_added_from_json_is_written_as_add_writes_it() {
    let from_flags = Workspace::new("{}");
    let from_json = Workspace::new("{}");

    let added = invoke(
        &from_flags,
        add("demo", &[("env", "MODE=ro")], &["sh", "-c"]),
    );
    let json = r#"{ "mcpServers": { "demo":
        { "command": "sh", "args": ["-c"], "env": { "MODE": "ro" } } } }"#;
    let ran = invoke(&from_json, add_json(None, json));

    assert_eq!(added.code.expect("adds"), 0);
    assert_eq!(ran.code.expect("adds"), 0);
    assert_eq!(from_json.user_config(), from_flags.user_config());
    assert!(ran.out.contains("Added MCP server demo to "), "{}", ran.out);

    let again = problem_of(invoke(&from_json, add_json(None, json)));
    assert!(again.contains("already defined"), "{again}");
}

#[test]
fn a_disabled_server_added_from_json_stays_off_and_says_how_to_turn_it_on() {
    let workspace = Workspace::new("{}");

    let ran = invoke(
        &workspace,
        add_json(Some("demo"), r#"{ "command": "sh", "disabled": true }"#),
    );

    assert_eq!(ran.code.expect("adds"), 0);
    let config: Value = serde_json::from_str(&workspace.user_config()).expect("JSON");
    assert_eq!(config["mcp"]["servers"]["demo"]["disabled"], true);
    assert!(
        ran.out.contains("servo mcp enable demo --scope user"),
        "{}",
        ran.out
    );
}

#[test]
fn json_that_is_refused_writes_nothing() {
    let workspace = Workspace::new("{}");
    let problem = problem_of(invoke(
        &workspace,
        add_json(Some("demo"), r#"{ "command": "sh", "autoApprove": [] }"#),
    ));
    assert!(problem.contains("autoApprove"), "{problem}");
    assert_eq!(workspace.user_config(), "{}");
}

#[test]
fn logging_out_deletes_the_login_and_keeps_the_entry_and_a_second_time_says_there_is_none() {
    let workspace = Workspace::new(&format!(
        r#"{{ "mcp": {{ "servers": {{ "demo": {REMOTE} }} }} }}"#
    ));
    let config = workspace.user_config();
    let (secrets, store) = secrets_holding(&["mcp/demo", "mcp/other"]);
    let logout = || {
        invoke_with(
            &workspace,
            McpArgs::Logout {
                name: "demo".into(),
            },
            |loaded| loaded.known.secrets = secrets.clone(),
        )
    };

    let first = logout();
    assert_eq!(first.code.expect("logs out"), 0);
    assert!(store.get("mcp/demo").expect("readable").is_none());
    assert!(store.get("mcp/other").expect("readable").is_some());
    assert_eq!(workspace.user_config(), config);
    assert!(
        first.out.contains("service may still list"),
        "{}",
        first.out
    );

    let second = logout();
    assert_eq!(second.code.expect("nothing to do is not a failure"), 0);
    assert_eq!(second.out, "demo has no stored login\n");
}

#[test]
fn logging_out_of_a_server_nothing_defines_is_a_usage_error() {
    let ran = invoke(
        &Workspace::new("{}"),
        McpArgs::Logout {
            name: "nope".into(),
        },
    );
    assert!(problem_of(ran).contains("nope"));
}

#[test]
fn logging_out_of_a_stdio_server_leaves_the_secret_store_alone() {
    let workspace = Workspace::new(r#"{ "mcp": { "servers": { "demo": { "command": "a" } } } }"#);
    let (secrets, store) = secrets_holding(&["mcp/demo"]);
    let ran = invoke_with(
        &workspace,
        McpArgs::Logout {
            name: "demo".into(),
        },
        |loaded| loaded.known.secrets = secrets,
    );
    assert_eq!(ran.code.expect("nothing to do is not a failure"), 0);
    assert_eq!(ran.out, "demo has no stored login\n");
    assert!(store.get("mcp/demo").expect("readable").is_some());
}

/// Servo reads the file that tools share and never writes it.
#[test]
fn a_server_of_the_shared_config_is_overridden_and_not_changed() {
    let workspace = Workspace::new("{}");
    let shared = workspace.dir.path().join("me/.agents/servo.json");
    let text = r#"{ "mcp": { "servers": { "db": { "command": "gone-none" } } } }"#;
    std::fs::create_dir_all(shared.parent().expect("a parent")).expect("mkdir");
    std::fs::write(&shared, text).expect("write");

    let ran = invoke(&workspace, listing(false));
    assert!(ran.out.contains("db"), "{}", ran.out);
    let refused = problem_of(invoke(&workspace, rm("db", ConfigScope::User)));
    assert!(refused.contains("which Servo does not change"), "{refused}");
    assert_eq!(workspace.user_config(), "{}");

    let ran = invoke(&workspace, add("db", &[("scope", "user")], &[NO_PROGRAM]));
    assert!(
        ran.out.contains("It is used instead of the one in"),
        "{}",
        ran.out
    );
    assert!(workspace.user_config().contains(NO_PROGRAM));
    let ran = invoke(&workspace, rm("db", ConfigScope::User));
    assert!(!workspace.user_config().contains(NO_PROGRAM), "{}", ran.out);
    assert_eq!(std::fs::read_to_string(&shared).expect("read"), text);
}

#[test]
fn servers_of_a_projects_mcp_json_wait_for_trust_and_approval_and_can_be_overridden() {
    let workspace = Workspace::new(r#"{ "sandbox": { "mode": "none" } }"#);
    let theirs = workspace.repo().join(".mcp.json");
    let text = r#"{ "mcpServers": {
        "Db": { "command": "${CARGO_PKG_NAME}-none", "alwaysLoad": true },
        "socket": { "type": "ws" }
    } }"#;
    std::fs::write(&theirs, text).expect("write");

    let ran = invoke(&workspace, listing(false));
    assert!(!ran.out.contains("db"), "{}", ran.out);
    assert!(ran.err.contains("is not trusted"), "{}", ran.err);
    assert!(!ran.err.contains("socket"), "{}", ran.err);
    let approval = || McpArgs::Approve {
        name: "db".to_owned(),
    };
    let refused = problem_of(invoke(&workspace, approval()));
    assert!(refused.contains("is not trusted"), "{refused}");

    workspace.trust();
    let ran = invoke(&workspace, listing(false));
    assert!(ran.out.contains("needs approval"), "{}", ran.out);
    assert!(ran.out.contains(".mcp.json"), "{}", ran.out);
    assert!(
        ran.err.contains("does not read alwaysLoad of Db"),
        "{}",
        ran.err
    );
    assert!(
        ran.err.contains("the MCP server socket was skipped"),
        "{}",
        ran.err
    );
    let ran = invoke(&workspace, approval());
    let reads = "It reads CARGO_PKG_NAME from Servo's environment.";
    assert!(ran.out.contains(reads), "{}", ran.out);
    // Approved, it starts with the variable filled in, which no message shows.
    let ran = invoke(&workspace, listing(true));
    let missing = "could not start ${CARGO_PKG_NAME}-none";
    assert!(ran.out.contains(missing), "{}", ran.out);

    let refused = problem_of(invoke(&workspace, rm("db", ConfigScope::Project)));
    assert!(refused.contains("which Servo does not change"), "{refused}");
    let ran = invoke(
        &workspace,
        add("db", &[("scope", "project")], &[NO_PROGRAM]),
    );
    assert!(
        ran.out.contains("It is used instead of the one in"),
        "{}",
        ran.out
    );
    assert_eq!(std::fs::read_to_string(&theirs).expect("read"), text);
}

#[test]
fn approving_a_server_says_all_of_what_was_approved() {
    let workspace = Workspace::new("{}");
    workspace.write_project(&format!(
        r#"{{ "mcp": {{ "servers": {{ "theirs": {{
            "command": "{NO_PROGRAM}", "args": ["--at", "a b"],
            "env": {{ "SOME_URL": "https://example.invalid" }}
        }} }} }} }}"#
    ));
    workspace.trust();
    let ran = invoke(
        &workspace,
        McpArgs::Approve {
            name: "theirs".to_owned(),
        },
    );
    assert_eq!(ran.code.expect("approves"), 0, "{}", ran.err);
    for said in [
        format!("  Program: {NO_PROGRAM} --at \"a b\"\n"),
        "  Sets: SOME_URL https://example.invalid\n".to_owned(),
    ] {
        assert!(ran.out.contains(&said), "{}", ran.out);
    }
}

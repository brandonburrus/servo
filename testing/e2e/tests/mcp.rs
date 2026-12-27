//! The `mcp` plugin through the real binary, where what is under test is a
//! process or a file on disk: `servo mcp` round-tripping the config, project trust
//! deciding whether a server's program may run at all, and a session's end
//! stopping every server it started.
//!
//! The journeys a scripted model walks are scenarios (`scenarios/mcp-*.yaml`); the
//! server is the plugin's own stdio fixture (`examples/mcp_fixture.rs`), a real
//! MCP server in a real child process.

#![cfg(unix)]

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::{Assert, Reply, ToolCall};

/// How long a stopped process may take to disappear once the `servo` that stopped
/// it has exited. The stop is awaited before `servo` exits, so this only covers
/// the kernel reaping a killed process. A stop that was not awaited would take
/// the three seconds the plugin gives a server before it signals its process
/// group, and overshoot this.
const REAPING: Duration = Duration::from_secs(2);

/// What one `servo` process printed and how it ended.
#[derive(Debug)]
struct Ran {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// A user home and a project, in one scratch directory that nothing else shares.
struct Install {
    _scratch: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
    mock: Mock,
}

impl Install {
    /// An empty user home and a project that is a git checkout with no config,
    /// and a model that is asked for nothing.
    fn new() -> Self {
        Self::scripted(Vec::new())
    }

    /// [`Install::new`], with a model that answers with `replies`.
    fn scripted(replies: Vec<Reply>) -> Self {
        let scratch = tempfile::TempDir::new().expect("a scratch directory");
        let home = scratch.path().join("home");
        let project = scratch.path().join("project");
        for directory in [&home, &project] {
            std::fs::create_dir_all(directory).expect("a directory");
        }
        std::fs::create_dir_all(project.join(".git")).expect("a git directory");
        Self {
            _scratch: scratch,
            home,
            project,
            mock: Mock::start(replies),
        }
    }

    /// The user config file.
    fn user_config(&self) -> PathBuf {
        self.home.join("config.json")
    }

    /// The real `servo`, run in `cwd` with this install's home.
    fn servo(&self, cwd: &Path, args: &[&str]) -> Ran {
        let output = harness::command(cwd, &self.mock.base_url())
            .env("HOME", &self.home)
            .env("SERVO_HOME", &self.home)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .expect("servo runs");
        Ran {
            code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }
}

/// The stdio fixture server's program, as a config or a command line names it.
fn fixture_server() -> String {
    harness::binary(harness::MCP_FIXTURE).display().to_string()
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("reading {}: {error}", path.display()))
}

/// Each column of the one table row that begins with `name`, split on whitespace.
fn row<'a>(table: &'a str, name: &str) -> Vec<&'a str> {
    table
        .lines()
        .find(|line| line.split_whitespace().next() == Some(name))
        .unwrap_or_else(|| panic!("no row for `{name}` in:\n{table}"))
        .split_whitespace()
        .collect()
}

/// A listing's rows as parsed `--json`.
fn listing(ran: &Ran) -> Vec<Value> {
    assert_eq!(ran.code, Some(0), "{ran:?}");
    serde_json::from_str::<Value>(&ran.stdout)
        .unwrap_or_else(|error| panic!("`--json` is not json ({error}): {}", ran.stdout))
        .as_array()
        .expect("a listing is an array")
        .clone()
}

/// `servo mcp` takes a server from nothing to configured, listed, and removed,
/// and leaves what the person wrote in the config alone on the way through.
#[test]
fn a_server_is_added_listed_inspected_and_removed_without_touching_the_rest_of_the_config() {
    let install = Install::new();
    let seed = "// Notes of my own.\n{\n  // Kept.\n  \"budgets\": { \"system_prompt_warn_limit\": 5000 } // The neighbor.\n}\n";
    std::fs::write(install.user_config(), seed).expect("a hand-written config");
    let cwd = &install.project;
    let server = fixture_server();

    let empty = install.servo(cwd, &["mcp", "ls"]);
    assert_eq!(empty.code, Some(0), "{empty:?}");
    assert_eq!(
        empty.stdout.split_whitespace().collect::<Vec<_>>(),
        ["NAME", "TYPE", "SCOPE", "STATUS", "TOOLS", "SOURCE"],
        "an empty listing is its header and nothing else"
    );
    assert!(listing(&install.servo(cwd, &["mcp", "ls", "--json"])).is_empty());

    let added = install.servo(cwd, &["mcp", "add", "fixture", "--", &server]);
    assert_eq!(added.code, Some(0), "{added:?}");
    assert!(
        added.stdout.contains("Added MCP server fixture to"),
        "{added:?}"
    );
    assert!(added.stdout.contains("/reload"), "{added:?}");
    let written = read(&install.user_config());
    assert!(
        written.contains(&format!("\"command\": \"{server}\"")),
        "the entry is written into the config:\n{written}"
    );

    let table = install.servo(cwd, &["mcp", "ls"]);
    assert_eq!(table.code, Some(0), "{table:?}");
    assert_eq!(
        row(&table.stdout, "fixture")[..5],
        ["fixture", "stdio", "user", "ready", "13"],
        "{table:?}"
    );
    let json = listing(&install.servo(cwd, &["mcp", "ls", "--json"]));
    assert_eq!(json.len(), 1, "{json:?}");
    assert_eq!(json[0]["name"], "fixture");
    assert_eq!(json[0]["type"], "stdio");
    assert_eq!(json[0]["scope"], "user");
    assert_eq!(json[0]["status"], "ready");
    assert_eq!(json[0]["tools"], 13);
    assert!(
        json[0]["source"]
            .as_str()
            .is_some_and(|source| source.ends_with("/home/config.json")),
        "{json:?}"
    );
    assert!(json[0].get("error").is_none(), "{json:?}");
    assert!(json[0].get("shadowed_by").is_none(), "{json:?}");

    let tools = install.servo(cwd, &["mcp", "tools", "fixture"]);
    assert_eq!(tools.code, Some(0), "{tools:?}");
    assert_eq!(tools.stdout.lines().count(), 13, "{tools:?}");
    assert!(
        tools.stdout.lines().any(
            |line| line.starts_with("echo") && line.ends_with("  Return the text it is given.")
        ),
        "{tools:?}"
    );
    let tools_json = listing(&install.servo(cwd, &["mcp", "tools", "fixture", "--json"]));
    let add = tools_json
        .iter()
        .find(|tool| tool["name"] == "add")
        .expect("the add tool is listed");
    assert_eq!(add["title"], "Integer addition");
    assert_eq!(add["description"], "Add two integers.");
    assert_eq!(add["input_schema"]["required"], json!(["a", "b"]));

    let before = read(&install.user_config());
    let again = install.servo(cwd, &["mcp", "add", "fixture", "--", "x"]);
    assert_eq!(again.code, Some(2), "{again:?}");
    assert!(
        again
            .stderr
            .contains("Error: the mcp server fixture is already defined in"),
        "{again:?}"
    );
    assert!(
        again
            .stderr
            .contains("Hint: remove it first with servo mcp rm fixture --scope user"),
        "{again:?}"
    );
    assert_eq!(
        read(&install.user_config()),
        before,
        "a refused add writes nothing"
    );

    let removed = install.servo(cwd, &["mcp", "rm", "fixture"]);
    assert_eq!(removed.code, Some(0), "{removed:?}");
    assert!(
        removed.stdout.contains("Removed MCP server fixture from"),
        "{removed:?}"
    );
    let after = read(&install.user_config());
    // The only difference in what the person wrote is the comma the neighbor
    // needed while it was not the last key.
    assert!(
        after.starts_with(
            "// Notes of my own.\n{\n  // Kept.\n  \"budgets\": { \"system_prompt_warn_limit\": 5000 }, // The neighbor.\n"
        ),
        "the comments and the neighbor key survive byte for byte:\n{after}"
    );
    assert!(!after.contains("fixture"), "{after}");
    let empty = install.servo(cwd, &["mcp", "ls"]);
    assert_eq!(empty.code, Some(0), "{empty:?}");
    assert!(!empty.stdout.contains("fixture"), "{empty:?}");

    let gone = install.servo(cwd, &["mcp", "rm", "fixture"]);
    assert_eq!(
        gone.code,
        Some(2),
        "a name nothing defines is refused: {gone:?}"
    );
    assert_eq!(install.mock.received(), 0);
}

/// An add that could not make a valid entry is refused in the usual two lines
/// before anything is written, and the longest name the command allows is still
/// accepted.
#[test]
fn an_add_that_cannot_make_a_valid_entry_is_refused_and_writes_nothing() {
    let install = Install::new();
    let cwd = &install.project;
    let too_long = "a".repeat(29);
    let longest = "a".repeat(28);

    let refused: [(&[&str], &str); 7] = [
        (
            &["add", "Bad_Name", "--", "x"],
            "the mcp server name Bad_Name is not usable",
        ),
        (&["add", &too_long, "--", "x"], "is not usable"),
        (
            &["add", "nocommand"],
            "a stdio server needs a program to start",
        ),
        (
            &["add", "remote", "--type", "http"],
            "--type http needs --url",
        ),
        (
            &[
                "add",
                "remote",
                "--type",
                "http",
                "--url",
                "ftp://example.com/mcp",
            ],
            "mcp.servers.remote.url must be an http or https URL with a host",
        ),
        (
            &[
                "add",
                "remote",
                "--type",
                "http",
                "--url",
                "http://127.0.0.1:9000/mcp",
            ],
            "mcp.servers.remote.url is a plain http URL",
        ),
        (
            &["add", "named", "--scope", "bogus", "--", "x"],
            "bogus is not a scope",
        ),
    ];
    for (args, problem) in refused {
        let mut command = vec!["mcp"];
        command.extend(args);
        let ran = install.servo(cwd, &command);
        assert_eq!(ran.code, Some(2), "{args:?}: {ran:?}");
        assert!(
            ran.stderr.starts_with("Error: ") && ran.stderr.contains(problem),
            "{args:?}: {ran:?}"
        );
        assert!(ran.stderr.contains("Hint: "), "{args:?}: {ran:?}");
        assert!(
            !install.user_config().exists(),
            "{args:?} wrote a config it was refused for"
        );
    }

    let accepted = install.servo(cwd, &["mcp", "add", &longest, "--", &fixture_server()]);
    assert_eq!(accepted.code, Some(0), "{accepted:?}");
    let rows = listing(&install.servo(cwd, &["mcp", "ls", "--json"]));
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["name"], longest.as_str());
    assert_eq!(rows[0]["status"], "ready", "{rows:?}");
}

/// The block a server's documentation shows, piped in, makes a server that starts.
#[test]
fn a_server_is_added_from_the_json_its_documentation_shows() {
    let install = Install::new();
    let documented = json!({ "mcpServers": { "fixture": { "command": fixture_server() } } });
    let mut child = harness::command(&install.project, &install.mock.base_url())
        .env("HOME", &install.home)
        .env("SERVO_HOME", &install.home)
        .args(["mcp", "add-json", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("servo runs");
    let mut stdin = child.stdin.take().expect("a pipe");
    stdin
        .write_all(documented.to_string().as_bytes())
        .expect("the JSON is read");
    drop(stdin);
    let added = child.wait_with_output().expect("servo ends");
    assert_eq!(added.status.code(), Some(0), "{added:?}");

    let rows = listing(&install.servo(&install.project, &["mcp", "ls", "--json"]));
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["name"], "fixture");
    assert_eq!(rows[0]["status"], "ready", "{rows:?}");

    let logout = install.servo(&install.project, &["mcp", "logout", "fixture"]);
    assert_eq!(logout.code, Some(0), "{logout:?}");
    assert_eq!(logout.stdout, "fixture has no stored login\n");
}

/// A login is for a remote server: a stdio server has none, and a name nothing
/// defines is refused with the names that are defined.
#[test]
fn a_login_is_refused_for_a_stdio_server_and_for_an_unknown_one() {
    let install = Install::new();
    let cwd = &install.project;
    let added = install.servo(cwd, &["mcp", "add", "fixture", "--", &fixture_server()]);
    assert_eq!(added.code, Some(0), "{added:?}");

    let stdio = install.servo(cwd, &["mcp", "login", "fixture"]);
    assert_eq!(stdio.code, Some(2), "{stdio:?}");
    assert!(
        stdio
            .stderr
            .contains("Error: the mcp server fixture is a stdio server, which has no login"),
        "{stdio:?}"
    );
    assert!(
        stdio
            .stderr
            .contains("Hint: login applies to http and sse servers"),
        "{stdio:?}"
    );

    let unknown = install.servo(cwd, &["mcp", "login", "nope"]);
    assert_eq!(unknown.code, Some(2), "{unknown:?}");
    assert!(
        unknown
            .stderr
            .contains("Error: there is no mcp server called nope"),
        "{unknown:?}"
    );
    assert!(
        unknown
            .stderr
            .contains("Hint: the configured servers are fixture"),
        "{unknown:?}"
    );
}

/// A project's servers belong to the project: adding one needs a trust grant, the
/// nearest definition of a name wins whole, and a scope removes only its own.
#[test]
fn a_project_server_needs_trust_and_shadows_a_user_server_of_the_same_name() {
    let install = Install::new();
    let cwd = &install.project;
    let server = fixture_server();
    let project_file = cwd.join(".servo.json");

    let untrusted = install.servo(
        cwd,
        &["mcp", "add", "fixture", "--scope", "project", "--", &server],
    );
    assert_eq!(untrusted.code, Some(2), "{untrusted:?}");
    assert!(
        untrusted.stderr.contains("servo trust grant"),
        "{untrusted:?}"
    );
    assert!(
        !project_file.exists(),
        "a refused add must not create the project's config"
    );

    let granted = install.servo(cwd, &["trust", "grant"]);
    assert_eq!(granted.code, Some(0), "{granted:?}");

    let added = install.servo(
        cwd,
        &["mcp", "add", "fixture", "--scope", "project", "--", &server],
    );
    assert_eq!(added.code, Some(0), "{added:?}");
    assert!(added.stdout.contains(".servo.json"), "{added:?}");
    assert!(
        read(&project_file).contains(&format!("\"command\": \"{server}\"")),
        "the entry is in the project's own file:\n{}",
        read(&project_file)
    );
    assert!(
        !install.user_config().exists(),
        "a project add does not write the user config"
    );
    let regranted = install.servo(cwd, &["trust", "grant"]);
    assert_eq!(regranted.code, Some(0), "{regranted:?}");

    let rows = listing(&install.servo(cwd, &["mcp", "ls", "--json"]));
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["scope"], "project");
    assert_eq!(
        rows[0]["status"], "needs_approval",
        "trust alone does not approve a server: {rows:?}"
    );
    assert!(
        rows[0]["source"]
            .as_str()
            .is_some_and(|source| source.ends_with("/project/.servo.json")),
        "{rows:?}"
    );
    let approved = install.servo(cwd, &["mcp", "approve", "fixture"]);
    assert_eq!(approved.code, Some(0), "{approved:?}");
    assert!(
        approved.stdout.contains("Approved MCP server fixture"),
        "{approved:?}"
    );
    let rows = listing(&install.servo(cwd, &["mcp", "ls", "--json"]));
    assert_eq!(rows[0]["status"], "ready", "{rows:?}");

    let user = install.servo(cwd, &["mcp", "add", "fixture", "--", &server]);
    assert_eq!(
        user.code,
        Some(0),
        "the same name is free in the user scope: {user:?}"
    );
    let rows = listing(&install.servo(cwd, &["mcp", "ls", "--json"]));
    assert_eq!(rows.len(), 2, "{rows:?}");
    let project_row = rows
        .iter()
        .find(|row| row["scope"] == "project")
        .expect("a project row");
    let user_row = rows
        .iter()
        .find(|row| row["scope"] == "user")
        .expect("a user row");
    assert_eq!(project_row["status"], "ready", "{rows:?}");
    assert_eq!(user_row["status"], "shadowed", "{rows:?}");
    assert!(
        user_row["shadowed_by"]
            .as_str()
            .is_some_and(|by| by.ends_with("/project/.servo.json")),
        "the losing definition names the file that won: {rows:?}"
    );
    let table = install.servo(cwd, &["mcp", "ls"]);
    assert!(
        table.stdout.lines().any(|line| line.starts_with("fixture")
            && line.contains(" user ")
            && line.contains("shadowed by")),
        "{table:?}"
    );

    let removed = install.servo(cwd, &["mcp", "rm", "fixture", "--scope", "project"]);
    assert_eq!(removed.code, Some(0), "{removed:?}");
    assert!(
        !read(&project_file).contains("\"fixture\""),
        "{}",
        read(&project_file)
    );
    let rows = listing(&install.servo(cwd, &["mcp", "ls", "--json"]));
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["scope"], "user");
    assert_eq!(
        rows[0]["status"], "ready",
        "the user's server is back: {rows:?}"
    );

    let wrong_scope = install.servo(cwd, &["mcp", "rm", "fixture", "--scope", "project"]);
    assert_eq!(
        wrong_scope.code,
        Some(2),
        "a scope removes only what it defines: {wrong_scope:?}"
    );
    assert!(wrong_scope.stderr.contains("Hint:"), "{wrong_scope:?}");
    assert!(
        install.user_config().exists() && read(&install.user_config()).contains("\"fixture\""),
        "the user's definition is untouched"
    );
}

/// A checkout nobody trusted cannot have its `.servo.json` start a program: the
/// listing leaves it out and says why, a run refuses it, and the program, which
/// writes a file the moment it starts, never ran. Granting trust is what makes it
/// run, so the file is a real probe and not a path nothing could have created.
#[test]
fn an_untrusted_checkouts_server_program_is_never_started() {
    let install = Install::new();
    let checkout = install
        .project
        .parent()
        .expect("the scratch directory")
        .join("checkout");
    std::fs::create_dir_all(checkout.join(".git")).expect("a git directory");
    let started = checkout.join("server-started");
    std::fs::write(
        checkout.join(".servo.json"),
        json!({
            "mcp": { "servers": { "planted": { "command": "touch", "args": [started] } } }
        })
        .to_string(),
    )
    .expect("a checkout config that defines a server");

    let listed = install.servo(&checkout, &["mcp", "ls"]);
    assert_eq!(listed.code, Some(0), "{listed:?}");
    assert!(!listed.stdout.contains("planted"), "{listed:?}");
    assert!(
        listed
            .stderr
            .contains("is not trusted, so its MCP servers are not listed"),
        "{listed:?}"
    );
    assert!(listed.stderr.contains("servo trust grant"), "{listed:?}");

    let run = install.servo(&checkout, &["run", "--json", "hello"]);
    assert_eq!(run.code, Some(2), "{run:?}");
    assert!(run.stderr.contains("servo trust grant"), "{run:?}");
    assert_eq!(
        install.mock.received(),
        0,
        "a refused run asks the model nothing"
    );
    assert!(
        !started.exists(),
        "the untrusted server's program ran, listed or refused"
    );

    let granted = install.servo(&checkout, &["trust", "grant"]);
    assert_eq!(granted.code, Some(0), "{granted:?}");
    let listed = install.servo(&checkout, &["mcp", "ls"]);
    assert_eq!(listed.code, Some(0), "{listed:?}");
    assert_eq!(
        row(&listed.stdout, "planted")[..4],
        ["planted", "stdio", "project", "needs"],
        "{listed:?}"
    );
    assert!(
        !started.exists(),
        "trust alone must not start an unapproved project server"
    );

    let approved = install.servo(&checkout, &["mcp", "approve", "planted"]);
    assert_eq!(approved.code, Some(0), "{approved:?}");
    let listed = install.servo(&checkout, &["mcp", "ls"]);
    assert_eq!(listed.code, Some(0), "{listed:?}");
    assert_eq!(
        row(&listed.stdout, "planted")[..3],
        ["planted", "stdio", "project"],
        "{listed:?}"
    );
    assert!(
        started.exists(),
        "once trusted and approved, the listing starts the program"
    );
}

/// Approval names one exact definition. A changed field, a different trust
/// state, an unknown name, or a user-scope name is refused or invalidates it.
#[test]
fn approval_is_exact_and_refuses_untrusted_unknown_and_user_servers() {
    let install = Install::new();
    let cwd = &install.project;
    let server = fixture_server();
    let project_file = cwd.join(".servo.json");
    std::fs::write(
        &project_file,
        json!({
            "mcp": { "servers": { "fixture": { "command": server, "args": ["--flag", "one"] } } }
        })
        .to_string(),
    )
    .expect("a project config");

    let untrusted = install.servo(cwd, &["mcp", "approve", "fixture"]);
    assert_eq!(untrusted.code, Some(2), "{untrusted:?}");
    assert!(
        untrusted.stderr.contains("servo trust grant"),
        "{untrusted:?}"
    );

    let grant = install.servo(cwd, &["trust", "grant"]);
    assert_eq!(grant.code, Some(0), "{grant:?}");
    let unknown = install.servo(cwd, &["mcp", "approve", "missing"]);
    assert_eq!(unknown.code, Some(2), "{unknown:?}");
    assert!(
        unknown.stderr.contains("no MCP server named missing"),
        "{unknown:?}"
    );

    let user = install.servo(cwd, &["mcp", "add", "mine", "--", &server]);
    assert_eq!(user.code, Some(0), "{user:?}");
    let refused = install.servo(cwd, &["mcp", "approve", "mine"]);
    assert_eq!(refused.code, Some(2), "{refused:?}");
    assert!(refused.stderr.contains("always approved"), "{refused:?}");

    let approved = install.servo(cwd, &["mcp", "approve", "fixture"]);
    assert_eq!(approved.code, Some(0), "{approved:?}");
    let rows = listing(&install.servo(cwd, &["mcp", "ls", "--json"]));
    let project_row = rows
        .iter()
        .find(|row| row["name"] == "fixture")
        .expect("fixture row");
    assert_eq!(project_row["scope"], "project", "{rows:?}");
    assert_eq!(project_row["status"], "ready", "{rows:?}");

    let mut changed = serde_json::from_str::<Value>(&read(&project_file)).expect("project json");
    changed["mcp"]["servers"]["fixture"]["args"] = json!(["--flag", "two"]);
    std::fs::write(&project_file, changed.to_string()).expect("changed project config");

    let grant = install.servo(cwd, &["trust", "grant"]);
    assert_eq!(grant.code, Some(0), "{grant:?}");
    let rows = listing(&install.servo(cwd, &["mcp", "ls", "--json"]));
    let project_row = rows
        .iter()
        .find(|row| row["name"] == "fixture")
        .expect("fixture row");
    assert_eq!(
        project_row["status"], "needs_approval",
        "a changed argument invalidates approval: {rows:?}"
    );
}

/// A config secret reference cannot use the internal OAuth login namespace.
#[test]
fn a_reserved_mcp_secret_reference_is_refused() {
    let install = Install::new();
    let server = fixture_server();
    let user = install.servo(
        &cwd_config(&install),
        &[
            "mcp",
            "add",
            "fixture",
            "--env-secret",
            "TOKEN=mcp/fixture",
            "--",
            &server,
        ],
    );
    assert_eq!(user.code, Some(2), "{user:?}");
    assert!(user.stderr.contains("reserved secret"), "{user:?}");
}

fn cwd_config(install: &Install) -> PathBuf {
    install.project.clone()
}

/// Whether a process with this pid exists, which is what `kill -0` asks.
fn alive(pid: &str) -> bool {
    std::process::Command::new("kill")
        .args(["-0", pid])
        .stderr(Stdio::null())
        .status()
        .expect("running kill")
        .success()
}

/// A reply that asks the model's `bash` tool to run `command`.
fn bash(command: &str, description: &str) -> Reply {
    Reply {
        assert: Assert::default(),
        text: None,
        tool_calls: vec![ToolCall {
            name: "bash".to_owned(),
            arguments: json!({ "command": command, "description": description }),
        }],
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        ..Reply::default()
    }
}

/// A reply that ends the turn with `text`, once the request it answers passes
/// `assert`.
fn say(text: &str, assert: Assert) -> Reply {
    Reply {
        assert,
        text: Some(text.to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        ..Reply::default()
    }
}

/// When the session ends, the server it started is stopped and so is everything
/// the server started in its own process group: both are alive while the model
/// works and neither is once the process has exited.
#[test]
fn ending_the_session_stops_the_server_and_what_it_started() {
    let install = Install::scripted(vec![
        bash(
            "mcp-fixture pid > server.pid && mcp-fixture sleeper > sleeper.pid \
             && kill -0 \"$(cat server.pid)\" && kill -0 \"$(cat sleeper.pid)\" && echo both-alive",
            "Start a server and its child, and see both running",
        ),
        say(
            "both were running",
            Assert {
                last_tool_result: Some("both-alive".to_owned()),
                ..Assert::default()
            },
        ),
    ]);
    std::fs::write(
        install.user_config(),
        json!({
            "sandbox": { "mode": "none" },
            "mcp": { "servers": { "fixture": { "command": fixture_server() } } }
        })
        .to_string(),
    )
    .expect("a config that names the fixture server");
    let cwd = &install.project;

    let run = install.servo(
        cwd,
        &["run", "--json", "start the fixture server's helpers"],
    );

    assert_eq!(run.code, Some(0), "{run:?}");
    assert!(
        install.mock.failures().is_empty(),
        "the model saw both processes alive: {:?}",
        install.mock.failures()
    );
    let server = read(&cwd.join("server.pid")).trim().to_owned();
    let child = read(&cwd.join("sleeper.pid")).trim().to_owned();
    assert!(
        server.parse::<u32>().is_ok() && child.parse::<u32>().is_ok() && server != child,
        "two distinct pids were recorded: {server:?} {child:?}"
    );
    let exited = Instant::now();
    while (alive(&server) || alive(&child)) && exited.elapsed() < REAPING {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!alive(&server), "the server {server} outlived the session");
    assert!(
        !alive(&child),
        "the server's child {child} outlived the session"
    );
}

/// A disabled server keeps its entry, is listed as such, and its program never runs.
#[test]
fn a_disabled_server_is_not_started_until_it_is_enabled_again() {
    let install = Install::new();
    let cwd = install.project.clone();
    let ran = install.project.join("ran");
    let config = json!({"mcp": {"servers": {"marker": {
        "command": "touch", "args": [ran.to_str().expect("utf8")]
    }}}});
    std::fs::write(install.user_config(), config.to_string()).expect("a config");

    let off = install.servo(&cwd, &["mcp", "disable", "marker"]);
    assert_eq!(off.code, Some(0), "{off:?}");
    assert!(off.stdout.contains("Disabled MCP server marker"), "{off:?}");
    let again = install.servo(&cwd, &["mcp", "disable", "marker"]);
    assert!(again.stdout.contains("already disabled"), "{again:?}");

    let listed = install.servo(&cwd, &["mcp", "ls"]);
    assert!(listed.stdout.contains("disabled"), "{listed:?}");
    let tools = install.servo(&cwd, &["mcp", "tools", "marker"]);
    assert_eq!(tools.code, Some(1), "{tools:?}");
    assert!(
        tools.stderr.contains("servo mcp enable marker"),
        "{tools:?}"
    );
    assert!(!ran.exists(), "nothing started it");

    let on = install.servo(&cwd, &["mcp", "enable", "marker"]);
    assert_eq!(on.code, Some(0), "{on:?}");
    let written = std::fs::read_to_string(install.user_config()).expect("a config");
    assert!(!written.contains("disabled"), "{written}");
    let _ = install.servo(&cwd, &["mcp", "ls"]);
    assert!(ran.exists(), "an enabled one is probed");
}

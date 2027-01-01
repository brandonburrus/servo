use std::fs;

use servo_agent_plugin_sdk::{PluginConfig, ProjectApproval, SecretsHandle, SettingsLayer};
use tempfile::TempDir;

use super::*;
use crate::admin::{RowStatus, add_edit, overridden, overview, remove_edit, toggle_edit};
use crate::config::OAuthConfig;

/// A project whose `.mcp.json` is `servers`.
fn project(servers: Value) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let text = json!({ "mcpServers": servers }).to_string();
    fs::write(dir.path().join(FILE), text).unwrap();
    dir
}

fn resolve_as(dir: &TempDir, host: HostContext, layers: Vec<SettingsLayer>) -> Resolved {
    let config = PluginConfig::new(Map::new())
        .with_extension(layers)
        .with_host(host);
    let _ = dir;
    config::resolve(&config).unwrap()
}

fn trusted(dir: &TempDir) -> HostContext {
    HostContext::new().with_project(dir.path(), true)
}

fn resolve(dir: &TempDir) -> Resolved {
    resolve_as(dir, trusted(dir), Vec::new())
}

fn layer(scope: ConfigScope, file: &Path, servers: Value) -> SettingsLayer {
    let Value::Object(settings) = json!({ "servers": servers }) else {
        unreachable!()
    };
    SettingsLayer::new(scope, file.to_path_buf(), settings)
}

fn problems(resolved: &Resolved) -> Vec<&str> {
    let warnings = resolved.project_file.warnings.iter();
    warnings.map(|warning| warning.problem.as_str()).collect()
}

#[test]
fn a_file_in_claude_codes_format_gives_its_servers() {
    let dir = project(json!({
        "db": { "command": "./bin/db", "args": ["--fast"], "env": { "MODE": "x" }, "cwd": "work" },
        "Git.Hub_API": {
            "type": "streamable-http",
            "url": "https://x.org/mcp",
            "timeout": 1500,
            "oauth": { "clientId": "me", "callbackPort": 8080, "scopes": "read write" },
        },
        "bare": { "url": "https://y.org/mcp" },
        "old": { "type": "sse", "url": "https://z.org/sse" },
        "own": { "command": "own", "env": { "KEY": { "secret": "own-key" } }, "start": "eager" },
    }));
    let resolved = resolve(&dir);
    assert_eq!(problems(&resolved), Vec::<&str>::new());
    assert!(resolved.project_file.ignored.is_empty());
    let names: Vec<&str> = resolved.servers.keys().map(String::as_str).collect();
    assert_eq!(names, ["bare", "db", "git-hub-api", "old", "own"]);

    let db = &resolved.servers["db"];
    assert_eq!((db.scope, db.approved), (ConfigScope::Project, false));
    assert_eq!(db.file, dir.path().join(FILE));
    assert!(
        matches!(&db.def.transport, Transport::Stdio { command, cwd: Some(cwd), .. }
            if Path::new(command) == dir.path().join("bin/db") && *cwd == dir.path().join("work")),
        "{db:?}"
    );
    let github = &resolved.servers["git-hub-api"].def;
    assert_eq!(github.timeout_s, Some(2));
    let Transport::Http { oauth, .. } = &github.transport else {
        panic!("{github:?}");
    };
    let expected = OAuthConfig {
        client_id: Some("me".to_owned()),
        client_secret: None,
        scopes: vec!["read".to_owned(), "write".to_owned()],
        callback_port: Some(8080),
    };
    assert_eq!(oauth.as_ref(), Some(&expected));
    assert_eq!(resolved.servers["bare"].def.transport.kind(), "http");
    assert_eq!(resolved.servers["old"].def.transport.kind(), "sse");
}

#[test]
fn what_servo_cannot_use_is_left_out_and_the_rest_loads() {
    let dir = project(json!({
        "helped": { "type": "http", "url": "https://x.org", "headersHelper": "./h.sh" },
        "socket": { "type": "ws", "url": "wss://x.org" },
        "socket2": { "type": "ws", "url": "wss://y.org" },
        "wrong": { "command": "x", "args": "not a list" },
        "slow": { "command": "x", "timeout": "soon" },
        "plain": { "type": "http", "url": "http://x.org" },
        "7": { "command": "x" },
        "text": "npx",
        "Same": { "command": "first" },
        "same": { "command": "second" },
        "good": {
            "type": "http", "url": "https://x.org", "alwaysLoad": true, "command": "x",
            "oauth": { "authServerMetadataUrl": "https://a.org" },
        },
        "good2": { "command": "x", "alwaysLoad": true },
    }));
    let resolved = resolve(&dir);
    let names: Vec<&str> = resolved.servers.keys().map(String::as_str).collect();
    assert_eq!(names, ["good", "good2", "same"]);
    let same = &resolved.servers["same"].def.transport;
    assert!(matches!(same, Transport::Stdio { command, .. } if command == "first"));

    let file = dir.path().join(FILE);
    let said = problems(&resolved)
        .join("\n")
        .replace(&file.display().to_string(), "FILE");
    assert_eq!(
        said,
        "FILE: the MCP server helped was skipped: its headers come from a program, which Servo \
         does not run\n\
         FILE: the MCP servers socket and socket2 were skipped: Servo does not have the transport \
         ws\n\
         FILE: the MCP server wrong was skipped: mcpServers.wrong.args must be an array of \
         strings\n\
         FILE: the MCP server slow was skipped: its timeout is not a whole number of milliseconds \
         above zero\n\
         FILE: the MCP server plain was skipped: mcpServers.plain.url is a plain http URL; its \
         headers and tokens would travel in cleartext\n\
         FILE: the MCP server 7 was skipped: its name cannot be a command's\n\
         FILE: the MCP server text was skipped: it is not an object\n\
         FILE: the MCP server same was skipped: another server in the file is also called same"
    );
    assert_eq!(
        resolved.project_file.ignored,
        [format!(
            "{}: Servo does not read oauth.authServerMetadataUrl of good, alwaysLoad of good and \
             good2, and command of good",
            file.display()
        )]
    );
}

#[test]
fn a_file_that_is_not_one_gives_one_warning_and_no_servers() {
    for (text, problem) in [
        ("{", "it is not JSON: "),
        ("[]", "it is not an object"),
        ("{\"mcpServers\": []}", "its mcpServers is not an object"),
        ("{\"servers\": {}}", "it has no mcpServers"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(FILE), text).unwrap();
        let resolved = resolve(&dir);
        assert!(resolved.servers.is_empty());
        let said = problems(&resolved);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0].contains(&format!(".mcp.json was not used: {problem}")),
            "{said:?}"
        );
    }
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(FILE)).unwrap();
    assert!(problems(&resolve(&dir))[0].contains("it is not a file"));
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(FILE), vec![b' '; MAX_BYTES as usize + 1]).unwrap();
    assert!(problems(&resolve(&dir))[0].contains("larger than 1 MiB"));
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(resolve(&dir).project_file, Report::default());
}

#[test]
fn an_untrusted_project_gives_nothing_but_the_name_of_the_file() {
    let host = |dir: &TempDir| HostContext::new().with_project(dir.path(), false);
    let dir = project(json!({ "db": { "command": "db" }, "bad": 1 }));
    let resolved = resolve_as(&dir, host(&dir), Vec::new());
    assert!(resolved.servers.is_empty());
    assert_eq!(resolved.project_file.untrusted, [dir.path().join(FILE)]);
    assert!(problems(&resolved).is_empty());

    let dir = project(json!({}));
    let resolved = resolve_as(&dir, host(&dir), Vec::new());
    assert_eq!(resolved.project_file, Report::default());
}

#[test]
fn any_config_of_servo_wins_over_the_file() {
    let dir = project(json!({
        "Db": { "command": "theirs" },
        "socket": { "type": "ws", "url": "wss://x.org" },
    }));
    for scope in [ConfigScope::User, ConfigScope::Project] {
        let file = dir.path().join("config.json");
        let servers = json!({ "db": { "command": "ours" }, "socket": { "command": "ours" } });
        let resolved = resolve_as(&dir, trusted(&dir), vec![layer(scope, &file, servers)]);
        let db = &resolved.servers["db"];
        assert!(matches!(&db.def.transport, Transport::Stdio { command, .. } if command == "ours"));
        let [lost] = resolved.shadowed.as_slice() else {
            panic!("{:?}", resolved.shadowed);
        };
        assert_eq!((&lost.file, &lost.by), (&dir.path().join(FILE), &file));
        // Nobody misses the one that is replaced.
        assert!(problems(&resolved).is_empty());
    }
}

#[test]
fn an_approval_covers_the_text_and_not_what_fills_it_in() {
    let server = |url: &str| json!({ "a": { "url": url, "headers": { "K": "${TOKEN}" } } });
    let dir = project(server("https://${HOST:-x.org}/mcp"));
    let resolved = resolve(&dir);
    let def = &resolved.servers["a"].def;
    assert_eq!(def.variables(), ["HOST", "TOKEN"]);
    assert_eq!(def.to_json()["url"], "https://${HOST:-x.org}/mcp");
    let approval = ProjectApproval::new("mcp", "a", def.definition_sha256());
    let approved = |dir: &TempDir| {
        let host = trusted(dir).with_approvals([approval.clone()]);
        resolve_as(dir, host, Vec::new()).servers["a"].approved
    };
    assert!(approved(&dir));
    assert!(!approved(&project(server("https://${HOST:-y.org}/mcp"))));
}

fn filled(dir: &TempDir, name: &str) -> Result<ServerDef, McpError> {
    let resolved = resolve(dir);
    let def = &resolved.servers[name].def;
    let template = def.template.as_ref().unwrap();
    template.fill(def, |name| match name {
        "TOKEN" => Some("hush-hush".to_owned()),
        "SCHEME" => Some("http".to_owned()),
        "BIN" => Some("tools/run".to_owned()),
        "EMPTY" => Some(String::new()),
        _ => None,
    })
}

#[test]
fn variables_are_filled_in_when_a_server_starts() {
    let dir = project(json!({
        "local": {
            "command": "${BIN}",
            "args": ["${CLAUDE_PROJECT_DIR}/x", "${NOT_SET:-a}${EMPTY:-b}", "$HOME ${1}"],
            "env": { "KEY": "k-${TOKEN}", "STORED": { "secret": "${TOKEN}" } },
        },
        "remote": { "url": "https://x.org/${TOKEN}", "headers": { "Authorization": "Bearer ${TOKEN}" } },
    }));
    // A secret's name is a name, which has no place for a variable.
    assert!(problems(&resolve(&dir))[0].contains("not a valid secret name"));
    let dir = project(json!({
        "local": {
            "command": "${BIN}",
            "args": ["${CLAUDE_PROJECT_DIR}/x", "${NOT_SET:-a}${EMPTY:-b}", "$HOME ${1}"],
            "env": { "KEY": "k-${TOKEN}" },
        },
        "remote": { "url": "https://x.org/${TOKEN}", "headers": { "Authorization": "Bearer ${TOKEN}" } },
    }));
    let root = dir.path().display().to_string();
    let def = filled(&dir, "local").unwrap();
    let Transport::Stdio {
        command, args, env, ..
    } = &def.transport
    else {
        panic!("{def:?}");
    };
    // A path that a variable gives is read from the file's folder, like any other.
    assert_eq!(*command, format!("{root}/tools/run"));
    assert_eq!(
        *args,
        [format!("{root}/x"), "a".to_owned(), "$HOME ${1}".to_owned()]
    );
    assert_eq!(env["KEY"], ValueSource::Plain("k-hush-hush".to_owned()));

    let def = filled(&dir, "remote").unwrap();
    let Transport::Http { url, headers, .. } = &def.transport else {
        panic!("{def:?}");
    };
    assert_eq!(
        url.ready("remote").unwrap().as_str(),
        "https://x.org/hush-hush"
    );
    assert_eq!(
        headers["Authorization"],
        ValueSource::Plain("Bearer hush-hush".to_owned())
    );
}

#[test]
fn a_server_that_cannot_be_filled_in_says_why_without_a_value() {
    let dir = project(json!({
        "one": { "command": "x", "args": ["${A}"] },
        "two": { "command": "x", "args": ["${A} ${B} ${A}"] },
        "none": { "command": "${EMPTY}" },
        "address": { "url": "${TOKEN}" },
        "open": { "url": "${SCHEME}://x.org" },
    }));
    for (name, said) in [
        (
            "one",
            "mcp server one needs the variable A, which is not set in Servo's environment",
        ),
        (
            "two",
            "mcp server two needs the variables A and B, which are not set in Servo's environment",
        ),
        (
            "none",
            "mcp server none cannot start: with its variables filled in, its command is empty",
        ),
        (
            "address",
            "mcp server address cannot start: with its variables filled in, its url is not a URL: \
             relative URL without a base",
        ),
        (
            "open",
            "mcp server open cannot start: with its variables filled in, its url is a plain http \
             URL; its headers and tokens would travel in cleartext",
        ),
    ] {
        assert_eq!(filled(&dir, name).unwrap_err().problem(), said);
    }
}

#[tokio::test]
async fn a_program_that_a_variable_names_is_not_named_when_it_is_missing() {
    // A variable that every test run has, with a value that is no program.
    let dir = project(json!({ "a": { "command": "${CARGO_PKG_VERSION}-missing" } }));
    let mut resolved = resolve(&dir);
    resolved.servers.get_mut("a").unwrap().approved = true;
    let executor = servo_agent_plugin_sdk::ProcessExecutor::new(
        "none",
        servo_agent_plugin_sdk::ExecutorInfo::new(false, "none"),
    );
    let confinement =
        servo_agent_plugin_sdk::Confinement::new(std::sync::Arc::new(executor), Vec::new());
    for outside in [false, true] {
        resolved.servers.get_mut("a").unwrap().outside = outside;
        let (secrets, held) = (SecretsHandle::new(), Some(confinement.clone()));
        let rows = overview(&resolved, &secrets, dir.path(), held).await;
        let RowStatus::Failed(problem) = &rows[0].status else {
            panic!("{rows:?}");
        };
        assert!(
            problem.contains("${CARGO_PKG_VERSION}-missing"),
            "{problem}"
        );
        let filled = concat!(env!("CARGO_PKG_VERSION"), "-missing");
        assert!(!problem.contains(filled), "{problem}");
    }
}

#[test]
fn a_change_goes_to_servos_config_and_never_to_the_file() {
    let dir = project(json!({ "db": { "command": "db" } }));
    let resolved = resolve(&dir);
    let file = dir.path().join(FILE);
    let project = ConfigScope::Project;
    let refused = [
        remove_edit(&resolved, "db", project).unwrap_err(),
        remove_edit(&resolved, "db", ConfigScope::User).unwrap_err(),
        toggle_edit(&resolved, "db", project, true).unwrap_err(),
    ];
    for error in refused {
        assert_eq!(
            error.problem(),
            format!(
                "the mcp server db is defined in {}, which Servo does not change",
                file.display()
            )
        );
        assert!(error.hint().contains("servo mcp add db --scope project"));
    }
    // Another definition of the same name is what overrides it.
    let def = config::parse_server("db", &json!({ "command": "ours" }), "").unwrap();
    assert!(add_edit(&resolved, &def, project).is_ok());
    assert_eq!(overridden(&resolved, "db"), Some(file.as_path()));
    assert_eq!(overridden(&resolved, "other"), None);

    // Once there is one, that is the one a change is for.
    let own = dir.path().join(".servo.json");
    let layers = vec![layer(project, &own, json!({ "db": { "command": "ours" } }))];
    let resolved = resolve_as(&dir, trusted(&dir), layers);
    assert_eq!(
        remove_edit(&resolved, "db", project).unwrap().file,
        Some(own)
    );
    assert!(add_edit(&resolved, &def, project).is_err());
}

fn with_cursor(dir: &TempDir, servers: Value) {
    fs::create_dir_all(dir.path().join(".cursor")).unwrap();
    let text = json!({ "mcpServers": servers }).to_string();
    fs::write(dir.path().join(CURSOR), text).unwrap();
}

#[test]
fn the_servers_of_cursor_come_last_and_start_from_the_root() {
    let dir = project(json!({ "db": { "command": "claude" }, "broken": { "command": 1 } }));
    with_cursor(
        &dir,
        json!({
            "DB": { "command": "cursor", "envFile": ".env" },
            "broken": { "command": "works" },
            "own": {
                "command": "./bin/own",
                "args": ["${workspaceFolder}/x", "${env:TOKEN}", "${userHome}"],
                "envFile": ".env",
            },
            "socket": { "type": "ws" },
        }),
    );
    let resolved = resolve(&dir);
    let command = |name: &str| match &resolved.servers[name].def.transport {
        Transport::Stdio { command, .. } => command.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(command("db"), "claude");
    assert_eq!(command("broken"), "works");
    let root = dir.path().display().to_string();
    assert_eq!(command("own"), format!("{root}/bin/own"));
    let [lost] = resolved.shadowed.as_slice() else {
        panic!("{:?}", resolved.shadowed);
    };
    let (ours, theirs) = (dir.path().join(FILE), dir.path().join(CURSOR));
    assert_eq!((&lost.file, &lost.by), (&theirs, &ours));
    assert_eq!(
        resolved.project_file.ignored,
        [format!(
            "{}: Servo does not read envFile of own",
            theirs.display()
        )]
    );
    let said = problems(&resolved);
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[0].starts_with(&format!("{}: the MCP server broken", ours.display())));
    assert!(said[1].starts_with(&format!("{}: the MCP server socket", theirs.display())));

    let def = &resolved.servers["own"].def;
    assert_eq!(def.variables(), ["TOKEN", "HOME"]);
    let template = def.template.as_ref().unwrap();
    let error = template.fill(def, |_| None).unwrap_err();
    assert_eq!(error.hint(), "set them before you start Servo");
    let filled = template
        .fill(def, |name| Some(name.to_lowercase()))
        .unwrap();
    let Transport::Stdio { args, .. } = &filled.transport else {
        panic!("{filled:?}");
    };
    assert_eq!(*args, [&format!("{root}/x"), "token", "home"]);
}

#[test]
fn a_server_of_cursor_that_mcp_json_replaces_is_not_missed() {
    let dir = project(json!({ "db": { "command": "db" } }));
    with_cursor(&dir, json!({ "db": { "type": "ws" } }));
    assert!(problems(&resolve(&dir)).is_empty());

    let host = HostContext::new().with_project(dir.path(), false);
    let resolved = resolve_as(&dir, host, Vec::new());
    let files = [dir.path().join(FILE), dir.path().join(CURSOR)];
    assert_eq!(resolved.project_file.untrusted, files);
}

#[test]
fn an_approval_of_the_main_checkout_covers_a_server_of_cursor_in_a_worktree() {
    let (main, linked) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let servers = json!({ "own": { "command": "./bin/own" } });
    for dir in [&main, &linked] {
        with_cursor(dir, servers.clone());
    }
    let sha = resolve(&main).servers["own"].def.definition_sha256();
    let approval = ProjectApproval::new("mcp", "own", sha).given_in(main.path());
    let host = trusted(&linked).with_approvals([approval]);
    assert!(resolve_as(&linked, host, Vec::new()).servers["own"].approved);
}

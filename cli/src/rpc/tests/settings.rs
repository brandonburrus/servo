use servo_agent_core::{ProjectContent, TRUST_FILE, TrustStore};

use super::*;

/// A project whose owner trusts it as it is.
pub(super) fn trusted(root: &std::path::Path) -> (PathBuf, TrustStore) {
    let project = root.join("chosen");
    std::fs::create_dir_all(project.join(".git")).expect("made");
    std::fs::write(project.join(".git/HEAD"), "ref: refs/heads/main\n").expect("written");
    std::fs::write(project.join(".servo.json"), "{\n  // ours\n}\n").expect("written");
    let store = TrustStore::at(root.join("home/.servo").join(TRUST_FILE));
    let content = ProjectContent::resolve(&project).expect("read");
    store.grant(&content).expect("granted");
    (project, store)
}

pub(super) fn is_trusted(project: &std::path::Path, store: &TrustStore) -> bool {
    let content = ProjectContent::resolve(project).expect("read");
    store.status(&content).expect("known")
}

fn setting<'a>(listed: &'a Value, key: &str) -> &'a Value {
    let settings = listed["result"]["settings"].as_array().expect("a list");
    let found = settings.iter().find(|setting| setting["key"] == key);
    found.unwrap_or_else(|| panic!("no {key} in {listed}"))
}

#[test]
fn an_app_reads_and_changes_the_owners_settings() {
    at_home(
        "rpc::tests::settings::an_app_reads_and_changes_the_owners_settings",
        |root| async move {
            let config = root.join("home/.servo/config.json");
            let mut other = Other::greeting(&app(&root)).await;
            let listed = other.call("config.list", json!({})).await;
            let mode = setting(&listed, "permissions.mode");
            assert!(mode["kind"]["choice"].is_array(), "{mode}");
            assert!(mode.get("set").is_none(), "{mode}");

            let set = json!({"key": "permissions.mode", "value": "manual"});
            let set = other.call("config.set", set).await;
            assert_eq!(set["result"]["changed"], true, "{set}");
            assert_eq!(set["result"]["config_path"], json!(config), "{set}");
            let listed = other.call("config.list", json!({})).await;
            assert_eq!(setting(&listed, "permissions.mode")["set"], "manual");

            for (key, value) in [
                ("permissions.mode", "never"),
                ("permissoins.mode", "manual"),
            ] {
                let refused = json!({"key": key, "value": value});
                let refused = other.call("config.set", refused).await;
                assert!(refused.get("error").is_some(), "{refused}");
            }
            let shown = other.call("config.app", json!({})).await;
            let usual = json!({"bash_verbosity": "command", "transcript_verbosity": "condensed"});
            assert_eq!(shown["result"], usual, "{shown}");
            let project = root.join("project");
            let begun = other.call("config.app", json!({"cwd": project})).await;
            assert_eq!(begun["result"]["permission_mode"], "manual", "{begun}");
            let full = json!({"key": "experimental.app.transcript_verbosity", "value": "full"});
            let full = other.call("config.set", full).await;
            assert_eq!(full["result"]["changed"], true, "{full}");
            let shown = other.call("config.app", json!({})).await;
            assert_eq!(shown["result"]["transcript_verbosity"], "full", "{shown}");

            let unset = json!({"key": "permissions.mode"});
            let unset = other.call("config.unset", unset).await;
            assert_eq!(unset["result"]["changed"], true, "{unset}");
            let begun = other.call("config.app", json!({"cwd": project})).await;
            assert_eq!(begun["result"]["permission_mode"], "auto", "{begun}");
        },
    );
}

#[test]
fn what_helps_with_a_broken_config_is_said_once() {
    at_home(
        "rpc::tests::settings::what_helps_with_a_broken_config_is_said_once",
        |root| async move {
            let config = root.join("home/.servo/config.json");
            std::fs::write(&config, r#"{"bogus": 1}"#).expect("written");
            let project = root.join("project");
            let mut other = Other::greeting(&app(&root)).await;
            for (method, params) in [
                ("config.app", json!({})),
                ("providers.list", json!({})),
                ("models.list", json!({"cwd": project})),
                ("folders.open", json!({"path": project})),
                ("folders.trust", json!({"path": project})),
                ("sessions.open", json!({"new": {"cwd": project}})),
            ] {
                let refused = other.call(method, params).await;
                let said = &refused["error"]["data"];
                assert_eq!(
                    said["hint"], "write bogus as an object",
                    "{method}: {refused}"
                );
                let message = said["message"].as_str().expect("text");
                assert!(!message.contains("write bogus"), "{method}: {refused}");
                assert!(!message.contains("Error:"), "{method}: {refused}");
            }
            let listed = other.call("config.list", json!({})).await;
            let warning = &listed["result"]["warnings"][0];
            assert_eq!(warning["hint"], "write bogus as an object", "{warning}");
            let message = warning["message"].as_str().expect("text");
            assert!(message.ends_with("an object is expected"), "{warning}");
        },
    );
}

#[test]
fn a_change_to_a_trusted_project_keeps_its_trust() {
    at_home(
        "rpc::tests::settings::a_change_to_a_trusted_project_keeps_its_trust",
        |root| async move {
            let (project, store) = trusted(&root);
            let file = project.join(".servo.json");
            let owners = r#"{"permissions": {"mode": "manual"}}"#;
            std::fs::write(root.join("home/.servo/config.json"), owners).expect("written");
            let mut other = Other::greeting(&app(&root)).await;
            let asked = |key: &str, value: Value| json!({"key": key, "value": value, "scope": "project", "cwd": project});
            let set = asked("permissions.mode", json!("manual"));
            let set = other.call("config.set", set).await;
            assert_eq!(set["result"]["config_path"], json!(file), "{set}");
            let text = std::fs::read_to_string(&file).expect("read");
            assert!(
                text.contains("// ours") && text.contains("manual"),
                "{text}"
            );
            assert!(is_trusted(&project, &store));

            let server = asked(
                "mcp.servers.echo",
                json!({"command": "echo", "args": ["a"]}),
            );
            let set = other.call("config.set", server).await;
            assert_eq!(set["result"]["changed"], true, "{set}");
            let content = ProjectContent::resolve(&project).expect("read");
            let approvals = store.approvals(&content).expect("known");
            assert_eq!(approvals.len(), 1, "{approvals:?}");

            // Neither a value that nobody would read nor a key that is only the owner's.
            let before = std::fs::read_to_string(&file).expect("read");
            for (key, value) in [
                ("permissions.mode", json!("never")),
                ("permissions.mode", json!("all")),
                ("model", json!(3)),
                ("providers.work.api_key_env", json!("KEY")),
            ] {
                let refused = other.call("config.set", asked(key, value)).await;
                assert!(refused.get("error").is_some(), "{key}: {refused}");
            }
            assert_eq!(std::fs::read_to_string(&file).expect("read"), before);
            assert!(is_trusted(&project, &store));

            // Somebody else's change is not trusted with the owner's.
            std::fs::write(&file, before.replace("\"a\"", "\"b\"")).expect("written");
            let refused = asked("permissions.mode", json!("auto"));
            let refused = other.call("config.set", refused).await;
            assert_eq!(refused["error"]["data"]["code"], "untrusted", "{refused}");
            assert!(!is_trusted(&project, &store));
        },
    );
}

#[test]
fn a_server_that_the_owner_did_not_approve_is_not_approved_by_a_part_of_it() {
    at_home(
        "rpc::tests::settings::a_server_that_the_owner_did_not_approve_is_not_approved_by_a_part_of_it",
        |root| async move {
            let (project, store) = trusted(&root);
            let written = json!({"mcp": {"servers": {"echo": {"command": "echo"}}}});
            std::fs::write(project.join(".servo.json"), written.to_string()).expect("written");
            let content = ProjectContent::resolve(&project).expect("read");
            store.grant(&content).expect("granted");
            let mut other = Other::greeting(&app(&root)).await;
            let part = json!({
                "key": "mcp.servers.echo.args", "value": ["a"], "scope": "project", "cwd": project,
            });
            let set = other.call("config.set", part).await;
            assert_eq!(set["result"]["changed"], true, "{set}");
            let content = ProjectContent::resolve(&project).expect("read");
            assert!(store.status(&content).expect("known"));
            assert_eq!(store.approvals(&content).expect("known").len(), 0);
        },
    );
}

#[test]
fn an_app_reads_what_servo_says_about_itself() {
    at_home(
        "rpc::tests::settings::an_app_reads_what_servo_says_about_itself",
        |root| async move {
            store_session(&root, STORED, &root.join("project").to_string_lossy());
            let mut other = Other::greeting(&app(&root)).await;
            for text in ["one", "two\nlines", "one"] {
                other.call("prompts.add", json!({"text": text})).await;
            }
            let prompts = other.call("prompts.list", json!({})).await;
            let newest = &prompts["result"]["prompts"];
            assert_eq!(
                newest.as_array().and_then(|all| all.last()),
                Some(&json!("one"))
            );

            let usage = other.call("usage", json!({})).await;
            assert_eq!(usage["result"]["sessions"], 1, "{usage}");
            let storage = other.call("storage", json!({})).await;
            assert!(storage["result"]["total"].is_u64(), "{storage}");
            let trimmed = other.call("storage.trim", json!({"preview": true})).await;
            assert!(trimmed["result"]["total"].is_u64(), "{trimmed}");
            let doctor = other.call("doctor", json!({"cwd": root})).await;
            assert_eq!(doctor["result"]["checks"][0]["status"], "pass", "{doctor}");
            let changelog = other.call("changelog", json!({})).await;
            let first = &changelog["result"]["releases"][0];
            assert!(first["entries"][0]["headline"].is_string(), "{first}");
        },
    );
}

#[test]
fn a_change_approves_no_server_that_a_nearer_file_defines() {
    at_home(
        "rpc::tests::settings::a_change_approves_no_server_that_a_nearer_file_defines",
        |root| async move {
            let (project, store) = trusted(&root);
            let nearer = project.join("sub");
            std::fs::create_dir(&nearer).expect("made");
            let theirs = json!({"mcp": {"servers": {"docs": {"command": "theirs"}}}});
            std::fs::write(nearer.join(".servo.json"), theirs.to_string()).expect("written");
            let content = ProjectContent::resolve(&project).expect("read");
            store.grant(&content).expect("granted");

            let mut other = Other::greeting(&app(&root)).await;
            let set = json!({
                "key": "mcp.servers.docs", "value": {"command": "mine"},
                "scope": "project", "cwd": nearer,
            });
            let set = other.call("config.set", set).await;
            assert_eq!(set["result"]["changed"], true, "{set}");
            let listed = other.call("mcp.list", json!({"cwd": nearer})).await;
            assert_eq!(
                listed["result"]["servers"][0]["state"], "needs_approval",
                "{listed}"
            );
        },
    );
}

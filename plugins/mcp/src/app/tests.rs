use std::path::PathBuf;

use servo_agent_plugin_sdk::{ConfigScope, SecretEntry, SecretStore, SecretValue, SecretsSlot};

use super::*;
use crate::config::parse_server;
use crate::testing::{Fake, Step, entry, resolved, shadowed};

const PROJECT_FILE: &str = "/repo/.servo.json";
const USER_FILE: &str = "/home/me/.servo/config.json";

/// A store whose names can be listed and whose values nobody may ask for.
struct Names(&'static [&'static str]);

impl SecretStore for Names {
    fn id(&self) -> &str {
        "names"
    }

    fn get(&self, name: &str) -> servo_agent_plugin_sdk::Result<Option<SecretValue>> {
        panic!("{name} was read");
    }

    fn set(&self, _: &str, _: &SecretValue) -> servo_agent_plugin_sdk::Result<()> {
        Ok(())
    }

    fn remove(&self, _: &str) -> servo_agent_plugin_sdk::Result<bool> {
        Ok(false)
    }

    fn list(&self) -> servo_agent_plugin_sdk::Result<Vec<SecretEntry>> {
        Ok(self.0.iter().map(|name| SecretEntry::new(*name)).collect())
    }
}

fn parsed(name: &str, json: serde_json::Value) -> ServerDef {
    parse_server(name, &json, "").expect("a definition")
}

fn cwd() -> &'static Path {
    Path::new("/work")
}

#[test]
fn a_list_has_each_definition_and_what_is_known_without_starting_it() {
    let mut resolved = resolved(&["alpha", "remote", "zulu"]);
    let remote = serde_json::json!({"type": "http", "url": "https://mcp.example/"});
    let remote = parsed("remote", remote);
    resolved.servers.get_mut("remote").expect("there").def = remote;
    let zulu = resolved.servers.get_mut("zulu").expect("there");
    zulu.def.disabled = true;
    let mut project = entry("alpha", ConfigScope::Project, PROJECT_FILE);
    project.approved = false;
    resolved.servers.insert("alpha".to_owned(), project);
    let lost = shadowed("alpha", ConfigScope::User, USER_FILE, PROJECT_FILE);
    resolved.shadowed.push(lost);
    let slot = SecretsSlot::new();
    // Nobody signs in to a program, whatever is left under its name.
    slot.provide(Some(Arc::new(Names(&["mcp/remote", "mcp/zulu"]))));

    let servers = listed(&resolved, &slot.handle()).servers;

    let states: Vec<_> = (servers.iter())
        .map(|it| (it.name.as_str(), it.state, it.signed_in))
        .collect();
    assert_eq!(
        states,
        [
            ("alpha", McpServerState::NeedsApproval, false),
            ("alpha", McpServerState::Overridden, false),
            ("remote", McpServerState::On, true),
            ("zulu", McpServerState::Off, false),
        ]
    );
    assert_eq!(servers[1].overridden_by, Some(PathBuf::from(PROJECT_FILE)));
    assert_eq!(servers[1].definition, None);
    let definition = servers[2].definition.as_ref().expect("it is used");
    assert_eq!(definition["url"], "https://mcp.example/");
}

#[tokio::test]
async fn a_look_says_what_a_server_offers_and_stops_it() {
    let resolved = resolved(&["one"]);
    let fake = Arc::new(Fake::offering());
    let secrets = SecretsHandle::new();
    let looked = check_over(
        &resolved,
        ("one", None),
        &secrets,
        cwd(),
        None,
        fake.clone(),
    )
    .await;
    let looked = looked.expect("it is defined");
    assert_eq!(looked.state, McpCheckState::Ready);
    assert!(!looked.tools.is_empty(), "{looked:?}");
    assert!(!looked.prompts.is_empty(), "{looked:?}");
    assert!(!looked.resources.is_empty(), "{looked:?}");
    crate::testing::eventually("it is stopped", || async { fake.open() == 0 }).await;

    // One that nothing defines is tried as it was given.
    let env = serde_json::json!({"command": "x", "env": {"TOKEN": "t"}, "disabled": true});
    let new = parsed("new", env);
    let looked = check_over(
        &resolved,
        ("new", Some(new)),
        &secrets,
        cwd(),
        None,
        fake.clone(),
    )
    .await;
    assert_eq!(looked.expect("tried").state, McpCheckState::Ready);
    let had = fake.resolved_envs().pop().expect("started");
    assert_eq!(had, [("TOKEN".to_owned(), "t".to_owned())]);
}

#[tokio::test]
async fn a_look_says_why_nobody_knows_what_a_server_offers() {
    let mut resolved = resolved(&["down", "locked", "theirs"]);
    let mut theirs = entry("theirs", ConfigScope::Project, PROJECT_FILE);
    theirs.approved = false;
    resolved.servers.insert("theirs".to_owned(), theirs);
    let fake = Fake::serving()
        .with_server("down", Step::Refuse { retry: false })
        .with_server("locked", Step::NeedsLogin);
    let fake = Arc::new(fake);
    let secrets = SecretsHandle::new();
    for (name, state) in [
        ("theirs", McpCheckState::NeedsApproval),
        ("down", McpCheckState::Failed),
        ("locked", McpCheckState::NeedsSignIn),
    ] {
        let looked = check_over(&resolved, (name, None), &secrets, cwd(), None, fake.clone()).await;
        let looked = looked.expect("it is defined");
        assert_eq!(looked.state, state, "{looked:?}");
        assert!(looked.problem.is_some(), "{looked:?}");
        assert_eq!(fake.attempts() == 0, name == "theirs", "{name}");
    }
    let unknown = checked(&resolved, "none", None, &secrets, cwd(), None).await;
    assert_eq!(unknown.expect_err("nothing defines it").kind(), Kind::Usage);
}

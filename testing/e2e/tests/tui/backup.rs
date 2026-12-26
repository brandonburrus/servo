//! A backup model at a real terminal: what the owner sees and is asked.

use serde_json::json;
use servo_agent_e2e::common::agents::says;

use super::*;

fn limited() -> Reply {
    Reply {
        status: Some(429),
        retry_after_s: Some(86_400),
        ..Reply::default()
    }
}

fn home(spare: &Mock, switch: &str) -> tempfile::TempDir {
    let home = tempfile::TempDir::new().expect("a scratch directory");
    let config = json!({
        "model": {"backup": ["spare/steady"], "backup_switch": switch},
        "session": {"auto_title": false},
        "providers": {"spare": {
            "base_url": spare.base_url(),
            "api_key_env": harness::API_KEY,
        }},
    });
    std::fs::create_dir_all(home.path().join(".servo")).expect("a folder");
    std::fs::write(home.path().join(".servo/config.json"), config.to_string()).expect("the config");
    home
}

/// The owner is asked, the switch is told, and the row says that a backup answers until
/// they choose a model themselves.
#[test]
fn the_owner_chooses_to_switch_and_sees_that_a_backup_answers() {
    let main = Mock::start(vec![limited()]);
    let spare = Mock::start(vec![says("carried on")]);
    let home = home(&spare, "ask");
    let mut surface = Surface::start(home.path(), &main);
    surface.wait_until_ready();

    surface.type_at("do it\r");
    surface.wait_for("Go on with a backup model?");
    surface.wait_for("Keep trying mock/scenario");
    surface.take_the_row("mock/scenario is not answering, using spare/steady");
    surface.wait_for("carried on");
    surface.wait_for_row("Backup", &["spare/steady"]);

    surface.type_at("/model spare/steady\r");
    surface.wait_until_gone("Backup");
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
    assert!(spare.failures().is_empty(), "{:?}", spare.failures());
}

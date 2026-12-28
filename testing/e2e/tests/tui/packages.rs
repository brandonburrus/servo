//! Agent Plugins on `/plugin` at a real terminal.

use servo_agent_e2e::common::agents::says;

use super::*;

const DOWN: &str = "\u{1b}[B";
const ESC: &str = "\u{1b}";

/// A home with a folder beside it that is a plugin with the command `/demo:migrate`.
fn home() -> tempfile::TempDir {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let write = |path: &str, text: &str| {
        let path = scratch.path().join(path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
        std::fs::write(path, text).expect("a file");
    };
    write(
        "demo/.claude-plugin/plugin.json",
        r#"{"name":"demo","version":"1.0.0","description":"A demonstration.",
            "author":{"name":"Dana Reyes"}}"#,
    );
    write(
        "demo/commands/migrate.md",
        "---\ndescription: Writes a migration.\n---\n\nMigrate $1 now.\n",
    );
    scratch
}

/// The answer to what `/demo:migrate orders` sends.
fn migrated() -> Reply {
    Reply {
        assert: Assert {
            body: Some("Migrate orders now".to_owned()),
            ..Assert::default()
        },
        ..says("the migration is written")
    }
}

/// A person installs a plugin while the session is open, runs its command, and removes it.
/// Nothing is there before they said yes, and the session needs no restart.
#[test]
fn a_plugin_is_installed_used_and_removed_in_one_session() {
    let scratch = home();
    let source = scratch.path().join("demo").display().to_string();
    let record = scratch.path().join(".servo/packages/packages.json");
    let mock = Mock::start(vec![migrated()]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("/plugin\r");
    surface.wait_for("Built in");
    surface.type_at("a");
    surface.wait_for("Add an Agent Plugin");
    surface.type_at(&source);
    surface.type_at("\r");
    surface.wait_for("What you get");
    surface.wait_for("Dana Reyes");
    surface.wait_for("/demo:migrate");
    assert!(!record.exists(), "it is only shown");
    surface.type_at("i");
    surface.wait_for("Installed demo");
    surface.wait_for("Agent Plugins");
    assert!(record.exists());
    surface.press_until_gone(ESC, "Built in");
    surface.wait_for(SETTLED);

    surface.type_at("/demo:migrate orders\r");
    surface.wait_for("the migration is written");
    surface.wait_until_idle();

    surface.type_at("/plugin rm demo\r");
    surface.wait_for("Remove demo?");
    // One that no key brought up takes none for half a second.
    std::thread::sleep(Duration::from_millis(600));
    surface.type_at(DOWN);
    surface.type_at("\r");
    surface.wait_for("Removed demo");
    surface.press_until_gone(ESC, "Built in");
    surface.wait_for(SETTLED);
    surface.type_at("/demo:migrate again\r");
    surface.wait_for("there is no /demo:migrate");

    surface.type_at("\u{15}\u{3}");
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
    assert_eq!(mock.failures(), Vec::<String>::new());
}

/// A plugin that is installed while the model works is there once the turn has ended.
#[test]
fn a_plugin_installed_during_a_turn_waits_for_its_end() {
    let scratch = home();
    let go_on = scratch.path().join("go-on");
    let wait = format!("until [ -e '{}' ]; do sleep 0.1; done", go_on.display());
    let mock = Mock::start(vec![running(&wait), says("the turn is over"), migrated()]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("work for a while\r");
    surface.wait_for("Executing");

    let source = scratch.path().join("demo").display().to_string();
    surface.type_at(&format!("/plugin add {source}\r"));
    surface.wait_for("What you get");
    surface.type_at("i");
    surface.wait_for("when this turn ends");
    surface.press_until_gone(ESC, "Built in");
    std::fs::write(&go_on, "").expect("the turn goes on");
    surface.wait_for("the turn is over");
    surface.wait_until_idle();
    surface.type_at("/demo:migrate orders\r");
    surface.wait_for("the migration is written");
    surface.wait_until_idle();
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
    assert_eq!(mock.failures(), Vec::<String>::new());
}

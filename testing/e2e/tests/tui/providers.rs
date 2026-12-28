//! Setting a provider up at a real terminal, and choosing among the models of all of them.

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::says;

use super::*;

const END: &str = "\u{1b}[F";
const ENTER: &str = "\r";
const KEY: &str = "sk-typed-by-a-person";

struct World {
    scratch: tempfile::TempDir,
    mock: Mock,
}

impl World {
    fn new(replies: Vec<Reply>) -> Self {
        Self {
            scratch: tempfile::TempDir::new().expect("a scratch directory"),
            mock: Mock::start(replies).listing(json!([{"id": "alpha"}, {"id": "beta"}])),
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.scratch.path().join(name)
    }

    fn config(&self) -> Value {
        let text = std::fs::read_to_string(self.file(".servo/config.json")).expect("the config");
        assert!(!text.contains(KEY), "{text}");
        serde_json::from_str(&text).expect("JSON")
    }

    fn keychain(&self) -> String {
        std::fs::read_to_string(self.file("keychain.json")).unwrap_or_default()
    }

    /// Start with no model named outside the config, as a person does.
    fn start(&self) -> Surface {
        let home = self.scratch.path();
        Surface::start_env("servo-fixture", home, home, &[], &self.mock, |command| {
            command.env("SERVO_SECRETS_TEST_BACKEND", self.file("keychain.json"));
            for name in ["SERVO_MODEL", "SERVO_BASE_URL", "SERVO_API_KEY_ENV"] {
                command.env_remove(name);
            }
        })
    }
}

/// Press `keys` at the step that has `text` on it. A step takes no `Enter` until it has
/// stood for half a second.
fn at_step(surface: &mut Surface, text: &str, keys: &[&str]) {
    surface.wait_for(text);
    for key in keys {
        std::thread::sleep(Duration::from_millis(600));
        surface.type_at(key);
    }
}

/// Go through the setup of the stand-in as a provider at another address.
fn set_up(surface: &mut Surface, world: &World, name: &str) {
    at_step(surface, "/ to search", &[END, ENTER]);
    let url = world.mock.base_url();
    at_step(surface, "Where is the provider?", &[&url, ENTER]);
    at_step(surface, "Which API does it speak?", &[ENTER]);
    at_step(
        surface,
        "What should it be called?",
        &["\u{15}", name, ENTER],
    );
    at_step(surface, "Paste your key", &[KEY, ENTER]);
}

#[test]
fn the_first_start_sets_a_provider_up_and_goes_on_to_a_conversation() {
    let world = World::new(vec![says("hello from beta"), says("hello again")]);
    let mut surface = world.start();
    surface.wait_for("Servo needs a provider");
    set_up(&mut surface, &world, "mine");
    surface.wait_for("mine/alpha");
    assert!(!surface.raw.contains(KEY), "the key is never drawn");
    at_step(&mut surface, "mine/alpha", &["/beta", ENTER]);
    at_step(&mut surface, "Without a model", &[ENTER]);
    surface.wait_for("beta checks commands. Saved in");
    surface.wait_until_ready();
    surface.type_at("hi\r");
    surface.wait_for("hello from beta");
    surface.wait_until_idle();
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);

    let config = world.config();
    assert_eq!(config["model"]["default"], "mine/beta", "{config}");
    // The recommended reviewer is named nowhere, so that a later one can take its place.
    assert_eq!(config["permissions"]["mode"], "auto", "{config}");
    assert_eq!(config["model"]["permissions"], json!(null), "{config}");
    assert_eq!(
        config["providers"]["mine"]["base_url"],
        world.mock.base_url()
    );
    assert!(world.keychain().contains(KEY));

    // The next start asks nothing.
    let mut surface = world.start();
    surface.wait_until_ready();
    surface.type_at("hi\r");
    surface.wait_for("hello again");
    surface.wait_until_idle();
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
    let asked: Vec<_> = world.mock.requests();
    assert!(asked.iter().all(|request| request["model"] == "beta"));
}

#[test]
fn a_provider_is_added_switched_to_and_removed_in_a_session() {
    let world = World::new(vec![says("hello from alpha")]);
    std::fs::create_dir_all(world.file(".servo")).expect("the home");
    let config = json!({
        "model": {"default": "first/one"},
        "providers": {"first": {
            "api": "chat_completions",
            "base_url": world.mock.base_url(),
            "api_key_env": "MOCK_API_KEY",
        }},
    });
    std::fs::write(world.file(".servo/config.json"), config.to_string()).expect("the config");
    let mut surface = world.start();
    surface.wait_until_ready();

    surface.type_at("/provider add\r");
    set_up(&mut surface, &world, "second");
    at_step(&mut surface, "second/alpha", &[ENTER]);
    // Kept for later, so that the picker is what switches to it.
    at_step(&mut surface, "When should Servo use", &[END, ENTER]);
    // The setup takes the keys until the provider is written down, and the row that
    // says a session is ready is under it all along.
    surface.wait_for("second was added");
    assert_eq!(world.config()["model"]["default"], "first/one");
    assert!(world.keychain().contains(KEY));

    surface.type_at("/model\r");
    surface.wait_for("In use: first/one");
    at_step(&mut surface, "+ Add a provider", &["/second alpha"]);
    at_step(&mut surface, "second/alpha", &[ENTER]);
    surface.wait_until_ready();
    surface.type_at("hi\r");
    surface.wait_for("hello from alpha");
    surface.wait_until_idle();
    assert_eq!(world.mock.requests()[0]["model"], "alpha");

    // The one that the session asks stays.
    surface.type_at("/provider rm second\r");
    surface.wait_for("this session asks second");
    surface.type_at("/model first/one\r");
    surface.wait_for("first/one");
    surface.settle(Duration::from_millis(500));
    surface.type_at("/provider rm second\r");
    at_step(&mut surface, "Remove second", &[ENTER]);
    let deadline = Instant::now() + PATIENCE;
    while world.keychain().contains(KEY) {
        assert!(Instant::now() < deadline, "{}", surface.screen.text());
        surface.settle(Duration::from_millis(50));
    }
    let config = world.config();
    assert!(config["providers"].get("second").is_none(), "{config}");
    assert!(config["providers"].get("first").is_some(), "{config}");
    surface.wait_until_ready();
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
}

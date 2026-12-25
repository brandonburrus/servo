//! Two servos at one keychain. The one that has it can be at the system's prompt, which
//! waits for a person, so the other waits too and says so.

#![cfg(unix)]

use std::fs::File;
use std::path::PathBuf;
use std::process::{Child, Stdio};

use serde_json::json;
use servo_agent_e2e::common::agents::{says, wait_until};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;

/// A home whose provider key is in the keychain, while another servo has that keychain and
/// is at the prompt.
struct Behind {
    home: tempfile::TempDir,
    mock: Mock,
    lock: File,
}

/// A servo that waits, killed if a test ends before it does.
struct Waiting(Child);

impl Drop for Waiting {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Behind {
    fn another_servo() -> Self {
        let home = tempfile::TempDir::new().expect("a scratch directory");
        let mock = Mock::start(vec![says("it was my turn")]);
        let servo_home = home.path().join(".servo");
        std::fs::create_dir_all(&servo_home).expect("a servo home");
        let config = json!({
            "providers": {"mock": {"api": "chat_completions", "base_url": mock.base_url()}},
            "mcp": {"servers": {"docs": {"type": "http", "url": "https://127.0.0.1:9/mcp"}}},
        });
        std::fs::write(servo_home.join("config.json"), config.to_string()).expect("a config");
        std::fs::write(
            home.path().join("secrets-backend.json"),
            r#"{"servo-agent/provider/mock":"sk-behind-e2e"}"#,
        )
        .expect("a keychain");
        let lock = File::create(servo_home.join("secrets-index.lock")).expect("a lock file");
        lock.lock().expect("a free lock");
        Self { home, mock, lock }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.file(name)).expect("what it printed")
    }

    /// Run `args` until they say that they wait, let go of the keychain, and give back what
    /// they print once they have it.
    fn waits_and_goes_on(self, args: &[&str]) -> String {
        let print = |name| Stdio::from(File::create(self.file(name)).expect("a file"));
        let servo = harness::command_for("servo-fixture", self.home.path(), &self.mock.base_url())
            .env(
                "SERVO_SECRETS_TEST_BACKEND",
                self.file("secrets-backend.json"),
            )
            .env_remove("SERVO_API_KEY_ENV")
            .args(args)
            .stdin(Stdio::null())
            .stdout(print("out"))
            .stderr(print("err"))
            .spawn()
            .expect("servo runs");
        let mut servo = Waiting(servo);
        wait_until("it says that it waits", || {
            let ended = servo.0.try_wait().expect("a child");
            assert_eq!(ended, None, "{}", self.read("err"));
            self.read("err")
                .lines()
                .any(|line| line == "servo: Waiting for OS Keychain...")
        });
        assert_eq!(self.mock.received(), 0, "there is no key to ask with yet");
        self.lock.unlock().expect("the prompt is answered");
        let ended = servo.0.wait().expect("it ends");
        assert!(ended.success(), "{}", self.read("err"));
        self.read("out")
    }
}

#[test]
fn a_run_behind_another_servo_says_it_waits_and_goes_on() {
    let said = Behind::another_servo().waits_and_goes_on(&["run", "hello"]);
    assert!(said.contains("it was my turn"), "{said}");
}

#[test]
fn a_secret_read_behind_another_servo_says_it_waits_and_goes_on() {
    let said = Behind::another_servo().waits_and_goes_on(&["secret", "get", "provider/mock"]);
    assert_eq!(said, "sk-behind-e2e");
}

#[test]
fn an_mcp_command_behind_another_servo_says_it_waits_and_goes_on() {
    let said = Behind::another_servo().waits_and_goes_on(&["mcp", "rm", "docs"]);
    assert!(said.contains("Removed MCP server docs"), "{said}");
}

//! Two servos at one keychain. The one that has it can be at the system's prompt, which
//! waits for a person, so the other waits too and says so.

#![cfg(unix)]

use std::fs::File;
use std::path::PathBuf;
use std::process::{Child, ExitStatus, Stdio};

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

    /// The keychain itself is at its prompt, and this servo is the one that asked: a read of
    /// a pipe blocks until something answers it, as a prompt does.
    fn at_its_own_prompt() -> Self {
        let behind = Self::another_servo();
        behind.lock.unlock().expect("nobody else has the keychain");
        let keychain = behind.file("secrets-backend.json");
        std::fs::remove_file(&keychain).expect("no keychain that answers");
        let made = std::process::Command::new("mkfifo").arg(&keychain).status();
        assert!(made.expect("mkfifo runs").success());
        behind
    }

    /// Run `args` until they say that they wait.
    fn waits(&self, args: &[&str]) -> Waiting {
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
            assert_eq!(servo.ended(), None, "{}", self.read("err"));
            self.read("err")
                .lines()
                .any(|line| line == "servo: Waiting for you to unlock the keychain")
        });
        assert_eq!(self.mock.received(), 0, "there is no key to ask with yet");
        servo
    }

    /// Run `args` until they say that they wait, let go of the keychain, and give back what
    /// they print once they have it.
    fn waits_and_goes_on(self, args: &[&str]) -> String {
        let mut servo = self.waits(args);
        self.lock.unlock().expect("the prompt is answered");
        let ended = servo.0.wait().expect("it ends");
        assert!(ended.success(), "{}", self.read("err"));
        self.read("out")
    }
}

impl Waiting {
    fn ended(&mut self) -> Option<ExitStatus> {
        self.0.try_wait().expect("a child")
    }

    fn is_sent(&self, signal: &str) {
        let sent = std::process::Command::new("kill")
            .args([signal, &self.0.id().to_string()])
            .status();
        assert!(sent.expect("kill runs").success());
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

/// Nobody needs the key any more, and whoever has the keychain can keep it for hours.
#[test]
fn a_run_that_is_interrupted_at_the_keychain_ends_at_once() {
    for behind in [Behind::another_servo(), Behind::at_its_own_prompt()] {
        let mut servo = behind.waits(&["run", "hello"]);
        servo.is_sent("-INT");
        wait_until("it ends", || servo.ended().is_some());
        let code = servo.ended().and_then(|ended| ended.code());
        assert_eq!(code, Some(3), "{}", behind.read("err"));
        assert_eq!(behind.mock.received(), 0);
    }
}

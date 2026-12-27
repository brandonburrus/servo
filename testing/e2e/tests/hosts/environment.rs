//! Commands reach the SSH agent of whoever sits in front of the session.

use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::ToolCall;

use super::terminal::Terminal;
use super::*;

/// A terminal in which the SSH agent is at `agent`, or that has none.
fn terminal(home: &Home, mock: &Mock, args: &[&str], agent: Option<&str>) -> Terminal {
    let program = harness::binary("servo-fixture");
    Terminal::of(&program, home.path(), mock, args, |command| {
        command.env_remove("SSH_AUTH_SOCK");
        if let Some(agent) = agent {
            command.env("SSH_AUTH_SOCK", agent);
        }
    })
}

/// Asks a session which SSH agent its commands have.
struct Asking {
    terminal: Terminal,
    asked: usize,
}

impl Asking {
    /// The agent that a command has which is typed now.
    fn agent(&mut self) -> String {
        self.asked += 1;
        let show = format!("!printf 'have%s [%s]' {} \"$SSH_AUTH_SOCK\"\r", self.asked);
        self.terminal.type_at(&show);
        let answer = format!("have{} [", self.asked);
        self.terminal.wait_for(&answer);
        self.terminal.wait_until_idle();
        let text = self.terminal.text();
        let (_, agent) = text.split_once(&answer).expect("it is there");
        agent
            .split_once(']')
            .expect("all of it is there")
            .0
            .to_owned()
    }

    /// Ask until it is `agent`, which it is once the host knows that a terminal is gone.
    fn until_agent(&mut self, agent: &str) {
        let give_up = Instant::now() + PATIENCE;
        loop {
            let now = self.agent();
            if now == agent {
                return;
            }
            assert!(Instant::now() < give_up, "it is still {now}, not {agent}");
        }
    }
}

#[test]
fn commands_have_the_ssh_agent_of_the_terminal_that_came_last_and_is_still_there() {
    let home = Home::new();
    let config = serde_json::json!({
        "session": {"auto_title": false},
        "sandbox": {"mode": "none", "env_allow": ["PATH", "HOME", "SSH_AUTH_SOCK"]},
    });
    std::fs::write(home.servo().join("config.json"), config.to_string()).expect("a config");
    let command = "printf \"[$SSH_AUTH_SOCK]\" > seen";
    let show = ToolCall {
        name: "bash".to_owned(),
        arguments: serde_json::json!({"command": command, "description": "Show the agent"}),
    };
    let mock = Mock::start(vec![
        Reply {
            tool_calls: vec![show],
            ..Reply::default()
        },
        says("I had a look."),
    ]);
    let mut one = Asking {
        terminal: terminal(&home, &mock, &[], Some("/one/agent")),
        asked: 0,
    };
    one.terminal.wait_until_ready();
    assert_eq!(one.agent(), "/one/agent");
    let id = home.host().session;
    let resume = ["session", "resume", id.as_str()];

    let mut two = terminal(&home, &mock, &resume, Some("/two/agent"));
    two.wait_until_ready();
    assert_eq!(one.agent(), "/two/agent");
    // So has a command of the model, whoever sent the message.
    one.terminal.type_at("Have a look.\r");
    one.terminal.wait_for("I had a look.");
    one.terminal.wait_until_idle();
    let seen = std::fs::read_to_string(home.path().join("seen"));
    assert_eq!(seen.expect("the command ran"), "[/two/agent]");

    // One that has no SSH agent leaves nothing of the others' behind.
    let mut without = terminal(&home, &mock, &resume, None);
    without.wait_until_ready();
    assert_eq!(one.agent(), "");
    without.signal("KILL");
    without.wait_for_exit();
    one.until_agent("/two/agent");
    two.signal("HUP");
    two.wait_for_exit();
    one.until_agent("/one/agent");

    let mut one = one.terminal;
    one.type_at("/quit\r");
    assert_eq!(one.wait_for_exit(), 0, "{}", one.last_words());
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

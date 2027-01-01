use std::sync::Arc;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::protocol::connection::PROTOCOL as SESSION_PROTOCOL;
use servo_agent_plugin_sdk::protocol::rpc::PROTOCOL;
use tokio::io::{
    AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf,
};

use super::*;

mod meeting;

/// `servo rpc` on another machine, which says what a test has it say.
pub(super) struct There {
    lines: Lines<BufReader<ReadHalf<DuplexStream>>>,
    output: WriteHalf<DuplexStream>,
}

pub(super) fn welcome() -> Value {
    json!({
        "protocol": PROTOCOL, "session_protocol": SESSION_PROTOCOL, "version": "1.2.3",
        "home": "/home/far/.servo", "user_home": "/home/far",
    })
}

impl There {
    /// Both ends of a connection to one whose shell prints `noise` first.
    pub(super) async fn greeted(noise: &str) -> (Link, Self) {
        let (here, there) = tokio::io::duplex(1 << 16);
        let (from, into) = tokio::io::split(here);
        let (lines, output) = tokio::io::split(there);
        let mut there = Self {
            lines: BufReader::new(lines).lines(),
            output,
        };
        let greets = async {
            there.prints(noise).await;
            let hello = there.hears("hello").await;
            there.answers(&hello, welcome()).await;
        };
        let (greeted, ()) = tokio::join!(Link::greet("mini", from, into), greets);
        (greeted.expect("it answered").0, there)
    }

    pub(super) async fn prints(&mut self, text: &str) {
        let written = self.output.write_all(text.as_bytes()).await;
        written.expect("written");
    }

    pub(super) async fn next(&mut self) -> Option<Value> {
        let line = self.lines.next_line().await.ok().flatten()?;
        Some(serde_json::from_str(&line).expect("JSON"))
    }

    /// The next message, which calls or tells `method`.
    pub(super) async fn hears(&mut self, method: &str) -> Value {
        let said = self.next().await.expect("it goes on");
        assert_eq!(said["method"], method, "{said}");
        said
    }

    pub(super) async fn answers(&mut self, call: &Value, result: Value) {
        let answer = json!({"jsonrpc": "2.0", "id": call["id"], "result": result});
        self.prints(&format!("{answer}\n")).await;
    }

    pub(super) async fn tells(&mut self, method: &str, params: Value) {
        let told = json!({"jsonrpc": "2.0", "method": method, "params": params});
        self.prints(&format!("{told}\n")).await;
    }

    pub(super) async fn asks(&mut self, id: u64, method: &str, params: Value) {
        let asked = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.prints(&format!("{asked}\n")).await;
    }
}

fn row(id: &str, title: &str) -> Value {
    json!({
        "id": id, "cwd": "/home/far/app", "title": title, "created_at": "2026-12-30T10:00:00Z",
        "updated_at": "2026-12-30T10:00:00Z", "model": "m", "provider": "p", "api": "messages",
        "depth": 0, "status": "idle", "servo_version": "1.2.3",
    })
}

#[test]
fn a_folder_is_one_of_the_other_machine() {
    let local = Some(Path::new("/Users/me"));
    let home = Some(Path::new("/home/far"));
    for (typed, meant) in [
        ("/Users/me/code/app", "/home/far/code/app"),
        ("/Users/me", "/home/far"),
        ("~/code/app", "/home/far/code/app"),
        ("code/app", "/home/far/code/app"),
        (".", "/home/far"),
        ("/srv/app", "/srv/app"),
        ("/Users/mean/app", "/Users/mean/app"),
    ] {
        let folder = there(Path::new(typed), local, home);
        assert_eq!(folder, Path::new(meant), "{typed}");
    }
    // Without a home there it is taken as it is.
    let folder = there(Path::new("/Users/me/app"), local, None);
    assert_eq!(folder, Path::new("/Users/me/app"));
}

#[tokio::test]
async fn the_latest_session_is_the_first_of_the_list() {
    let (link, mut mini) = There::greeted("").await;
    let folder = Some(PathBuf::from("/home/far/app"));
    let answers = async {
        let asked = mini.hears("sessions.list").await;
        assert_eq!(asked["params"]["cwd"], "/home/far/app");
        let rows = json!([row("s2", "Second"), row("s1", "First")]);
        mini.answers(&asked, json!({"sessions": rows, "more": true}))
            .await;
        let asked = mini.hears("sessions.list").await;
        mini.answers(&asked, json!({"sessions": [], "more": false}))
            .await;
    };
    let asks = async {
        let newest = latest(&link, "mini", folder.clone()).await;
        (newest, latest(&link, "mini", folder.clone()).await)
    };
    let ((newest, none), ()) = tokio::join!(asks, answers);
    assert_eq!(newest.expect("there is one").as_str(), "s2");
    let none = none.expect_err("there is none");
    assert_eq!(
        none.problem(),
        "mini has no session to resume in /home/far/app"
    );
    assert_eq!(none.hint(), "start one with servo --on mini --cwd <dir>");
}

#[tokio::test]
async fn a_session_is_found_by_its_title_on_any_page() {
    let (link, mut mini) = There::greeted("").await;
    let answers = async {
        for _ in 0..3 {
            let asked = mini.hears("sessions.list").await;
            let rows = json!([row("s1", "Fix the parser")]);
            mini.answers(&asked, json!({"sessions": rows, "more": true}))
                .await;
            let asked = mini.hears("sessions.list").await;
            assert_eq!(asked["params"]["after"], "s1");
            let rows = json!([row("s2", "Write docs"), row("s3", "Write tests")]);
            mini.answers(&asked, json!({"sessions": rows, "more": false}))
                .await;
        }
    };
    let asks = async {
        let one = named(&link, "mini", "docs").await;
        let several = named(&link, "mini", "write").await;
        (one, several, named(&link, "mini", "deploy it").await)
    };
    let ((one, several, none), ()) = tokio::join!(asks, answers);
    assert_eq!(one.expect("it is there").as_str(), "s2");
    let several = several.expect_err("two match");
    assert!(several.problem().contains("Write tests"), "{several}");
    let none = none.expect_err("nothing matches");
    assert!(
        none.problem().starts_with("no session on mini has a title"),
        "{none}"
    );
}

#[test]
fn a_command_that_would_act_on_this_machine_says_so() {
    let kept: Vec<_> = ["theme", "sessions", "provider", "update"]
        .into_iter()
        .map(|name| {
            Arc::new(servo_agent_plugin_sdk::SlashCommandEntry::ordinary(
                Arc::new(Plain(name)),
            ))
        })
        .collect();
    let commands = commands::of_the_terminal("mini", kept.clone());
    let same: Vec<bool> = commands
        .iter()
        .zip(&kept)
        .map(|(now, was)| Arc::ptr_eq(now, was))
        .collect();
    assert_eq!(same, [true, true, false, false]);
    assert!(commands[2..].iter().all(|command| command.is_for_surface()));
    assert_eq!(commands[2].summary(), "provider");
}

/// A command that is only a name.
struct Plain(&'static str);

#[async_trait::async_trait]
impl servo_agent_plugin_sdk::SlashCommand for Plain {
    fn name(&self) -> &str {
        self.0
    }

    fn summary(&self) -> &str {
        match self.0 {
            "sessions" => "sessions, as ever",
            other => other,
        }
    }

    fn activity(&self) -> servo_agent_plugin_sdk::CommandActivity {
        servo_agent_plugin_sdk::CommandActivity::new("Working")
    }

    async fn run(
        &self,
        _: &str,
        _: &dyn servo_agent_plugin_sdk::FrontendServices,
        _: Arc<dyn servo_agent_plugin_sdk::SessionHandle>,
    ) -> servo_agent_plugin_sdk::Result<()> {
        Ok(())
    }
}

#[test]
fn only_how_the_terminal_looks_is_set_here() {
    for (key, here) in [
        ("theme", true),
        ("tui.tips", true),
        ("tui[\"tips\"]", true),
        ("model", false),
        ("themes", false),
        ("permissions.bash", false),
    ] {
        assert_eq!(config::is_of_the_terminal(key), here, "{key}");
    }
}

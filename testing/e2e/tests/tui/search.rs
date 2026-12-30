//! The first web search of a session: Servo asks how to search, sets a service up, and keeps
//! it, or stops search when the owner wants none. No test takes the free trial, which would ask
//! the real one.

use std::io::{BufRead as _, BufReader};
use std::net::TcpListener;

use servo_agent_e2e::common::agents::{runs, says, to};

use super::*;

const PAGE: &str =
    r#"{"results":[{"title":"Axum","url":"https://docs.rs/axum","content":"A web framework"}]}"#;

/// A SearXNG server that finds one page, and the first line of each request it got.
fn searxng() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = format!("http://{}", listener.local_addr().expect("an address"));
    let got: Arc<Mutex<Vec<String>>> = Arc::default();
    let all = Arc::clone(&got);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.expect("a connection");
            let mut head = BufReader::new(stream.try_clone().expect("the same connection"))
                .lines()
                .map_while(Result::ok)
                .take_while(|line| !line.is_empty());
            all.lock().expect("a lock").extend(head.next());
            head.for_each(drop);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{PAGE}",
                PAGE.len()
            );
        }
    });
    (address, got)
}

fn open(workspace: &Workspace, mock: &Mock) -> Surface {
    let home = &workspace.home;
    let mut surface = Surface::start_env("servo", &workspace.project, home, &[], mock, |command| {
        command.env("SERVO_HOME", home);
    });
    surface.wait_until_ready();
    surface
}

/// Type at a box once it has been up long enough to be read.
fn answer(surface: &mut Surface, keys: &str) {
    surface.settle(Duration::from_millis(700));
    surface.type_at(keys);
}

#[test]
fn the_first_search_sets_a_service_up_that_later_sessions_have() {
    let (address, got) = searxng();
    let workspace = Workspace::repo();
    let mock = Mock::start(vec![
        runs("search --since year axum   shutdown"),
        runs("search axum again"),
        says("Axum is a framework."),
    ]);
    workspace.succeeds(&mock, &["trust", "grant"]);
    let mut surface = open(&workspace, &mock);
    surface.type_at("look axum up\r");
    surface.wait_for("The model wants to search for: axum shutdown");
    surface.wait_for("use them to train models.");
    surface.wait_for("Esc Not in this session");
    answer(&mut surface, "\x1b[B\r");
    surface.wait_for("Choose the service that gets your searches.");
    answer(&mut surface, "\x1b[B\x1b[B\x1b[B\r");
    surface.wait_for("Set up web search: SearXNG");
    surface.wait_for("Enter Check");
    assert!(got.lock().expect("a lock").is_empty(), "nothing was sent");
    answer(&mut surface, &format!("{address}\r"));
    surface.wait_for("Axum is a framework.");
    surface.wait_until_idle();

    let answers = told(&mock.requests()[2], "tool");
    for answer in &answers {
        assert!(
            answer.contains("Results from the web, through SearXNG."),
            "{answer}"
        );
        assert!(answer.contains("https://docs.rs/axum"), "{answer}");
    }
    let sent = got.lock().expect("a lock").clone();
    assert_eq!(
        sent,
        [
            "GET /search?format=json&q=axum+shutdown&time_range=year HTTP/1.1",
            "GET /search?format=json&q=axum+again HTTP/1.1",
        ]
    );
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);

    // Another session, where nobody could be asked.
    let mock = Mock::start(vec![runs("search axum"), says("Found it.")]);
    workspace.succeeds(&mock, &["run", "look it up"]);
    let answer = told(&mock.requests()[1], "tool").concat();
    assert!(answer.contains("https://docs.rs/axum"), "{answer}");
}

#[test]
fn a_key_is_masked_and_esc_goes_back_and_then_stops_search() {
    const KEY: &str = "pasted-key-0123456789";
    let workspace = Workspace::repo();
    let mock = Mock::start(vec![
        runs("search axum"),
        runs("search axum"),
        says("I could not look it up."),
    ]);
    workspace.succeeds(&mock, &["trust", "grant"]);
    let mut surface = open(&workspace, &mock);
    surface.type_at("look axum up\r");
    surface.wait_for("The model wants to search for: axum");
    answer(&mut surface, "\x1b[B\r");
    surface.wait_for("Choose the service that gets your searches.");
    answer(&mut surface, "\r");
    surface.wait_for("Make a key at https://app.tavily.com and paste it here.");
    surface.wait_for("Paste it here");
    answer(&mut surface, KEY);
    surface.wait_for("21 characters");
    assert!(!surface.screen.text().contains("pasted-key"));
    surface.type_at("\x1b");
    surface.wait_for("Choose the service that gets your searches.");
    answer(&mut surface, "\x1b");
    surface.wait_for("The model wants to search for: axum");
    answer(&mut surface, "\x1b");
    surface.wait_for("I could not look it up.");
    surface.wait_until_idle();

    let answers = told(&mock.requests()[2], "tool");
    for answer in &answers {
        assert!(
            answer.contains("web search has stopped for this session"),
            "{answer}"
        );
    }
    assert_eq!(answers.len(), 2);
    let sessions = std::fs::read_dir(workspace.home.join("sessions")).expect("the sessions");
    let logs = sessions.map(|entry| entry.expect("an entry").path().join("events.jsonl"));
    let log: String = logs
        .filter_map(|log| std::fs::read_to_string(log).ok())
        .collect();
    assert!(log.contains("question.requested"));
    assert!(!log.contains("pasted-key"));
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Both agents search before a service is chosen. One box asks, by the name of the agent, and
/// what is set up there is what the other one searches with.
#[test]
fn agents_share_the_answer_to_one_box() {
    let (address, got) = searxng();
    let workspace = Workspace::repo();
    let start = "agent start --name one 'find axum' && agent start --name two 'find tokio'";
    let mock = Mock::start(vec![
        to("lead it", runs(start)),
        to("find axum", runs("search axum")),
        to("find tokio", runs("search tokio")),
        to("lead it", says("Both are looking.")),
        to("find axum", says("Axum is a framework.")),
        to("find tokio", says("Tokio is a runtime.")),
        to("lead it", says("All found.")),
        to("lead it", says("All found again.")),
    ]);
    workspace.succeeds(&mock, &["trust", "grant"]);
    let mut surface = open(&workspace, &mock);
    surface.type_at("lead it\r");
    surface.wait_for("The agent wants to search for");
    surface.wait_for("Agent:   ");
    answer(&mut surface, "\x1b[B\r");
    surface.wait_for("Choose the service that gets your searches.");
    answer(&mut surface, "\x1b[B\x1b[B\x1b[B\r");
    surface.wait_for("Set up web search: SearXNG");
    answer(&mut surface, &format!("{address}\r"));
    surface.wait_for("All found");
    surface.wait_until_idle();

    for task in ["find axum", "find tokio"] {
        let requests = mock.requests_to(task);
        let answer = told(requests.last().expect("a request"), "tool").concat();
        assert!(answer.contains("https://docs.rs/axum"), "{answer}");
    }
    assert_eq!(got.lock().expect("a lock").len(), 2);
    let asked = |task: &str| {
        let log = workspace.log_of(task);
        let asked = log.iter().filter(|it| it["type"] == "question.requested");
        asked.cloned().collect::<Vec<_>>()
    };
    let above = asked("lead it");
    assert_eq!(above.len(), 3, "the choice, the service and the address");
    assert!(above.iter().all(|it| it["agent"] == above[0]["agent"]));
    let call = above[0]["call_id"].as_str().expect("a call");
    let id = above[0]["agent"]["id"].as_str().expect("an agent");
    assert!(call.starts_with(&format!("{id}/")), "{call}");
    assert!(asked("find axum").is_empty() && asked("find tokio").is_empty());
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
}

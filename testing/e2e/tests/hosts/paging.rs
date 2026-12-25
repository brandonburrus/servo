//! A long session, of which a terminal has only the part that a person has come to.

use portable_pty::CommandBuilder;
use serde_json::{Value, json};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_sdk::protocol::connection::History;

use super::opening::saved;
use super::relay::Relay;
use super::terminal::Terminal;
use super::*;

/// How many turns a long session has, which is some ten pages.
const TURNS: usize = 1_000;

/// Store a session of [`TURNS`] turns in `home`, each with a number in what was asked and
/// answered, and give its ID.
fn long(home: &Home) -> String {
    let id = saved(home, &Mock::start(vec![says("The answer.")]));
    let path = home.servo().join("sessions").join(&id).join("events.jsonl");
    let log = std::fs::read_to_string(&path).expect("a log");
    let records: Vec<Value> = log
        .lines()
        .map(|line| serde_json::from_str(line).expect("a record"))
        .collect();
    let is = |record: &Value, kind: &str| record["type"] == kind;
    let begins = records.iter().position(|record| is(record, "user.message"));
    let ends = records
        .iter()
        .position(|record| is(record, "turn.finished"));
    let (before, turn) = records.split_at(begins.expect("a message"));
    let turn = &turn[..=ends.expect("an end") - before.len()];

    let mut long = before.to_vec();
    for number in 0..TURNS {
        for record in turn {
            let mut record = record.clone();
            for id in ["turn_id", "msg_id", "req_id"] {
                if let Some(value) = record.get_mut(id) {
                    *value = json!(format!("{id}_{number}"));
                }
            }
            if is(&record, "user.message") {
                record["content"][0]["text"] = json!(format!("question {number}."));
            }
            if is(&record, "model.response") {
                record["blocks"][0]["text"] = json!(format!("Answer {number}."));
            }
            long.push(record);
        }
    }
    let mut written = String::new();
    for (index, mut record) in long.into_iter().enumerate() {
        record["seq"] = json!(index + 1);
        written.push_str(&format!("{record}\n"));
    }
    std::fs::write(path, written).expect("it is written");
    id
}

fn newest() -> String {
    format!("Answer {}.", TURNS - 1)
}

/// A terminal on `id`, whose host another one started, and what they say to each other.
fn overheard(home: &Home, mock: &Mock, id: &str) -> (Terminal, Relay) {
    let mut first = Terminal::open(home.path(), mock, &["session", "resume", id]);
    first.wait_for(&newest());
    first.wait_until_ready();
    let relay = Relay::before(&home.host());
    drop(first);
    // Over `ssh` it asks the terminal to copy, and no clipboard is touched.
    let over_ssh = |command: &mut CommandBuilder| {
        command.env("SSH_TTY", "/dev/pts/9");
    };
    let program = harness::binary("servo-fixture");
    let resume = ["session", "resume", id];
    let mut second = Terminal::of(&program, home.path(), mock, &resume, over_ssh);
    second.wait_for(&newest());
    second.wait_until_ready();
    (second, relay)
}

#[test]
fn starting_another_session_reads_nothing_more_of_a_long_one() {
    let home = Home::new();
    let mock = Mock::start(Vec::new());
    let id = long(&home);
    let (mut terminal, relay) = overheard(&home, &mock, &id);
    let read = relay.calls::<History>();
    terminal.type_at("/new\r");
    terminal.wait_for(&format!("The previous session is {id}"));
    assert_eq!(relay.calls::<History>(), read, "its log was read");
    drop(terminal);
    home.stop_all();
}

#[test]
fn copying_a_reply_reads_a_long_session_only_as_far_back_as_it_is() {
    let home = Home::new();
    let mock = Mock::start(Vec::new());
    let id = long(&home);
    let (mut terminal, relay) = overheard(&home, &mock, &id);
    let read = relay.calls::<History>();
    terminal.type_at("/copy 2\r");
    let reply = format!("Answer {}.", TURNS - 2);
    terminal.wait_for(&format!("copy the reply, {} characters", reply.len()));
    assert_eq!(terminal.copied(), [reply]);
    assert_eq!(relay.calls::<History>(), read, "it was there already");

    // Further back than what is loaded, and not back to the first message.
    terminal.type_at("/copy 300\r");
    let reply = format!("Answer {}.", TURNS - 300);
    terminal.until_copied(2);
    assert_eq!(terminal.copied()[1], reply);
    let pages = relay.calls::<History>() - read;
    assert!((1..=4).contains(&pages), "{pages} pages");

    terminal.type_at(&format!("/copy {}\r", TURNS + 1));
    terminal.wait_for(&format!("there are only {TURNS} replies to copy"));
    drop(terminal);
    home.stop_all();
}

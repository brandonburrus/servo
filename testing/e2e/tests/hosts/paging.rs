//! A long session, of which a terminal has only the part that a person has come to.

use portable_pty::CommandBuilder;
use serde_json::{Value, json};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::ToolCall;
use servo_agent_plugin_sdk::protocol::connection::History;

use super::opening::saved;
use super::relay::Relay;
use super::terminal::Terminal;
use super::*;

/// How many turns a long session has, which is some ten pages.
const TURNS: usize = 1_000;

/// Store a session of [`TURNS`] turns in `home`, each with a number in what was asked and
/// answered, and give its ID.
fn long(home: &Home) -> String {
    // The line about a mode that nobody chose would come between two screens.
    let config = json!({"permissions": {"mode": "all"}});
    std::fs::write(home.servo().join("config.json"), config.to_string()).expect("a config");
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
    // Until the host has counted it, its file says that nobody shows the session too.
    eventually("the host has seen the terminal come", || {
        home.host().surfaces == 1
    });
    drop(first);
    // The host writes its file once more when nobody shows it, over that of the relay.
    eventually("the host has seen the terminal go", || {
        home.host().surfaces == 0
    });
    let relay = Relay::before(home);
    // Over `ssh` it asks the terminal to copy, and no clipboard is touched.
    let over_ssh = |command: &mut CommandBuilder| {
        command.env("SSH_TTY", "/dev/pts/9");
    };
    let program = harness::binary("servo-fixture");
    let resume = ["session", "resume", id];
    let mut second = Terminal::of(&program, home.path(), mock, &resume, over_ssh);
    second.wait_for(&newest());
    second.wait_until_ready();
    // Whoever ends the host goes by the number in its file.
    eventually("the host has its file again", || {
        home.host().pid != std::process::id()
    });
    (second, relay)
}

/// A terminal on `id`, in a process of its own or with the session in it.
fn resumed(home: &Home, mock: &Mock, id: &str, hosted: bool) -> Terminal {
    let program = harness::binary("servo-fixture");
    let resume = ["session", "resume", id];
    let mut terminal = Terminal::of(&program, home.path(), mock, &resume, |command| {
        if !hosted {
            command.env("FIXTURE_IN_PROCESS", "1");
        }
    });
    terminal.wait_for(&newest());
    terminal.wait_until_ready();
    terminal
}

/// The numbers of the turns on screen, from the top.
fn turns(text: &str) -> Vec<usize> {
    let words = text.split_whitespace();
    let pairs = words.clone().zip(words.skip(1));
    pairs
        .filter(|(what, _)| ["question", "Answer"].contains(what))
        .filter_map(|(_, number)| number.strip_suffix('.')?.parse().ok())
        .collect()
}

const PAGE_UP: &str = "\u{1b}[5~";
const PAGE_DOWN: &str = "\u{1b}[6~";
const FIRST: &str = "\u{1b}[1;5H";
const NEWEST: &str = "\u{1b}[1;5F";

/// Scroll by one screen, and hold what is seen to what was: the rows go on where those
/// before ended, whatever is loaded meanwhile.
fn scroll(terminal: &mut Terminal, up: bool) -> Vec<usize> {
    let before = turns(&terminal.text());
    terminal.type_at(if up { PAGE_UP } else { PAGE_DOWN });
    terminal.until("scrolled", |text| {
        let after = turns(text);
        !after.is_empty() && after != before
    });
    let after = turns(&terminal.text());
    let (upper, lower) = if up {
        (&after, &before)
    } else {
        (&before, &after)
    };
    let (last, first) = (*upper.last().unwrap(), lower[0]);
    assert!(
        upper.is_sorted() && lower.is_sorted(),
        "{upper:?} {lower:?}"
    );
    assert!(
        upper[0] <= first,
        "it went the other way: {upper:?} {lower:?}"
    );
    assert!(last + 1 >= first, "it jumped: {upper:?} {lower:?}");
    after
}

fn scrolls_to_the_first_message_and_back(hosted: bool) {
    let home = Home::new();
    let mock = Mock::start(Vec::new());
    let id = long(&home);
    let mut terminal = resumed(&home, &mock, &id, hosted);
    let mut presses = 0;
    while scroll(&mut terminal, true)[0] > 0 {
        presses += 1;
        assert!(presses < TURNS, "it never gets there: {}", terminal.text());
    }
    assert!(presses > 100, "{presses} are too few for a long session");
    assert!(!terminal.text().contains('⋯'), "{}", terminal.text());
    for _ in 0..20 {
        scroll(&mut terminal, false);
    }
    terminal.type_at(NEWEST);
    terminal.wait_for(&newest());

    // What it looks like with nothing before it is what it looks like at once.
    terminal.type_at(FIRST);
    terminal.wait_for("question 0.");
    let at_length = terminal.text();
    drop(terminal);
    let mut terminal = resumed(&home, &mock, &id, hosted);
    terminal.type_at(FIRST);
    terminal.wait_for("question 0.");
    assert_eq!(turns(&terminal.text()), turns(&at_length));
    drop(terminal);
    home.stop_all();
}

#[test]
fn a_long_session_in_a_host_scrolls_to_its_first_message_and_back() {
    scrolls_to_the_first_message_and_back(true);
}

#[test]
fn a_long_session_in_the_terminal_scrolls_to_its_first_message_and_back() {
    scrolls_to_the_first_message_and_back(false);
}

#[test]
fn a_long_session_crosses_only_as_far_as_it_is_read() {
    let home = Home::new();
    let mock = Mock::start(Vec::new());
    let id = long(&home);
    let log = home.servo().join("sessions").join(&id).join("events.jsonl");
    let whole = std::fs::metadata(log).expect("a log").len();
    let (mut terminal, relay) = overheard(&home, &mock, &id);
    assert_eq!(relay.calls::<History>(), 0);
    // What the lines show of the session is asked for as it opens.
    let mut last = 0;
    while std::mem::replace(&mut last, relay.answered()) != last {
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    let opened = u64::try_from(relay.answered()).expect("a size");
    assert!(opened < whole / 5, "{opened} of {whole} bytes");

    terminal.type_at(FIRST);
    terminal.wait_for("question 0.");
    assert!(relay.calls::<History>() > 0);
    drop(terminal);
    home.stop_all();
}

/// How long the turn has run, by the clock of the terminal, in seconds.
fn clock(terminal: &Terminal) -> Option<f64> {
    let text = terminal.text();
    let mut shown = text.split_whitespace().filter_map(|word| {
        let number = word.strip_suffix('s')?;
        number.parse::<f64>().ok()
    });
    shown.next_back()
}

fn runs_command(command: &str) -> Reply {
    Reply {
        tool_calls: vec![ToolCall {
            name: "bash".to_owned(),
            arguments: json!({"command": command, "description": "Do it"}),
        }],
        ..Reply::default()
    }
}

/// What the command has printed is in no log yet, and neither is how long it ran.
#[test]
fn a_terminal_that_joins_a_running_command_shows_what_it_did_since_it_began() {
    let home = Home::new();
    let mock = Mock::start(vec![
        runs_command("true"),
        says("The first answer."),
        runs_command("echo it-began; sleep 60"),
    ]);
    let mut first = Terminal::open(home.path(), &mock, &[]);
    first.wait_until_ready();
    // The first command of a session warns of what does not work in this folder, and the
    // warning takes the place of the command as the newest thing.
    first.type_at("say something\r");
    first.wait_for("The first answer.");
    first.wait_until_idle();
    first.type_at("take a while\r");
    first.until("ran", |text| text.contains("it-began"));
    let began = Instant::now();
    std::thread::sleep(Duration::from_secs(3));

    let id = home.host().session;
    let resume = ["session", "resume", id.as_str()];
    let mut second = Terminal::open(home.path(), &mock, &resume);
    second.until("joined", |text| text.contains("it-began"));
    let least = began.elapsed().as_secs_f64();
    for terminal in [&mut first, &mut second] {
        terminal.catch_up();
        let shown = clock(terminal).expect("a clock");
        assert!(
            (3.0..least + 5.0).contains(&shown),
            "{shown}: {}",
            terminal.text()
        );
    }
    let apart = clock(&first).unwrap() - clock(&second).unwrap();
    assert!(apart.abs() <= 1.5, "{apart} seconds apart");
    drop((first, second));
    home.stop_all();
}

#[test]
fn starting_another_session_reads_nothing_more_of_a_long_one() {
    let home = Home::new();
    let mock = Mock::start(Vec::new());
    let id = long(&home);
    let (mut terminal, relay) = overheard(&home, &mock, &id);
    let read = relay.calls::<History>();
    terminal.type_at("/new\r");
    terminal.wait_until_gone(&newest());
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

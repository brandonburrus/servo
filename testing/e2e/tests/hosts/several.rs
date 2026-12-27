//! Several terminals show one session at once, and each of them is the owner's.

use super::commands::DOWN;
use super::stopping::answered;
use super::terminal::Terminal;
use super::*;

/// Takes the next message that waits into the prompt.
const ALT_UP: &str = "\u{1b}[1;3A";

const EDITING: &str = "Editing queued message";

/// Two terminals that show one session, in which "An answer." was given already.
fn two(home: &Home, mock: &Mock) -> ([Terminal; 2], HostRecord) {
    let (one, host) = answered(home, mock, home.path());
    let args = ["session", "resume", host.session.as_str()];
    let mut other = Terminal::open(home.path(), mock, &args);
    other.wait_for("An answer.");
    other.wait_until_ready();
    ([one, other], host)
}

/// The log of the session that `host` runs.
fn log(home: &Home, host: &HostRecord) -> String {
    let session = home.servo().join("sessions").join(host.session.as_str());
    std::fs::read_to_string(session.join("events.jsonl")).expect("a log")
}

/// A reply that comes only when it is stopped.
fn endless() -> Reply {
    Reply {
        delay_ms: 120_000,
        ..says("Too late.")
    }
}

fn end(home: &Home, terminals: &mut [Terminal]) {
    home.stop_all();
    for terminal in terminals {
        terminal.wait_for_exit();
    }
    eventually("nothing is left", || home.nothing_runs());
}

/// The question is gone from both, whichever of them was faster.
#[test]
fn of_two_answers_at_once_the_model_hears_one() {
    let home = Home::new();
    let asks = calls("ask-user -c Red -c Blue 'Which color?'");
    let mock = Mock::start(vec![says("An answer."), asks, says("So it is.")]);
    let (mut both, _) = two(&home, &mock);
    both[0].type_at("paint it\r");
    for terminal in &mut both {
        terminal.wait_for("\u{203a} Red");
    }
    let [red, blue] = &mut both;
    blue.press_until(DOWN, "\u{203a} Blue");
    // A question takes no answer before it has stood long enough to be read.
    std::thread::sleep(Duration::from_secs(1));
    red.type_at("\r");
    blue.type_at("\r");
    for terminal in [&mut *red, &mut *blue] {
        terminal.wait_until_gone("Which color?");
        terminal.wait_for("So it is.");
        terminal.wait_until_idle();
    }

    let requests = mock.requests();
    let messages = requests[2]["messages"].as_array().expect("messages");
    let result = messages.last().expect("a result").to_string();
    assert_ne!(result.contains("Red"), result.contains("Blue"), "{result}");
    for (terminal, answer) in [(&mut *red, "Red"), (&mut *blue, "Blue")] {
        // The slower one hears that it was too late, or saw the question go before that.
        let refused = terminal.text().contains("no longer pending");
        assert!(!refused || !result.contains(answer), "{}", terminal.text());
    }
    end(&home, &mut both);
}

/// The message is one person's to change at a time, and nothing of it is lost or doubled.
#[test]
fn a_message_that_two_terminals_want_to_edit_is_taken_by_one() {
    let home = Home::new();
    let mock = Mock::start(vec![says("An answer."), endless()]);
    let (mut both, host) = two(&home, &mock);
    let waits = "\u{25c6} write the docs";
    both[0].type_at("take your time\r");
    for terminal in &mut both {
        terminal.wait_for("Enter Queue");
    }
    both[0].type_at("write the docs\u{1b}\r");
    for terminal in &mut both {
        terminal.wait_for(waits);
    }

    for terminal in &mut both {
        terminal.type_at(ALT_UP);
    }
    for terminal in &mut both {
        terminal.wait_until_gone(waits);
        terminal.catch_up();
    }
    let editing: Vec<bool> = both
        .iter()
        .map(|terminal| terminal.text().contains(EDITING))
        .collect();
    assert_eq!(editing.iter().filter(|it| **it).count(), 1, "{editing:?}");
    let first = usize::from(editing[1]);
    let without = both[1 - first].text();
    assert!(!without.contains("write the docs"), "{without}");

    both[first].type_at("\u{1b}");
    for terminal in &mut both {
        terminal.wait_for(waits);
        assert!(!terminal.text().contains(EDITING), "{}", terminal.text());
    }
    assert_eq!(mock.received(), 2, "the turn goes on");
    // The other one can have it now.
    both[1 - first].type_at(ALT_UP);
    both[1 - first].wait_for(EDITING);
    both[first].wait_until_gone(waits);
    both[1 - first].type_at(" today\r");
    for terminal in &mut both {
        terminal.wait_for("write the docs today");
    }
    end(&home, &mut both);
    assert!(!log(&home, &host).contains("\"user.message\",\"text\":\"write"));
}

/// What both send at the same moment is read once each, in an order that both show.
#[test]
fn two_messages_that_are_sent_at_once_are_both_read() {
    let home = Home::new();
    let answer = |to: &str, text: &str| Reply {
        assert: servo_agent_e2e::common::scenario::Assert {
            body: Some(to.to_owned()),
            ..Default::default()
        },
        ..says(text)
    };
    let mock = Mock::start(vec![
        says("An answer."),
        answer("from (one|two)", "The first of them."),
        answer("from two.*from one|from one.*from two", "The last of them."),
    ]);
    let (mut both, host) = two(&home, &mock);
    both[0].type_at("from one");
    both[1].type_at("from two");
    for (terminal, text) in both.iter_mut().zip(["from one", "from two"]) {
        terminal.wait_for(text);
    }
    for terminal in &mut both {
        terminal.type_at("\r");
    }
    let mut orders = Vec::new();
    for terminal in &mut both {
        terminal.wait_for("The last of them.");
        terminal.wait_until_idle();
        let shown = terminal.text();
        orders.push(shown.find("from one") < shown.find("from two"));
        for text in ["from one", "from two"] {
            assert_eq!(shown.matches(text).count(), 1, "{shown}");
        }
    }
    assert_eq!(orders[0], orders[1]);
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    let log = log(&home, &host);
    for text in ["from one", "from two"] {
        let read = |line: &&str| line.contains("\"user.message\"") && line.contains(text);
        assert_eq!(log.lines().filter(read).count(), 1, "{log}");
    }
    end(&home, &mut both);
}

/// Each draws for its own window, whatever the other one's is like.
#[test]
fn a_small_terminal_shows_the_session_beside_a_large_one() {
    let home = Home::new();
    let words: Vec<String> = (1..=60).map(|word| format!("w{word}")).collect();
    let mock = Mock::start(vec![
        says("An answer."),
        calls("ask-user -c Red -c Blue 'Which color?'"),
        says(&words.join(" ")),
    ]);
    let (mut large, host) = answered(&home, &mock, home.path());
    let program = harness::binary("servo-fixture");
    let args = ["session", "resume", host.session.as_str()];
    let mut small = Terminal::sized((44, 14), &program, home.path(), &mock, &args, |_| {});
    small.wait_for("An answer.");
    large.type_at("paint it\r");
    for terminal in [&mut large, &mut small] {
        terminal.wait_for("Which color?");
    }
    small.press_until(DOWN, "\u{203a} Blue");
    small.press_until_gone("\r", "Which color?");
    for terminal in [&mut large, &mut small] {
        terminal.wait_for("w60");
        terminal.wait_until_idle();
    }
    // It is on two rows, at the most columns that the conversation has.
    let shown = large.text();
    let shown = shown.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(shown.contains(&words.join(" ")), "{shown}");
    let shown = small.text();
    assert!(shown.lines().count() <= 14, "{shown}");
    assert!(
        shown.contains("w59 w60") || shown.contains("w59\n"),
        "{shown}"
    );
    end(&home, &mut [large, small]);
}

/// One that takes nothing any more holds up neither the session nor the other terminal, and
/// shows how it went once it reads again.
#[test]
fn a_terminal_that_stands_still_holds_nobody_up() {
    let home = Home::new();
    let config = serde_json::json!({"tui": harness::mode_in_the_title_line()});
    std::fs::write(home.servo().join("config.json"), config.to_string()).expect("a config");
    // More than fits between two processes, and more than a screen can show.
    let floods = calls("seq 1 400000; echo the-end-of-it");
    let mock = Mock::start(vec![says("An answer."), floods, says("It was a lot.")]);
    let (mut both, host) = two(&home, &mock);
    let [still, other] = &mut both;
    still.signal("STOP");
    other.type_at("count for me\r");
    other.wait_for("It was a lot.");
    other.wait_until_idle();
    other.type_at("/permissions manual\r");
    other.wait_for("Manual permissions");
    assert_eq!(home.host().pid, host.pid);

    still.signal("CONT");
    still.wait_for("It was a lot.");
    still.wait_until_idle();
    still.wait_for("Manual permissions");
    end(&home, &mut both);
}

/// What belongs to the session shows in both, and what one of them only looks at does not.
#[test]
fn what_one_terminal_changes_shows_in_the_other() {
    let home = Home::new();
    let config = serde_json::json!({
        "tui": harness::mode_in_the_title_line(),
        "session": {"auto_title": false},
        "providers": {"mock": {
            "capabilities": {"reasoning": {"efforts": ["low", "medium", "high"]}},
            "models": {
                "scenario": {"default_reasoning_effort": "medium"},
                "other": {"default_reasoning_effort": "low"}
            }
        }}
    });
    std::fs::write(home.servo().join("config.json"), config.to_string()).expect("a config");
    let (reply, last_words) = slowly();
    let mock = Mock::start(vec![says("An answer."), reply]);
    let (mut both, host) = two(&home, &mock);
    let [one, other] = &mut both;
    for (line, shows) in [
        ("/permissions manual", "Manual permissions"),
        ("/effort high", "High"),
        ("/model mock/other", "other"),
    ] {
        assert!(!other.text().contains(shows), "{}", other.text());
        one.type_at(&format!("{line}\r"));
        for terminal in [&mut *one, &mut *other] {
            terminal.wait_for(shows);
        }
        std::mem::swap(one, other);
    }
    // No terminal shows the name, and whoever lists the sessions reads it.
    one.type_at("/rename tidy the shed\r");
    eventually("the session has its name", || {
        home.host().title.as_deref() == Some("tidy the shed")
    });

    let list = "Enter Choose";
    one.type_at("/theme\r");
    one.wait_for(list);
    other.type_at("count for me\r");
    other.wait_for("word-3.");
    assert!(!other.text().contains(list), "{}", other.text());
    one.type_at("\u{1b}");
    one.wait_until_gone(list);
    one.wait_for("word-3.");
    // It is left by one in the middle of it, and the other sees all of it.
    one.type_at("/detach\r");
    assert_eq!(one.wait_for_exit(), 0, "{}", one.last_words());
    other.wait_for(&last_words);
    other.wait_until_idle();
    eventually("one is left", || home.host().surfaces == 1);
    assert_eq!(home.host().pid, host.pid);
    end(&home, std::slice::from_mut(other));
}

//! A person finds what was said in a session, and goes to where it was said.

use super::opening::saved;
use super::terminal::Terminal;
use super::*;

const CTRL_END: &str = "\u{1b}[1;5F";
const CTRL_R: &str = "\u{12}";
const ESC: &str = "\u{1b}";
const RIGHT: &str = "\u{1b}[C";

const LIST: &str = "╭ Sessions ─";

/// What was said long before the end of the session.
const FOUND: &str = "The limiter counts each address.";

/// A reply that fills more than a screen, so that what came before is out of sight.
fn long() -> String {
    let lines: Vec<String> = (0..60).map(|line| format!("- line {line}")).collect();
    lines.join("\n")
}

/// It opens at the words, marks nothing for the model, and the end is a key away.
#[test]
fn a_session_opens_at_what_was_found_in_it() {
    let home = Home::new();
    let mock = Mock::start(vec![says(FOUND), says(&long()), says("A new one.")]);
    let id = saved(&home, &mock);
    let more = home.servo_at(home.path(), &mock, &["run", "--resume", &id, "go on"]);
    assert!(more.status.success(), "{more:?}");

    let mut terminal = Terminal::open(home.path(), &mock, &["-p", "something else"]);
    terminal.wait_for("A new one.");
    terminal.type_at("/sessions search \"each address\"\r");
    terminal.wait_for(LIST);
    terminal.wait_for("In conversations");
    terminal.wait_for(FOUND);
    terminal.type_at(RIGHT);
    terminal.wait_until_gone(LIST);
    terminal.wait_for(FOUND);
    terminal.type_at("\r");
    terminal.wait_until_ready();
    terminal.wait_for(FOUND);
    assert!(!terminal.text().contains("line 59"), "{}", terminal.text());
    terminal.type_at(CTRL_END);
    terminal.wait_for("line 59");

    // It is open now, so there is nothing to open: the view goes there.
    terminal.type_at("/sessions search limiter\r");
    terminal.wait_for("In conversations");
    terminal.wait_for("Open in this terminal");
    terminal.type_at("\r");
    terminal.wait_until_gone(LIST);
    terminal.wait_for(FOUND);
    drop(terminal);
    home.stop_all();

    // The list that no session is under does the same.
    let mut terminal = Terminal::open(home.path(), &mock, &["-s"]);
    terminal.wait_for("say something");
    terminal.type_at("/each address");
    terminal.wait_for("In conversations");
    terminal.wait_for(FOUND);
    terminal.type_at("\r");
    terminal.wait_until_ready();
    terminal.wait_for(FOUND);
    assert!(!terminal.text().contains("line 59"), "{}", terminal.text());
    drop(terminal);
    home.stop_all();
}

/// The words of `/sessions search` are in the field, and leaving is as from the list.
#[test]
fn a_search_that_finds_nothing_says_so() {
    let home = Home::new();
    let mock = Mock::start(vec![says("An answer.")]);
    let mut terminal = Terminal::open(home.path(), &mock, &["-p", "say something"]);
    terminal.wait_for("An answer.");
    terminal.type_at("/sessions search zebra\r");
    terminal.wait_for("Nothing matches");
    terminal.type_at("\t");
    terminal.wait_for("Tab searches every project");
    terminal.type_at(ESC);
    terminal.wait_for("/ to search");
    terminal.type_at(ESC);
    terminal.wait_until_gone(LIST);
    drop(terminal);
    home.stop_all();
}

/// What was sent in one session is there in another, and picking it sends nothing.
#[test]
fn a_prompt_of_another_session_is_used_again() {
    let home = Home::new();
    let mock = Mock::start(vec![says("An answer."), says("Another answer.")]);
    let mut first = Terminal::open(home.path(), &mock, &[]);
    first.wait_until_ready();
    first.type_at("Review the parser\r");
    first.wait_for("An answer.");
    drop(first);

    let mut terminal = Terminal::open(home.path(), &mock, &[]);
    terminal.wait_until_ready();
    terminal.type_at("half a line");
    terminal.wait_for("half a line");
    terminal.type_at(CTRL_R);
    terminal.wait_for("Your earlier prompts");
    terminal.type_at("parser");
    terminal.wait_for("1 found");
    terminal.type_at("\r");
    terminal.wait_until_gone("Your earlier prompts");
    terminal.wait_for("brings back what you were typing");
    terminal.type_at(" again\r");
    terminal.wait_for("Another answer.");
    terminal.wait_for("Review the parser again");
    drop(terminal);
    home.stop_all();
}

/// It is out of the list, a search still opens it, and that brings it back.
#[test]
fn an_archived_session_is_brought_back_by_opening_it() {
    let home = Home::new();
    let mock = Mock::start(vec![says(FOUND), says("A new one.")]);
    let id = saved(&home, &mock);
    let mut terminal = Terminal::open(home.path(), &mock, &["-p", "something else"]);
    terminal.wait_for("A new one.");
    terminal.type_at(&format!("/sessions archive {id}\r"));
    terminal.wait_for("Archived. A search still finds it");
    terminal.type_at("/sessions\r");
    terminal.wait_for("something else");
    terminal.wait_for("Open in this terminal");
    assert!(!terminal.text().contains("Saved in"), "{}", terminal.text());
    terminal.type_at("/each address");
    terminal.wait_for(FOUND);
    terminal.wait_for("Archived");
    terminal.type_at("\r");
    terminal.wait_for("This session is not archived any more");
    drop(terminal);
    home.stop_all();
}

use servo_agent_core::host::{HostNews, HostState, NewsKind};

use super::*;
use crate::sessions::running::tests::host;

fn with_news(id: &str, at: &str) -> HostRecord {
    HostRecord {
        title: Some("Billing export".to_owned()),
        surfaces: 0,
        news: Some(HostNews {
            at: at.to_owned(),
            kind: NewsKind::NeedsYou,
            line: "Needs you: permission".to_owned(),
        }),
        ..host(id, HostState::NeedsYou)
    }
}

#[test]
fn news_of_a_session_is_told_once() {
    let mut told = Told::default();
    assert_eq!(told.look(vec![]), [""; 0]);
    let line = "Billing export · Needs you: permission · servo session resume a";
    assert_eq!(told.look(vec![with_news("a", "1")]), [line]);
    assert_eq!(told.look(vec![with_news("a", "1")]), [""; 0]);
    // A file that could not be read for once does not make old news new.
    assert_eq!(told.look(vec![]), [""; 0]);
    assert_eq!(told.look(vec![with_news("a", "1")]), [""; 0]);
    assert_eq!(told.look(vec![with_news("a", "2")]), [line]);
}

#[test]
fn what_was_there_when_the_terminal_opened_is_not_new() {
    let mut told = Told::default();
    assert_eq!(told.look(vec![with_news("a", "1")]), [""; 0]);
    let untitled = HostRecord {
        title: None,
        ..with_news("b", "1")
    };
    assert_eq!(
        told.look(vec![with_news("a", "1"), untitled]),
        ["b · Needs you: permission · servo session resume b"]
    );
}

#[test]
fn a_session_that_a_surface_shows_or_that_has_no_news_has_no_line() {
    let mut told = Told::default();
    told.look(vec![]);
    let shown = HostRecord {
        surfaces: 1,
        ..with_news("a", "1")
    };
    assert_eq!(
        told.look(vec![shown, host("b", HostState::Working)]),
        [""; 0]
    );
}

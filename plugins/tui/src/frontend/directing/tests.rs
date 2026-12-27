use servo_agent_sdk::FrontendServices as _;
use std::sync::Arc;

use servo_agent_sdk::{DirectLine, Error};

use crate::agents::fake::FakeTree;
use crate::app::{Block, NoteKind};
use crate::opening::tests::{Desk, settled};

async fn ready() -> (Desk, Arc<FakeTree>) {
    let desk = Desk::new();
    desk.shared.replace_slash_commands(Vec::new());
    desk.host.goes_on();
    desk.ready().await;
    let session = Arc::clone(desk.host.session());
    (desk, session)
}

fn took(session: &FakeTree) -> Vec<String> {
    session.took.lock().expect("not poisoned").clone()
}

fn gives_to(session: &FakeTree, agent: DirectLine) {
    *session.directs.lock().expect("not poisoned") = Some(agent);
}

/// The line is the agent's alone: the session gets no prompt, and the transcript says who has
/// it.
#[tokio::test(start_paused = true)]
async fn a_line_that_an_agent_takes_is_not_sent_to_the_session() {
    let (desk, session) = ready().await;
    let agent = DirectLine::new("3", "reviewer", true);
    gives_to(
        &session,
        agent.with_notes(vec!["It may write files.".to_owned()]),
    );
    desk.sends("@reviewer look at the parser");
    desk.shows("Started agent 3 (reviewer)").await;
    desk.shows("@reviewer look at the parser").await;
    desk.shows("It may write files.").await;
    settled().await;
    assert_eq!(took(&session), Vec::<String>::new());
    let app = desk.shared.app();
    assert_eq!(app.input.text(), "");
    assert!(app.line_placed().is_none(), "nothing is left in the dock");
    let last = app.blocks.iter().rev().find_map(|block| match block {
        Block::User { agents, .. } => Some(agents.clone()),
        _ => None,
    });
    assert_eq!(last, Some(vec![std::ops::Range { start: 0, end: 9 }]));
    let said = |block: &Block| {
        matches!(
            block,
            Block::Note {
                kind: NoteKind::Agent,
                ..
            }
        )
    };
    assert_eq!(app.blocks.iter().filter(|block| said(block)).count(), 1);
}

/// It shows while the session decides, and what is sent after it stays after it.
#[tokio::test(start_paused = true)]
async fn a_line_that_is_the_sessions_after_all_goes_ahead_of_those_sent_later() {
    let (desk, session) = ready().await;
    session.sits_on("direct @reviewer and more");
    desk.sends("@reviewer and more");
    desk.until("asked", |_| {
        session
            .heard()
            .iter()
            .any(|heard| heard == "direct @reviewer and more")
    })
    .await;
    desk.shows("@reviewer and more").await;
    desk.sends("then this");
    settled().await;
    assert_eq!(took(&session), Vec::<String>::new(), "neither overtakes");

    session.answers("direct @reviewer and more", Ok(()));
    desk.until("both sent", |_| took(&session).len() == 2).await;
    assert_eq!(took(&session), ["@reviewer and more", "then this"]);
}

/// Only a line that starts with a typed name can be an agent's.
#[tokio::test(start_paused = true)]
async fn the_session_is_not_asked_about_a_line_that_starts_with_no_name() {
    let (desk, session) = ready().await;
    gives_to(&session, DirectLine::new("3", "reviewer", true));
    desk.sends("ask @reviewer about it");
    desk.until("sent", |_| took(&session).len() == 1).await;
    let asked = |heard: &String| heard.starts_with("direct");
    assert!(!session.heard().iter().any(asked));
}

/// A refusal says why, and gives the line back to be changed.
#[tokio::test(start_paused = true)]
async fn a_line_that_no_agent_can_be_given_comes_back() {
    let (desk, session) = ready().await;
    session.sits_on("direct @reviewer look");
    desk.sends("@reviewer look");
    desk.draft_is("").await;
    let why = Error::Other("too many agents are at work".to_owned());
    session.answers("direct @reviewer look", Err(why));
    desk.shows("too many agents are at work").await;
    desk.draft_is("@reviewer look").await;
    assert_eq!(took(&session), Vec::<String>::new());
}

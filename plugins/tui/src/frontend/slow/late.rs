//! What a call that was stuck comes to: said once when it is refused, and in the way of
//! nothing that was asked for meanwhile.

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyModifiers};

use super::desk::Desk;
use super::host::Call;

const WHY: &str = "the log is full";

/// Refuse a `call` that was stuck, and see that the reason is said once and that the
/// surface is still one to type at.
async fn is_refused(call: Call) {
    let desk = Desk::stuck_on(call).await;
    desk.settles().await;
    desk.gates.refuse(call, WHY);
    desk.says_once(WHY).await;
    desk.stays_up(&format!("a refused {call:?}")).await;
}

#[tokio::test(start_paused = true)]
async fn a_prompt_that_is_refused_late_says_why_once() {
    is_refused(Call::Send).await;
}

#[tokio::test(start_paused = true)]
async fn a_steer_that_is_refused_late_says_why_once() {
    is_refused(Call::Steer).await;
}

/// What was said of the files a line names goes with the line: the next one read says it
/// again.
#[tokio::test(start_paused = true)]
async fn a_skill_the_turn_would_not_take_says_why_once_and_leaves_nothing_behind() {
    let desk = Desk::in_a_turn().await;
    desk.gates.hold(Call::Steer);
    let line = "follow /okf here with @missing.txt";
    desk.sends(line);
    desk.settles().await;
    let handed = desk.shared.app().handed.clone();
    let handed: Vec<&str> = handed.iter().map(|held| &*held.draft.text).collect();
    assert_eq!(handed, [line], "it waits in the dock");
    desk.gates.refuse(Call::Steer, WHY);
    desk.says_once(WHY).await;

    let mut app = desk.shared.app();
    assert!(app.handed.is_empty());
    assert!(app.take_mention_notes(line).is_empty());
}

#[tokio::test(start_paused = true)]
async fn an_interrupt_that_is_refused_late_says_why_once() {
    is_refused(Call::Interrupt).await;
}

#[tokio::test(start_paused = true)]
async fn a_shell_command_that_is_refused_late_says_why_once() {
    is_refused(Call::Shell).await;
}

#[tokio::test(start_paused = true)]
async fn an_approval_that_is_refused_late_says_why_once() {
    is_refused(Call::Approval).await;
}

#[tokio::test(start_paused = true)]
async fn an_answer_that_is_refused_late_says_why_once() {
    is_refused(Call::Question).await;
}

#[tokio::test(start_paused = true)]
async fn a_permission_that_is_refused_late_says_why_once() {
    is_refused(Call::Permission).await;
}

#[tokio::test(start_paused = true)]
async fn a_permission_mode_that_is_refused_late_says_why_once() {
    is_refused(Call::PermissionMode).await;
}

#[tokio::test(start_paused = true)]
async fn stopping_jobs_when_it_is_refused_late_says_why_once() {
    is_refused(Call::StopJobs).await;
}

#[tokio::test(start_paused = true)]
async fn a_command_that_is_refused_late_says_why_once() {
    is_refused(Call::Command).await;
}

#[tokio::test(start_paused = true)]
async fn placing_a_session_when_it_is_refused_late_says_why_once() {
    is_refused(Call::Place).await;
}

#[tokio::test(start_paused = true)]
async fn opening_another_session_when_it_is_refused_late_says_why_once() {
    is_refused(Call::Open).await;
}

#[tokio::test(start_paused = true)]
async fn closing_the_previous_session_when_it_is_refused_late_says_why_once() {
    is_refused(Call::Close).await;
}

/// The line still runs, for this session only.
#[tokio::test(start_paused = true)]
async fn an_answer_that_could_not_be_kept_for_good_says_why_once() {
    let desk = Desk::stuck_on(Call::ConfigWrite).await;
    desk.settles().await;
    desk.gates.refuse(Call::ConfigWrite, WHY);
    desk.says_once(WHY).await;
    let did = desk.host.did();
    assert!(
        did.len() == 2 && did[1].starts_with("perm_1 Session("),
        "{did:?}"
    );
}

/// One that is steered while another is out waits for nothing the person can see, and
/// neither is lost or goes twice.
#[tokio::test(start_paused = true)]
async fn a_second_steer_goes_as_well() {
    let desk = Desk::stuck_on(Call::Steer).await;
    desk.sends("then the docs");
    desk.settles().await;

    desk.gates.let_go(Call::Steer);
    desk.until("both", |desk| desk.host.did().len() >= 3).await;
    desk.settles().await;
    let mut did = desk.host.did();
    did.sort();
    assert_eq!(
        did,
        ["send fix it", "steer then the docs", "steer use tabs"]
    );
}

#[tokio::test(start_paused = true)]
async fn a_prompt_sent_while_a_command_works_goes_once_it_is_done() {
    let desk = Desk::stuck_on(Call::Command).await;
    desk.sends("fix it");
    desk.settles().await;
    assert!(desk.host.did().is_empty(), "{:?}", desk.host.did());

    desk.gates.let_go(Call::Command);
    desk.until("the prompt", |desk| !desk.host.did().is_empty())
        .await;
    desk.settles().await;
    assert_eq!(desk.host.did(), ["send fix it"]);
}

/// A session that is still being put away would lose the end of its log to a process that
/// is gone.
#[tokio::test(start_paused = true)]
async fn leaving_waits_for_the_previous_session_to_close() {
    let desk = Desk::stuck_on(Call::Close).await;
    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('c'));
    desk.settles().await;
    assert!(!desk.has_ended());

    desk.gates.let_go(Call::Close);
    let host = Arc::clone(&desk.host);
    assert_eq!(desk.ends().await, 0);
    let mut did = host.did();
    did.sort();
    assert_eq!(did, ["close session-0", "close session-1"]);
}

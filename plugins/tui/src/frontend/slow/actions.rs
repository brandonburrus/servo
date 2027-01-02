//! One test for each [`Action`]: what it asks of the harness, stuck.

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyModifiers};
use futures::{FutureExt, StreamExt};
use servo_agent_plugin_sdk::{AgentState, Dictation, FrontendServices, Recording, Result};

use super::command::DONE;
use super::desk::Desk;
use super::host::Call;
use crate::agents::fake::agent;
use crate::app::Action;
use crate::clipboard::Copied;

/// The test that keeps what `action` asks for stuck. An action added without a row, and a
/// row without its test, do not compile.
const _: fn(&Action) -> fn() = |action| match action {
    Action::None => a_key_is_drawn_and_frames_come,
    Action::Send(_) => a_prompt_does_not_hold_the_surface,
    Action::Steer(_) => a_steer_does_not_hold_the_surface,
    Action::Shell(_) => a_shell_command_does_not_hold_the_surface,
    Action::Slash(_) | Action::Inspect(_) | Action::OpenWaiting => {
        a_command_does_not_hold_the_surface
    }
    Action::InlineSkills { .. } => a_skill_named_in_a_prompt_does_not_hold_the_surface,
    Action::Cancel => cancelling_a_command_does_not_hold_the_surface,
    // The terminal is the editor's while it runs, so this is the one that has to hold the
    // surface: a frame would be drawn over the editor, and a key would be taken from it.
    Action::Edit | Action::Open(_) => || (),
    // The process stands still, and the surface with it.
    Action::Suspend => || (),
    // A task of its own opens it.
    Action::OpenPicture(_) => || (),
    Action::Interrupt => an_interrupt_does_not_hold_the_surface,
    Action::Dictate => a_recording_that_says_nothing_does_not_hold_the_surface,
    Action::Quit => leaving_does_not_hold_the_surface,
    Action::Detach => a_message_on_its_way_is_taken_before_the_session_is_left_running,
    Action::Resolve(..) => an_approval_does_not_hold_the_surface,
    Action::ResolveQuestion(..) => an_answer_does_not_hold_the_surface,
    Action::ResolvePermission(..) => a_permission_does_not_hold_the_surface,
    Action::ResolveGrant(..) => a_grant_does_not_hold_the_surface,
    Action::CyclePermissions => a_permission_mode_does_not_hold_the_surface,
    Action::ForceStop => stopping_jobs_does_not_hold_the_surface,
    Action::Agents(_) => stopping_an_agent_does_not_hold_the_surface,
    Action::Queue(_) => a_message_that_waits_does_not_hold_the_surface,
    Action::Copy(_) => a_copy_does_not_hold_the_surface,
    Action::PressWidget { .. } => a_button_does_not_hold_the_surface,
    Action::ShowSessions => the_list_of_sessions_does_not_hold_the_surface,
    Action::Sessions(_) => what_is_asked_of_a_session_does_not_hold_the_surface,
};

/// The check these tests rest on: with nothing stuck it finds a key drawn and frames.
#[tokio::test(start_paused = true)]
async fn a_key_is_drawn_and_frames_come() {
    let desk = Desk::open().await;
    desk.stays_up("nothing").await;
    desk.keeps_what_was_typed();
}

/// The same with a real clock and threads.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_is_drawn_and_frames_come_on_threads() {
    let desk = Desk::on_threads().await;
    desk.stays_up("nothing").await;
    desk.keeps_what_was_typed();
}

/// And with nobody drawing it says so.
#[tokio::test(start_paused = true)]
#[should_panic(expected = "a loop that is gone holds the surface: 0 frames came")]
async fn a_surface_that_stopped_is_caught() {
    let desk = Desk::open().await;
    desk.breaks_down();
    desk.stays_up("a loop that is gone").await;
}

#[tokio::test(start_paused = true)]
async fn a_prompt_does_not_hold_the_surface() {
    let desk = Desk::stuck_on(Call::Send).await;
    desk.stays_up_during(Call::Send).await;

    desk.gates.let_go(Call::Send);
    desk.lands_once("fix it").await;
    assert_eq!(desk.host.did(), ["send fix it"]);
}

#[tokio::test(start_paused = true)]
async fn a_steer_does_not_hold_the_surface() {
    let desk = Desk::stuck_on(Call::Steer).await;
    desk.stays_up_during(Call::Steer).await;

    desk.gates.let_go(Call::Steer);
    desk.lands_once("use tabs").await;
    assert_eq!(desk.host.did(), ["send fix it", "steer use tabs"]);
}

#[tokio::test(start_paused = true)]
async fn a_command_does_not_hold_the_surface() {
    let desk = Desk::stuck_on(Call::Command).await;
    desk.stays_up_during(Call::Command).await;

    desk.gates.let_go(Call::Command);
    desk.lands_once(DONE).await;
    assert_eq!(desk.gates.made(Call::Command), 1);
}

/// It is told to stop and has not: it stands where nothing can stop it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_a_command_does_not_hold_the_surface() {
    let desk = Desk::on_threads().await;
    desk.gates.hold(Call::Command);
    desk.sends("/grind");
    desk.until_stuck(Call::Command).await;
    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('c'));
    desk.stays_up_during(Call::Command).await;

    desk.gates.let_go(Call::Command);
    desk.lands_once(DONE).await;
}

/// A source that listens and never says a word, nor ends once it is told to stop.
struct Mute;

impl Dictation for Mute {
    fn id(&self) -> &str {
        "mute"
    }

    fn start(&self) -> Result<Recording> {
        Ok(Recording::new(futures::stream::pending().boxed(), || ()))
    }
}

#[tokio::test(start_paused = true)]
async fn a_recording_that_says_nothing_does_not_hold_the_surface() {
    let desk = Desk::open().await;
    desk.shared.replace_dictations(vec![Arc::new(Mute)]);
    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('t'));
    desk.stays_up("a recording").await;
    desk.keeps_what_was_typed();
}

#[tokio::test(start_paused = true)]
async fn a_skill_named_in_a_prompt_does_not_hold_the_surface() {
    let desk = Desk::open().await;
    desk.gates.hold(Call::Send);
    desk.sends("follow /okf here");
    desk.stays_up_during(Call::Send).await;

    desk.gates.let_go(Call::Send);
    desk.does_once(&["send follow /okf here"]).await;
}

#[tokio::test(start_paused = true)]
async fn a_shell_command_does_not_hold_the_surface() {
    let desk = Desk::stuck_on(Call::Shell).await;
    desk.stays_up_during(Call::Shell).await;

    desk.gates.let_go(Call::Shell);
    desk.lands_once("make all").await;
    assert_eq!(desk.host.did(), ["run make all"]);
}

#[tokio::test(start_paused = true)]
async fn an_interrupt_does_not_hold_the_surface() {
    let desk = Desk::stuck_on(Call::Interrupt).await;
    desk.stays_up_during(Call::Interrupt).await;

    desk.gates.let_go(Call::Interrupt);
    desk.does_once(&["send fix it", "interrupt"]).await;
    assert!(!desk.shared.app().status.busy(), "{}", desk.screen());
}

#[tokio::test(start_paused = true)]
async fn leaving_does_not_hold_the_surface() {
    let desk = Desk::stuck_on(Call::Outcome).await;
    desk.stays_up_during(Call::Outcome).await;

    desk.gates.let_go(Call::Outcome);
    let host = Arc::clone(&desk.host);
    assert_eq!(desk.ends().await, 0);
    assert_eq!(host.did(), ["close session-0"]);
}

/// Nor is the person held up by a session that never takes it.
#[tokio::test(start_paused = true)]
async fn a_message_on_its_way_is_taken_before_the_session_is_left_running() {
    for (call, takes) in [(Call::Send, true), (Call::Place, true), (Call::Send, false)] {
        let desk = Desk::stuck_on(call).await;
        desk.session().tree.in_its_own_process(1, false);
        desk.settles().await;
        desk.sends("/detach");
        desk.settles().await;
        assert!(!desk.has_ended(), "{call:?}: it is still on its way");
        if takes {
            desk.gates.let_go(call);
        }
        let host = Arc::clone(&desk.host);
        assert_eq!(desk.ends().await, 0);
        let did = host.did();
        match takes {
            true => assert_eq!(did, ["send fix it", "leave session-0"], "{call:?}"),
            false => assert_eq!(did, ["leave session-0"], "{call:?}"),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn an_approval_does_not_hold_the_surface() {
    let desk = Desk::stuck_on(Call::Approval).await;
    desk.stays_up_during(Call::Approval).await;

    desk.gates.let_go(Call::Approval);
    desk.does_once(&["send fix it", "apr_1 deny"]).await;
}

#[tokio::test(start_paused = true)]
async fn an_answer_does_not_hold_the_surface() {
    let desk = Desk::stuck_on(Call::Question).await;
    desk.stays_up_during(Call::Question).await;

    desk.gates.let_go(Call::Question);
    desk.does_once(&["send fix it", "q_1 Answered(\"8080\")"])
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_permission_does_not_hold_the_surface() {
    let desk = Desk::stuck_on(Call::Permission).await;
    desk.stays_up_during(Call::Permission).await;

    desk.gates.let_go(Call::Permission);
    desk.does_once(&["send fix it", "perm_1 Deny { reason: None, keyed: [] }"])
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_grant_does_not_hold_the_surface() {
    let desk = Desk::stuck_on(Call::Grant).await;
    desk.stays_up_during(Call::Grant).await;

    desk.gates.let_go(Call::Grant);
    desk.does_once(&["grant_1 deny"]).await;
}

#[tokio::test(start_paused = true)]
async fn a_permission_mode_does_not_hold_the_surface() {
    let desk = Desk::stuck_on(Call::PermissionMode).await;
    desk.stays_up_during(Call::PermissionMode).await;

    desk.gates.let_go(Call::PermissionMode);
    desk.lands_once("Auto  \\ Enter").await;
    assert_eq!(desk.host.did(), ["mode auto"]);
}

#[tokio::test(start_paused = true)]
async fn stopping_jobs_does_not_hold_the_surface() {
    let desk = Desk::stuck_on(Call::StopJobs).await;
    desk.stays_up_during(Call::StopJobs).await;

    desk.gates.let_go(Call::StopJobs);
    desk.does_once(&["stop jobs"]).await;
    assert_eq!(desk.shared.app().background_jobs, 0);
}

/// What is typed goes to the field of the agent that is open, which the screen of the
/// agents has in place of the prompt.
#[tokio::test(start_paused = true)]
async fn stopping_an_agent_does_not_hold_the_surface() {
    let desk = Desk::open().await;
    let scout = desk
        .session()
        .tree
        .add(agent("1", "scout", AgentState::Running));
    scout.stops.send_replace(false);
    desk.sends("/agents");
    desk.shows("scout").await;
    desk.press(KeyCode::Char('x'));
    desk.shows("Stop scout?").await;
    desk.press(KeyCode::Down);
    desk.press(KeyCode::Enter);
    desk.shows("Stopping scout").await;
    desk.press(KeyCode::Enter);
    desk.shows("the task of scout").await;
    desk.press(KeyCode::Enter);
    desk.stays_up("an agent that does not stop").await;

    scout.stops.send_replace(true);
    desk.shows("Stopped scout").await;
}

#[tokio::test(start_paused = true)]
async fn a_message_that_waits_does_not_hold_the_surface() {
    let desk = Desk::stuck_on(Call::Queue).await;
    desk.stays_up_during(Call::Queue).await;

    desk.gates.let_go(Call::Queue);
    desk.says_once("Editing queued message").await;
    assert_eq!(desk.host.did(), ["send fix it", "take queue_1"]);
    desk.press(KeyCode::Esc);
    desk.settles().await;
    desk.keeps_what_was_typed();
}

#[tokio::test(start_paused = true)]
async fn a_copy_does_not_hold_the_surface() {
    let desk = Desk::open().await;
    let (copied, copying) = tokio::sync::oneshot::channel();
    *desk.shared.copying.lock().unwrap() =
        Some(async move { copying.await.expect("the test copies") }.boxed());
    desk.shared.app().float("/btw why");
    desk.shared.app().landed(Ok("because".to_owned()));
    desk.press(KeyCode::Char('c'));
    desk.press(KeyCode::Esc);
    desk.stays_up("a stuck clipboard").await;

    copied.send(Ok(Copied::Tool("pbcopy"))).unwrap();
    desk.lands_once("Copied the answer").await;
}

/// The screen is up and searches, though neither list has come.
#[tokio::test(start_paused = true)]
async fn the_list_of_sessions_does_not_hold_the_surface() {
    let desk = Desk::open().await;
    desk.gates.hold(Call::Library);
    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('g'));
    desk.press(KeyCode::Char('/'));
    desk.stays_up_during(Call::Library).await;

    desk.gates.let_go(Call::Library);
    desk.press(KeyCode::Esc);
    desk.press(KeyCode::Esc);
    desk.until("the session", |desk| desk.shared.app().sessions.is_none())
        .await;
}

#[tokio::test(start_paused = true)]
async fn what_is_asked_of_a_session_does_not_hold_the_surface() {
    let desk = Desk::open().await;
    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('g'));
    desk.shows("Rate limiter").await;
    desk.gates.hold(Call::StopSession);
    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('x'));
    desk.shows("Stop Rate limiter?").await;
    desk.press(KeyCode::Enter);
    desk.press(KeyCode::Char('/'));
    desk.stays_up_during(Call::StopSession).await;
    desk.gates.let_go(Call::StopSession);
    desk.shows("Rate limiter was stopped").await;

    // Neither does the one that is opened, though no other can be asked for until it is.
    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('c'));
    desk.gates.hold(Call::Open);
    desk.press(KeyCode::Enter);
    desk.until_stuck(Call::Open).await;
    desk.shows("Opening Rate limiter").await;
    let frames = desk.shared.drawn().len();
    desk.until("more frames", |desk| desk.shared.drawn().len() > frames + 3)
        .await;
    desk.gates.let_go(Call::Open);
    desk.until("the session", |desk| desk.shared.app().sessions.is_none())
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_button_does_not_hold_the_surface() {
    let desk = Desk::stuck_on(Call::Widget).await;
    desk.stays_up_during(Call::Widget).await;

    desk.gates.let_go(Call::Widget);
    desk.lands_once("staging: Asked again").await;
    assert_eq!(desk.host.did(), ["press again of staging"]);
}

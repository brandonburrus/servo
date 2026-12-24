//! One test for each [`Action`]: what it asks of the harness, stuck.

use crossterm::event::KeyCode;
use servo_agent_sdk::AgentState;

use super::desk::Desk;
use super::host::Call;
use crate::agents::fake::agent;
use crate::app::Action;

/// The test that keeps what `action` asks for stuck. An action added without a row does not
/// compile.
const _: fn(&Action) -> fn() = |action| match action {
    Action::None => a_key_is_drawn_and_frames_come,
    Action::Send(_) => a_prompt_does_not_hold_the_surface,
    Action::Agents(_) => stopping_an_agent_does_not_hold_the_surface,
    // The loop waits for these where they are asked for, so that a test of one would fail.
    Action::Steer(_)
    | Action::Slash(_)
    | Action::InlineSkills { .. }
    | Action::Shell(_)
    | Action::Interrupt
    | Action::Quit
    | Action::Resolve(..)
    | Action::ResolveQuestion(..)
    | Action::ResolvePermission(..)
    | Action::CyclePermissions
    | Action::ForceStop => || (),
    // The terminal is the editor's while it runs, so this is the one that has to hold the
    // surface: a frame would be drawn over the editor, and a key would be taken from it.
    Action::Edit => || (),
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
    desk.press(KeyCode::Enter);
    desk.shows("Stopping agent 1").await;
    desk.press(KeyCode::Enter);
    desk.stays_up("an agent that does not stop").await;

    scout.stops.send_replace(true);
    desk.shows("Agent 1 was stopped").await;
}

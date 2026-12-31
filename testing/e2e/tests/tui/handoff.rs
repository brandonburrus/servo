//! `/handoff` with a scripted model: what it writes waits in the prompt, and what the person
//! makes of it starts another session, or an agent.

use servo_agent_e2e::common::agents::says;

use super::*;

const ASKED: &str = "Next: the refund page";

struct Desk {
    workspace: Workspace,
    mock: Mock,
}

impl Desk {
    fn new(replies: Vec<Reply>) -> Self {
        let desk = Self {
            workspace: Workspace::repo(),
            mock: Mock::start(replies),
        };
        desk.workspace.succeeds(&desk.mock, &["trust", "grant"]);
        desk
    }

    fn open(&self) -> Surface {
        let (project, home) = (&self.workspace.project, &self.workspace.home);
        let mut surface = Surface::start_env("servo", project, home, &[], &self.mock, |command| {
            command.env("SERVO_HOME", home);
        });
        surface.wait_until_ready();
        surface
    }

    fn leave(&self, mut surface: Surface) {
        surface.wait_until_idle();
        surface.type_at("/quit\r");
        assert_eq!(surface.wait_for_exit(), 0);
        let failures = self.mock.failures();
        assert!(failures.is_empty(), "{failures:?}");
    }
}

/// The new session has the message as it was sent and nothing else of the one before it, and
/// each names the other.
#[test]
fn a_handoff_is_edited_and_starts_a_session_that_knows_only_that() {
    let mut fresh = to("Build the refund page", says("I read it."));
    fresh.assert.body_not = Some("Plan the shop".to_owned());
    let desk = Desk::new(vec![
        says("The plan has two pages."),
        to(ASKED, says("Build the refund page from the plan.")),
        fresh,
    ]);
    let mut surface = desk.open();
    surface.type_at("Plan the shop\r");
    surface.wait_for("The plan has two pages.");
    surface.wait_until_idle();
    surface.type_at("/handoff the refund page\r");
    surface.wait_for("Build the refund page from the plan.");
    // The cursor is at the start, where reading begins.
    surface.type_at("\u{1b}[F Test it too.");
    surface.wait_for("from the plan. Test it too.");
    assert_eq!(desk.mock.received(), 2, "nothing is sent before Enter");
    surface.press_until_gone("\r", "Hand off to");
    surface.wait_for("I read it.");
    surface.wait_until_idle();
    let screen = surface.screen.text();
    assert!(!screen.contains("The plan has two pages."), "{screen}");
    assert!(screen.contains("from the plan. Test it too."), "{screen}");

    surface.type_at("/inspect\r");
    surface.wait_for("Whole session");
    surface.type_at("\u{1b}[H\r");
    surface.wait_for("Slowest steps");
    surface.type_at("\u{1b}[F");
    surface.wait_for("Handed off from");
    surface.press_until_gone("\u{1b}", "Whole session");
    surface.type_at("/sessions\r");
    surface.wait_for("Handed off to \"Build the refund page");
    surface.wait_for("Handed off from \"Plan the shop\"");
    surface.press_until_gone("\u{1b}", "to search");
    desk.leave(surface);
}

/// Backing out leaves the session as it was, and the model never hears of it.
#[test]
fn a_handoff_that_is_dropped_changes_nothing() {
    let mut on = to("go on", says("Going on."));
    on.assert.body_not = Some("refund page".to_owned());
    let desk = Desk::new(vec![
        says("The plan has two pages."),
        to(ASKED, says("Build the page.")),
        on,
    ]);
    let mut surface = desk.open();
    surface.type_at("Plan the shop\r");
    surface.wait_for("The plan has two pages.");
    surface.wait_until_idle();
    surface.type_at("/handoff the refund page\r");
    surface.wait_for("Build the page.");
    surface.type_at("\u{1b}");
    surface.wait_until_gone("Build the page.");
    surface.type_at("go on\r");
    surface.wait_for("Going on.");
    desk.leave(surface);
}

/// An agent gets the message as its task, and the person stays where they are.
#[test]
fn a_handoff_to_an_agent_is_its_task() {
    let desk = Desk::new(vec![
        says("The plan has two pages."),
        to(ASKED, says("Look at the refund page.")),
        to("Look at the refund page.", says("It is fine.")),
        to("It is fine.", says("The agent found nothing.")),
    ]);
    let agents = desk.workspace.home.join("agents");
    std::fs::create_dir_all(&agents).expect("a folder");
    std::fs::write(
        agents.join("reviewer.md"),
        "---\nname: reviewer\ndescription: Reads code\n---\nRead with care.\n",
    )
    .expect("an agent");
    let mut surface = desk.open();
    surface.type_at("Plan the shop\r");
    surface.wait_for("The plan has two pages.");
    surface.wait_until_idle();
    surface.type_at("/handoff @reviewer the refund page\r");
    surface.wait_for("Look at the refund page.");
    surface.wait_for("reviewer");
    surface.press_until_gone("\r", "Hand off to");
    surface.wait_for("The agent found nothing.");
    let screen = surface.screen.text();
    assert!(screen.contains("Started agent 1 (reviewer)"), "{screen}");
    desk.leave(surface);
}

//! `/goal` with a scripted model that stops too early: Servo goes on with it until a second
//! model has seen that the goal is met.

use servo_agent_e2e::common::agents::{runs, says};

use super::*;

const CLAIM: &str = "\"claim\"";
const CAUSE: &str = "Servo activated from the goal: it is still open";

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

    fn open(&self, args: &[&str]) -> Surface {
        let (project, home) = (&self.workspace.project, &self.workspace.home);
        let mut surface = Surface::start_env("servo", project, home, args, &self.mock, |command| {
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

/// What the second model answers.
fn judges(met: bool, reason: &str) -> Reply {
    let verdict = serde_json::json!({ "met": met, "reason": reason });
    to(CLAIM, says(&verdict.to_string()))
}

/// The model stops half way and is started again. Its first claim is refused, the second holds,
/// and then nothing starts another turn.
#[test]
fn a_goal_goes_on_until_a_second_model_says_that_it_is_met() {
    let desk = Desk::new(vec![
        says("I looked at the project."),
        runs("goal done 'the note is written'"),
        runs("echo yes > note.txt"),
        runs("goal done 'note.txt says yes'"),
        says("The note is there."),
        judges(false, "No command wrote note.txt"),
        judges(true, "note.txt was written"),
    ]);
    let mut surface = desk.open(&[]);
    surface.type_at("/goal note.txt says yes\r");
    surface.wait_for("Goal set. Servo goes on until it is met");
    let screen = surface.screen.text();
    let sent = screen.find("/goal note.txt says yes").expect("the message");
    let set = screen.find("Goal set.").expect("the line");
    assert!(sent < set, "the message stands first:\n{screen}");
    surface.wait_for(CAUSE);
    surface.wait_for("Goal not met: No command wrote note.txt");
    surface.wait_for("Goal met in 2 turns");
    surface.wait_for("note.txt was written");
    surface.wait_for("The note is there.");
    surface.wait_until_idle();
    assert!(!surface.screen.text().contains("Goal: "), "it is over");

    let requests = desk.mock.requests();
    let (_, told) = last_message(&requests[0]);
    assert!(told.contains("goal done"), "{told}");
    let judged = desk.mock.requests_to(CLAIM);
    assert_eq!(judged.len(), 2);
    let (_, seen) = last_message(&judged[1]);
    assert!(seen.contains("echo yes > note.txt"), "{seen}");
    desk.leave(surface);
}

/// The form sets a check and the limits. The check decides before any model is asked, and at
/// the limit Servo asks whether to go on.
#[test]
fn a_filled_in_goal_is_checked_and_stops_at_its_limit() {
    let desk = Desk::new(vec![
        runs("goal done 'it is all there'"),
        says("Something is missing."),
        says("I can't find it."),
    ]);
    let mut surface = desk.open(&[]);
    surface.type_at("/goal\r");
    surface.wait_for("Turns at most");
    surface.type_at("note.txt is there\r");
    surface.type_at("test -e note.txt\r");
    surface.type_at("\r");
    surface.type_at("\x7f\x7f1");
    // It starts nothing until the form has been up long enough to be read.
    surface.settle(Duration::from_millis(700));
    surface.type_at("\r");
    surface.wait_for("Goal not met: test -e note.txt ended with");
    surface.wait_for("Goal: Needs input");
    surface.wait_for("The goal has used 1 turn, its limit");
    surface.settle(Duration::from_millis(700));
    surface.mark("\x1b[B", "End the goal");
    surface.type_at("\r");
    surface.wait_for("Goal ended. What was done stays");
    assert!(
        desk.mock.requests_to(CLAIM).is_empty(),
        "no model was asked"
    );
    desk.leave(surface);
}

/// Turned off, it leaves nothing behind.
#[test]
fn a_session_with_the_plugin_disabled_has_no_goals() {
    let desk = Desk::new(vec![runs("goal show"), says("There is none.")]);
    let mut surface = desk.open(&["-c", "goals.disabled=true"]);
    surface.type_at("look for a goal\r");
    surface.wait_for("There is none.");
    surface.wait_until_idle();
    surface.type_at("/goal be good\r");
    surface.wait_for("there is no /goal");
    let requests = desk.mock.requests();
    assert!(
        requests[1].to_string().contains("goal: command not found"),
        "{}",
        requests[1]
    );
    desk.leave(surface);
}

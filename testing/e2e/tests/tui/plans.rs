//! `/plan` with a scripted model: the project can't change until the plan is approved on its
//! screen, and then its tasks are followed to the end.

use servo_agent_e2e::common::agents::{runs, says};

use super::*;

const PROPOSE: &str = r#"cat > "$SESSION/plan/1/plan.md" <<'END'
---
title: Greet in two languages
tasks:
  - Write the greeting
  - Translate it
---

It says hello to everybody.
END
plan propose"#;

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
        desk.workspace.write(".gitignore", "build/\n");
        desk.workspace.write("build/old", "old\n");
        desk.workspace.git(&["add", ".gitignore"]);
        desk.workspace.git(&["commit", "--quiet", "-m", "ignore"]);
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

    /// The one session that was started.
    fn session(&self) -> String {
        let stored = std::fs::read_dir(self.workspace.home.join("sessions")).expect("sessions");
        let mut found = stored.map(|entry| entry.expect("an entry"));
        let session = found.find(|entry| entry.path().join("meta.json").is_file());
        let name = session.expect("a session").file_name();
        name.into_string().expect("an id")
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.workspace.project.join(path)).expect("a file")
    }

    fn leave(&self, mut surface: Surface) {
        surface.wait_until_idle();
        surface.type_at("/quit\r");
        assert_eq!(surface.wait_for_exit(), 0);
        let failures = self.mock.failures();
        assert!(failures.is_empty(), "{failures:?}");
    }
}

#[test]
fn a_plan_holds_the_project_until_it_is_approved_with_notes() {
    let look = "echo changed > README; echo \"readme $?\"; echo new > planted; echo \"planted $?\"
        git commit --allow-empty -qm x; echo \"commit $?\"
        echo out > build/new; echo \"build $?\"; echo note > \"$SESSION/scratch/note\"; echo \"note $?\"";
    let desk = Desk::new(vec![
        runs(look),
        runs(PROPOSE),
        says("Read it, please."),
        runs("echo hello > greeting && plan done 1"),
        runs("plan fail 2 'no dictionary'"),
        says("It greets."),
    ]);
    let mut surface = desk.open(&[]);
    surface.type_at("/plan greet people\r");
    surface.wait_for("Plan mode: Creating a plan with tasks for you to review");
    surface.wait_for("Type while you read");
    surface.wait_for("Translate it");
    // It can wait, and what was written for it is kept.
    surface.settle(Duration::from_millis(700));
    surface.type_at("Say it politely");
    surface.wait_for("Say it politely");
    surface.type_at("\x1b");
    surface.wait_for("A plan waits for your answer");
    surface.type_at("\x19");
    surface.wait_for("Say it politely");
    surface.settle(Duration::from_millis(700));
    surface.type_at("\r");
    surface.wait_for("Approve with notes");
    // With notes nothing is marked, so a second Enter alone approves nothing.
    surface.settle(Duration::from_millis(700));
    surface.type_at("\r");
    surface.settle(Duration::from_millis(300));
    assert_eq!(desk.mock.received(), 3, "nothing was approved");
    surface.mark("\x1b[B", "Approve with notes");
    surface.type_at("\r");
    surface.wait_for("Plan completed");
    surface.wait_for("It greets.");

    let requests = desk.mock.requests();
    let (_, seen) = last_message(&requests[1]);
    assert!(
        seen.contains("build 0") && seen.contains("note 0"),
        "{seen}"
    );
    if servo_agent_e2e::common::harness::has_sandbox() {
        for held in ["readme 0", "planted 0", "commit 0"] {
            assert!(!seen.contains(held), "{held}: {seen}");
        }
        assert_eq!(desk.read("README"), "hello\n");
    }
    let approved = requests[3].to_string();
    assert!(approved.contains("Say it politely"), "{approved}");
    assert_eq!(desk.read("greeting"), "hello\n");
    desk.leave(surface);
}

/// A plan waits as long as it takes, and the project is held as long as the plugin is there.
#[test]
fn a_plan_that_waits_is_there_after_a_resume_and_gone_with_the_plugin() {
    let desk = Desk::new(vec![
        runs(PROPOSE),
        says("Read it, please."),
        runs("echo early > README; echo \"readme $?\""),
        says("I looked again."),
        runs("echo free > README; echo \"readme $?\""),
        says("It is done."),
    ]);
    let mut surface = desk.open(&[]);
    surface.type_at("/plan greet people\r");
    surface.wait_for("Type while you read");
    surface.settle(Duration::from_millis(700));
    surface.type_at("\x1b");
    surface.wait_for("A plan waits for your answer");
    surface.wait_until_idle();
    surface.type_at("/quit\r");
    surface.wait_for_exit();

    let id = desk.session();
    let mut surface = desk.open(&["--resume", &id]);
    surface.wait_for("A plan waits for your answer");
    surface.wait_until_idle();
    surface.type_at("look again\r");
    surface.wait_for("I looked again.");
    if servo_agent_e2e::common::harness::has_sandbox() {
        assert_eq!(desk.read("README"), "hello\n");
    }
    surface.wait_until_idle();
    surface.type_at("/quit\r");
    surface.wait_for_exit();

    let mut surface = desk.open(&["--resume", &id, "-c", "plan.disabled=true"]);
    surface.wait_for("so they can change it again");
    surface.wait_until_idle();
    surface.type_at("do it\r");
    surface.wait_for("It is done.");
    assert_eq!(desk.read("README"), "free\n");
    desk.leave(surface);
}

/// The new session has the plan, its files, and its tasks, and the first one doesn't work on it.
#[test]
fn a_plan_is_handed_off_to_a_new_session() {
    let desk = Desk::new(vec![
        runs(PROPOSE),
        says("Read it, please."),
        runs("cat \"$SESSION/plan/1/plan.md\"; plan done 1 2"),
        says("It greets."),
    ]);
    let mut surface = desk.open(&[]);
    surface.type_at("/plan greet people\r");
    surface.wait_for("Type while you read");
    surface.settle(Duration::from_millis(700));
    surface.type_at("\r");
    surface.wait_for("Approve and hand off");
    surface.settle(Duration::from_millis(700));
    surface.mark("\x1b[B", "Approve and hand off");
    surface.type_at("\r");
    surface.wait_for("Plan completed");
    surface.wait_for("It greets.");
    let requests = desk.mock.requests();
    let handed = requests[2].to_string();
    assert!(handed.contains("handed it to you"), "{handed}");
    assert!(!handed.contains("greet people"), "nothing else came along");
    let (_, read) = last_message(&requests[3]);
    assert!(read.contains("It says hello to everybody."), "{read}");
    desk.leave(surface);
}

/// Turned off, it leaves nothing behind.
#[test]
fn a_session_with_the_plugin_disabled_has_no_plans() {
    let desk = Desk::new(vec![runs("plan start 'to look'"), says("There is none.")]);
    let mut surface = desk.open(&["-c", "plan.disabled=true"]);
    surface.type_at("look first\r");
    surface.wait_for("There is none.");
    surface.wait_until_idle();
    surface.type_at("/plan greet people\r");
    surface.wait_for("there is no /plan");
    let requests = desk.mock.requests();
    assert!(
        requests[1].to_string().contains("plan: command not found"),
        "{}",
        requests[1]
    );
    desk.leave(surface);
}

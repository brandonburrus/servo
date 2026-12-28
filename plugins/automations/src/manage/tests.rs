use super::*;
use crate::desk::tests::{Office, clock};
use servo_agent_sdk::{RunState, RunStatus};

const NOW: &str = "2026-12-28T08:00";

fn file(cron: &str, task: &str) -> String {
    format!(
        "---\ndescription: Read the news\ncwd: ~/news\non:\n  - cron: \"{cron}\"\n---\n{task}\n"
    )
}

struct Owner {
    office: Office,
    automations: Automations,
}

impl Owner {
    fn new() -> Self {
        let office = Office::new();
        let automations = Automations {
            desk: office.desk.clone(),
        };
        Self {
            office,
            automations,
        }
    }

    async fn propose(&self, text: String) -> Proposal {
        let proposal = self.automations.propose("news", text, &clock(NOW)).await;
        proposal.expect("a proposal")
    }

    async fn turn_on(&self, text: String) -> String {
        let proposal = self.propose(text).await;
        let next = self.automations.turn_on(&proposal, &clock(NOW)).await;
        next.expect("turned on")
    }

    async fn stands(&self) -> Standing {
        let listed = self.automations.one("news", &clock(NOW)).await;
        listed.expect("listed").standing
    }

    fn has_service(&self) -> bool {
        *self.office.host.service.lock().expect("service")
    }
}

#[tokio::test]
async fn the_first_one_brings_the_service_and_the_last_takes_it_away() {
    let owner = Owner::new();
    let proposal = owner.propose(file("0 9 * * *", "Read it.")).await;
    let page = proposal.plain();
    assert!(
        page.starts_with("Proposed automation › news\nRead the news\n"),
        "{page}"
    );
    assert!(page.contains("This is your first automation."), "{page}");
    assert!(!page.contains("What is different"), "{page}");
    let next = owner.automations.turn_on(&proposal, &clock(NOW)).await;
    assert_eq!(next.as_deref(), Ok("today at 09:00"));
    assert!(owner.has_service());
    assert!(owner.automations.any_on().expect("a state"));

    assert_eq!(owner.automations.turn_off("news").await, Ok(true));
    assert!(!owner.has_service());
    assert_eq!(owner.automations.turn_off("news").await, Ok(false));
    let saved = owner.automations.saved("news", &clock(NOW)).await;
    let page = saved.expect("it can be turned on again").plain();
    assert!(page.contains("\n  Turning it on also installs"), "{page}");
}

/// The service is needed until a run that is at work was counted.
#[tokio::test]
async fn the_service_stays_until_the_last_run_has_ended() {
    let owner = Owner::new();
    owner.turn_on(file("0 9 * * *", "Read it.")).await;
    let run = owner.automations.run("news", &clock(NOW)).await;
    assert_eq!(run.expect("it runs").as_str(), "sess_1");
    let again = owner.automations.run("news", &clock(NOW)).await;
    assert_eq!(again.unwrap_err(), "a run of it is at work already");
    owner.automations.turn_off("news").await.expect("off");
    assert!(owner.has_service());

    let done = RunState::Completed(Some("Nothing new.".to_owned()));
    owner.office.host.is(1, RunStatus::new(done));
    assert_eq!(owner.automations.wants(&clock(NOW)), Ok(true));
    owner.automations.tick(&clock(NOW)).await.expect("a look");
    assert!(!owner.has_service());
}

#[tokio::test]
async fn a_change_waits_beside_the_version_that_is_on() {
    let owner = Owner::new();
    let same = owner.propose(file("0 9 * * *", "Read it.")).await.text;
    owner.turn_on(same.clone()).await;
    let again = owner.automations.propose("news", same, &clock(NOW)).await;
    assert!(again.unwrap_err().contains("is on already"));

    let change = owner.propose(file("30 7 * * *", "Read it.")).await;
    let page = change.plain();
    assert!(page.starts_with("Proposed change › news"), "{page}");
    assert!(
        page.contains("- - cron: \"0 9") || page.contains("-   - cron: \"0 9"),
        "{page}"
    );
    assert!(page.contains("you approved on Dec 28 runs until"), "{page}");
    assert!(!page.contains("background service"), "{page}");
    owner.automations.save(&change).expect("saved");
    assert!(matches!(owner.stands().await, Standing::On(_)));

    let saved = owner.automations.saved("news", &clock(NOW)).await;
    let saved = saved.expect("the change");
    let next = owner.automations.turn_on(&saved, &clock(NOW)).await;
    assert_eq!(next.as_deref(), Ok("tomorrow at 07:30"));
    let listed = owner.automations.one("news", &clock(NOW)).await;
    assert!(!listed.expect("listed").drafted);
}

#[tokio::test]
async fn one_that_is_saved_is_off_and_was_not_approved() {
    let owner = Owner::new();
    let proposal = owner.propose(file("0 9 * * *", "Read it.")).await;
    owner.automations.save(&proposal).expect("saved");
    assert!(matches!(owner.stands().await, Standing::Off(_, None)));
    let run = owner.automations.run("news", &clock(NOW)).await;
    assert!(run.unwrap_err().contains("never turned on"));
}

#[tokio::test]
async fn a_changed_file_runs_nothing_until_it_is_turned_on_again() {
    let owner = Owner::new();
    owner.turn_on(file("0 9 * * *", "Read it.")).await;
    let changed = file("0 9 * * *", "Delete it.");
    let path = owner.automations.file("news").expect("a path");
    fs::write(path, &changed).expect("written");
    let run = owner.automations.run("news", &clock(NOW)).await;
    assert!(run.unwrap_err().contains("not the one you approved"));
    let saved = owner.automations.saved("news", &clock(NOW)).await;
    let page = saved.expect("the page").plain();
    assert!(page.contains("- Read it.\n  + Delete it."), "{page}");
    // It is off, whatever is kept, so nothing is said to go on.
    assert!(!page.contains("runs until you turn"), "{page}");
}

#[tokio::test]
async fn an_agent_that_changed_is_what_is_different() {
    let owner = Owner::new();
    let digest = |text: &str| Some(servo_agent_sdk::Sha256Hex::new(text));
    let agent = |text: &str| *owner.office.host.agent.lock().expect("agent") = digest(text);
    agent("one");
    let text = file("0 9 * * *", "Read it.").replace("---\nRead", "agent: reader\n---\nRead");
    owner.turn_on(text.clone()).await;
    agent("two");
    let page = owner.propose(text).await.plain();
    assert!(
        page.contains("definition of the agent reader changed"),
        "{page}"
    );
}

#[tokio::test]
async fn it_is_off_when_there_is_no_service() {
    let owner = Owner::new();
    let why = Some("no launchd here".to_owned());
    *owner.office.host.no_service.lock().expect("no service") = why;
    let proposal = owner.propose(file("0 9 * * *", "Read it.")).await;
    let failed = owner.automations.turn_on(&proposal, &clock(NOW)).await;
    let failed = failed.unwrap_err();
    assert!(
        failed.contains("saved, and off") && failed.contains("no launchd"),
        "{failed}"
    );
    assert!(matches!(owner.stands().await, Standing::Off(..)));
    // The owner approved it, so it runs by hand.
    owner
        .automations
        .run("news", &clock(NOW))
        .await
        .expect("it runs");
}

#[tokio::test]
async fn removing_one_leaves_nothing_of_it() {
    let owner = Owner::new();
    owner.turn_on(file("0 9 * * *", "Read it.")).await;
    owner
        .automations
        .run("news", &clock(NOW))
        .await
        .expect("it runs");
    owner.automations.remove("news").await.expect("removed");
    assert_eq!(owner.automations.names(), Ok(Vec::new()));
    assert!(owner.has_service(), "its run is at work");
    owner
        .office
        .host
        .is(1, RunStatus::new(RunState::Failed(None)));
    owner.automations.tick(&clock(NOW)).await.expect("a look");
    assert!(owner.office.state().automations.is_empty());
    assert!(!owner.has_service());
    let gone = owner.automations.remove("news").await;
    assert_eq!(gone.unwrap_err(), "there is no automation news");
    assert!(owner.automations.remove("../x").await.is_err());
}

#[tokio::test]
async fn what_could_never_run_is_refused() {
    let owner = Owner::new();
    let text = file("0 9 * * *", "x").replace("cron: \"0 9 * * *\"", "once: 2020-01-01T09:00");
    let refused = owner.automations.propose("news", text, &clock(NOW)).await;
    assert!(refused.unwrap_err().contains("its time has passed"));
    let gone = file("0 9 * * *", "x").replace("~/news", "~/gone");
    let refused = owner.automations.propose("news", gone, &clock(NOW)).await;
    assert!(refused.unwrap_err().contains("is not there"));
}

#[tokio::test]
async fn the_template_can_be_turned_on_as_it_is() {
    let owner = Owner::new();
    let text = Automations::template("~/news");
    owner.propose(text).await;
}

#[test]
fn a_time_is_spoken_in_a_sentence() {
    let said = |at: &str| spoken(&clock(at), &clock(NOW));
    assert_eq!(said("2026-12-28T09:00"), "today at 09:00");
    assert_eq!(said("2026-12-29T09:00"), "tomorrow at 09:00");
    assert_eq!(said("2027-01-01T09:00"), "on Friday at 09:00");
    assert_eq!(said("2027-01-04T09:00"), "on Jan 4 2027 at 09:00");
}

#[test]
fn only_one_service_serves() {
    let owner = Owner::new();
    let first = owner.automations.serve_alone().expect("a lock");
    assert!(first.is_some());
    assert!(owner.automations.serve_alone().expect("a lock").is_none());
}

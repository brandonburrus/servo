use servo_agent_plugin_sdk::protocol::rpc::AutomationTrigger;

use super::*;
use crate::desk::tests::{Office, clock};
use crate::file::Automation;

const NOW: &str = "2026-12-28T08:00";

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

    fn asked(&self, task: &str, start: NewAutomationStart) -> CreateAutomation {
        CreateAutomation::new(task, self.office.host.home.join("news"), start)
    }

    async fn create(&self, asked: &CreateAutomation) -> Result<AutomationCreated, String> {
        let shop = GitHubRepository::new("github.com", "you", "shop");
        let now = clock(NOW);
        self.automations
            .create_from(asked, shop.as_ref(), &now)
            .await
    }

    /// The file of `name`, as it is read again.
    fn read(&self, name: &str) -> Automation {
        let store = &self.office.desk.store;
        let text = store.text(&store.file(name)).expect("a file");
        let home = Some(self.office.host.home.as_path());
        Automation::parse(name, &text.expect("is there"), home).expect("an automation")
    }
}

fn daily() -> NewAutomationStart {
    NewAutomationStart::Cron {
        line: "30 9 * * 1-5".to_owned(),
    }
}

#[tokio::test]
async fn one_is_written_and_turned_on_as_it_was_filled_in() {
    let owner = Owner::new();
    let task = "Tell me what changed overnight. Keep it short.\n\n---\nAnd \"quote\" it.";
    let asked = owner
        .asked(task, daily())
        .with_worktree(true)
        .with_cost_micros(Some(12_500_000))
        .with_turn_on(true);
    let made = owner.create(&asked).await.expect("made");
    assert_eq!(made.name, "tell-me-what-changed-overnight");
    assert_eq!(made.says.as_deref(), Some("It runs next today at 09:30"));
    let read = owner.read(&made.name);
    assert_eq!(read.description, "Tell me what changed overnight");
    assert_eq!(read.task, task);
    assert!(read.worktree);
    assert_eq!(read.limits.cost_micros, 12_500_000);
    assert_eq!(read.limits.day_cost_micros, 12_500_000);
    let all = owner.automations.own(&clock(NOW)).await.expect("a list");
    assert!(all.automations[0].is_approved, "{all:?}");

    // The same again is another one, and this one waits.
    let again = owner.asked(task, daily());
    let made = owner.create(&again).await.expect("made");
    assert_eq!(
        made,
        AutomationCreated::new("tell-me-what-changed-overnight-2", None)
    );
    let listed = owner.automations.own(&clock(NOW)).await.expect("a list");
    let off = listed.automations.iter().find(|one| one.name == made.name);
    assert!(off.is_some_and(|one| !one.is_approved), "{listed:?}");
}

#[tokio::test]
async fn every_start_can_be_filled_in() {
    let owner = Owner::new();
    let github = |event, label: Option<&str>, mine| NewAutomationStart::Github {
        event,
        label: label.map(str::to_owned),
        mine,
    };
    let time = AutomationTrigger::Time;
    let every = NewAutomationStart::Every {
        every: "1h".to_owned(),
    };
    let once = NewAutomationStart::Once {
        at: "2026-12-29T09:00".to_owned(),
    };
    let git = NewAutomationStart::Git {
        branch: "main\" }".to_owned(),
    };
    let files = NewAutomationStart::Files {
        paths: vec!["docs/**".to_owned(), "*.md".to_owned()],
    };
    let starts = [
        (every, time),
        (once, time),
        (files, AutomationTrigger::Files),
        (
            github(NewAutomationEvent::CiFailed, None, true),
            AutomationTrigger::Github,
        ),
        (
            github(NewAutomationEvent::Labeled, Some("good: first #1"), false),
            AutomationTrigger::Github,
        ),
        (
            github(NewAutomationEvent::ReviewRequested, None, false),
            AutomationTrigger::Github,
        ),
    ];
    for (start, trigger) in starts {
        let asked = owner.asked("Look at it", start);
        let made = owner.create(&asked).await.expect("made");
        let listed = owner.automations.own(&clock(NOW)).await.expect("a list");
        let one = listed.automations.iter().find(|one| one.name == made.name);
        assert_eq!(one.map(|one| one.trigger), Some(trigger), "{asked:?}");
    }
    // What is no branch is said, and leaves nothing behind.
    let before = owner.automations.names().expect("names").len();
    let refused = owner.create(&owner.asked("Look at it", git)).await;
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(owner.automations.names().expect("names").len(), before);
}

#[tokio::test]
async fn what_cannot_run_is_said_and_not_written() {
    let owner = Owner::new();
    let past = NewAutomationStart::Once {
        at: "2026-12-27T09:00".to_owned(),
    };
    for asked in [
        owner.asked("  ", daily()),
        owner.asked("Look", past),
        CreateAutomation::new("Look", "/nowhere/at/all", daily()),
    ] {
        let refused = owner.create(&asked).await;
        assert!(refused.is_err(), "{asked:?}");
    }
    assert!(owner.automations.names().expect("names").is_empty());

    let why = Some("no systemd".to_owned());
    *owner.office.host.no_service.lock().expect("no service") = why;
    let asked = owner.asked("Look", daily()).with_turn_on(true);
    let made = owner.create(&asked).await.expect("it is saved");
    assert_eq!((made.name.as_str(), &made.says), ("look", &None));
    let why = made.trouble.expect("why");
    assert!(why.contains("look is saved, and off"), "{why}");
}

#[test]
fn a_name_and_a_line_come_from_the_first_sentence() {
    let name = |task: &str| name_of(task);
    assert_eq!(
        name("Don't forget: the CHANGELOG!"),
        "dont-forget-the-changelog"
    );
    assert_eq!(name("変更を教えて"), "automation");
    assert_eq!(name(&"a".repeat(80)), "automation");
    assert_eq!(about("Read v1.2 notes. Then stop."), "Read v1.2 notes");
    assert_eq!(about("Read it.\nAll of it."), "Read it");
    assert_eq!(about(&"変".repeat(400)).chars().count(), ABOUT_MAX);
    assert_eq!([usd(2_000_000), usd(500_000)], ["2", "0.5"]);
}

use super::*;
use crate::desk::tests::{Office, clock};
use crate::words::uncolored;
use servo_agent_plugin_sdk::{RunState, RunStatus};

const NOW: &str = "2026-12-28T08:00";

fn file(cron: &str, task: &str) -> String {
    format!(
        "---\ndescription: Read the news\ncwd: ~/news\non:\n  - cron: \"{cron}\"\n---\n{task}\n"
    )
}

/// For one without scripts.
fn no(file: &str) -> Result<String, String> {
    unreachable!("{file} is not asked for")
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
        let proposal = self
            .automations
            .propose("news", text, no, &clock(NOW))
            .await;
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
    let page = proposal.text(&uncolored);
    assert!(
        page.starts_with("Proposed automation › news\nRead the news\n"),
        "{page}"
    );
    assert!(page.contains("This is your first automation."), "{page}");
    assert!(!page.contains("What is different"), "{page}");
    let next = owner.automations.turn_on(&proposal, &clock(NOW)).await;
    assert_eq!(next.as_deref(), Ok("It runs next today at 09:00"));
    assert!(owner.has_service());
    assert!(owner.automations.any_on().expect("a state"));

    assert_eq!(owner.automations.turn_off("news").await, Ok(true));
    assert!(!owner.has_service());
    assert_eq!(owner.automations.turn_off("news").await, Ok(false));
    let saved = owner.automations.saved("news", &clock(NOW)).await;
    let page = saved.expect("it can be turned on again").text(&uncolored);
    assert!(page.contains("\n  Turning it on also installs"), "{page}");
}

fn why(run: Result<SessionId, NotStarted>) -> String {
    match run.expect_err("no run") {
        NotStarted::Kept(why) => why,
        NotStarted::Full(why) => panic!("a limit: {why}"),
    }
}

/// The service is needed until a run that is at work was counted.
#[tokio::test]
async fn the_service_stays_until_the_last_run_has_ended() {
    let owner = Owner::new();
    owner.turn_on(file("0 9 * * *", "Read it.")).await;
    let run = owner.automations.run("news", false, &clock(NOW)).await;
    assert_eq!(run.expect("it runs").as_str(), "sess_1");
    let again = owner.automations.run("news", false, &clock(NOW)).await;
    assert_eq!(why(again), "a run of it is at work already");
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
    let again = owner
        .automations
        .propose("news", same, no, &clock(NOW))
        .await;
    assert!(again.unwrap_err().contains("is on already"));

    let change = owner.propose(file("30 7 * * *", "Read it.")).await;
    let page = change.text(&uncolored);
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
    assert_eq!(next.as_deref(), Ok("It runs next tomorrow at 07:30"));
    let listed = owner.automations.one("news", &clock(NOW)).await;
    assert!(!listed.expect("listed").drafted);
}

#[tokio::test]
async fn one_that_is_saved_is_off_and_was_not_approved() {
    let owner = Owner::new();
    let proposal = owner.propose(file("0 9 * * *", "Read it.")).await;
    owner.automations.save(&proposal).expect("saved");
    assert!(matches!(owner.stands().await, Standing::Off(_, None)));
    let run = owner.automations.run("news", false, &clock(NOW)).await;
    assert!(why(run).contains("never turned on"));
}

#[tokio::test]
async fn a_changed_file_runs_nothing_until_it_is_turned_on_again() {
    let owner = Owner::new();
    owner.turn_on(file("0 9 * * *", "Read it.")).await;
    let changed = file("0 9 * * *", "Delete it.");
    let path = owner.automations.file("news").expect("a path");
    fs::write(path, &changed).expect("written");
    let run = owner.automations.run("news", false, &clock(NOW)).await;
    assert!(why(run).contains("not the one you approved"));
    let saved = owner.automations.saved("news", &clock(NOW)).await;
    let page = saved.expect("the page").text(&uncolored);
    assert!(page.contains("- Read it.\n  + Delete it."), "{page}");
    // It is off, whatever is kept, so nothing is said to go on.
    assert!(!page.contains("runs until you turn"), "{page}");
}

#[tokio::test]
async fn an_agent_that_changed_is_what_is_different() {
    let owner = Owner::new();
    let digest = |text: &str| Some(servo_agent_plugin_sdk::Sha256Hex::new(text));
    let agent = |text: &str| *owner.office.host.agent.lock().expect("agent") = digest(text);
    agent("one");
    let text = file("0 9 * * *", "Read it.").replace("---\nRead", "agent: reader\n---\nRead");
    owner.turn_on(text.clone()).await;
    agent("two");
    let page = owner.propose(text).await.text(&uncolored);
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
        .run("news", false, &clock(NOW))
        .await
        .expect("it runs");
}

#[tokio::test]
async fn removing_one_leaves_nothing_of_it() {
    let owner = Owner::new();
    owner.turn_on(file("0 9 * * *", "Read it.")).await;
    owner
        .automations
        .run("news", false, &clock(NOW))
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
    let refused = owner
        .automations
        .propose("news", text, no, &clock(NOW))
        .await;
    assert!(refused.unwrap_err().contains("its time has passed"));
    let gone = file("0 9 * * *", "x").replace("~/news", "~/gone");
    let refused = owner
        .automations
        .propose("news", gone, no, &clock(NOW))
        .await;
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

/// Each limit of the day that the owner can go past says how much of it is used.
#[tokio::test]
async fn a_full_day_is_told_in_numbers_and_the_owner_can_go_past_it() {
    let limits = [
        ("{ day_runs: 1 }", "news can run once a day, and has today."),
        (
            "{ cost: 1.00, day_cost: 1.50 }",
            "news can use $1.50 a day. Today it is at $0.75, and a run can use $1.00.",
        ),
        (
            "{ tokens: 1000, day_tokens: 1500 }",
            "news can use 1500 tokens a day. Today it is at 900 tokens, and a run can use 1000 \
             tokens.",
        ),
    ];
    for (limits, told) in limits {
        let owner = Owner::new();
        let text =
            file("0 9 * * *", "Read it.").replacen("---\n", &format!("---\nlimits: {limits}\n"), 1);
        owner.turn_on(text).await;
        let run = async |past| owner.automations.run("news", past, &clock(NOW)).await;
        run(false).await.expect("the first");
        let done = RunStatus::new(RunState::Completed(None))
            .with_cost_micros(750_000)
            .with_tokens(900);
        owner.office.host.is(1, done);
        owner.automations.tick(&clock(NOW)).await.expect("a look");

        let Err(NotStarted::Full(told_now)) = run(false).await else {
            panic!("{limits} is not reached");
        };
        assert!(told_now.starts_with(told), "{told_now}");
        assert!(told_now.ends_with("counts toward today."), "{told_now}");
        run(true).await.expect("past the limit");
        // What is no limit of the day keeps even that from starting.
        assert_eq!(why(run(true).await), "a run of it is at work already");
    }
}

#[tokio::test]
async fn whoever_starts_servo_is_told_once_what_ran_since_the_last_start() {
    let owner = Owner::new();
    let at = |time: &str| clock(time).timestamp();
    let told = |time| {
        let news = owner.automations.news(at(time)).expect("the news");
        news.into_iter().map(|cell| cell.text).collect::<String>()
    };
    assert_eq!(told("2026-12-27T07:00"), "");
    let store = &owner.office.desk.store;
    assert!(
        !store.dir().exists(),
        "nothing is written for whoever has none"
    );

    owner.turn_on(file("0 9 * * *", "Read it.")).await;
    let log = |ended: &str, by, outcome| {
        let line = Line {
            ended: Some(at(ended)),
            ..Line::skipped(at(ended), by, outcome, "")
        };
        store.add_line("news", &line).expect("a line");
    };
    log("2026-12-27T08:00", By::Time, Outcome::Completed);
    assert_eq!(
        told("2026-12-27T09:00"),
        "1 automation ran since last time. See it with /automation"
    );
    assert_eq!(told("2026-12-27T09:01"), "");

    log("2026-12-27T10:00", By::Time, Outcome::Failed);
    assert_eq!(
        told("2026-12-27T11:00"),
        "1 automation ran since last time, it did not finish. See it with /automation"
    );
    // One that was started by hand was no news, and one that was skipped did not run.
    log("2026-12-27T12:00", By::Owner, Outcome::Completed);
    log("2026-12-27T12:01", By::Time, Outcome::Skipped);
    assert_eq!(told("2026-12-27T13:00"), "");
    log("2026-12-27T14:00", By::Time, Outcome::Completed);
    log("2026-12-27T14:10", By::Time, Outcome::Stopped);
    assert_eq!(
        told("2026-12-27T15:00"),
        "2 automation runs since last time, 1 did not finish. See them with /automation"
    );
}

const SCRIPT: &str = "#!/usr/bin/env python3\nfor price in prices:\n    if price < 40:\n        \
                      print(price)\n";

fn checks(hosts: &str) -> String {
    format!(
        "---\ndescription: Tell me when a price falls below 40\ncwd: ~/news\non:\n  - check: \
         prices.py\n    every: 15m\n    hosts: [{hosts}]\n    secrets: [shop-token]\n    reads: \
         [~/data/old.csv]\n---\nTell me whether to buy.\n"
    )
}

impl Owner {
    async fn with_script(&self, text: &str, script: &str) -> Result<Proposal, String> {
        let read = |file: &str| {
            assert_eq!(file, "prices.py");
            Ok(script.to_owned())
        };
        let text = text.to_owned();
        self.automations
            .propose("news", text, read, &clock(NOW))
            .await
    }
}

#[tokio::test]
async fn a_script_is_on_the_page_with_what_it_may_do() {
    let owner = Owner::new();
    let proposal = owner.with_script(&checks("api.shop.example"), SCRIPT).await;
    let proposal = proposal.expect("a proposal");
    let mut lines = proposal.page.sections.iter().flat_map(|part| &part.lines);
    let script = servo_agent_plugin_sdk::QuestionLine::code(SCRIPT, "python");
    assert!(lines.any(|line| *line == script), "a terminal colors it");
    let page = proposal.text(&uncolored);
    insta::assert_snapshot!("a_script", page);

    *owner.office.host.runner.lock().expect("runner") =
        Some(servo_agent_plugin_sdk::Runner::new("/usr/bin/python3"));
    let proposal = owner.with_script(&checks("api.shop.example"), SCRIPT).await;
    let page = proposal.expect("a proposal").text(&uncolored);
    let expected = "Sandbox    None here, so it can read, change, and send everything";
    assert!(page.contains(expected), "{page}");
    assert!(!page.contains("Its own notes only"), "{page}");
    assert!(page.contains("/usr/bin/python3, as it is now."), "{page}");
}

#[tokio::test]
async fn a_change_to_a_script_is_said_and_waits_like_one_to_the_file() {
    let owner = Owner::new();
    let (now, store) = (clock(NOW), &owner.office.desk.store);
    let first = owner.with_script(&checks("a.example"), SCRIPT).await;
    let first = first.expect("a proposal");
    owner.automations.turn_on(&first, &now).await.expect("on");
    let again = owner.with_script(&checks("a.example"), SCRIPT).await;
    assert!(again.unwrap_err().contains("is on already"));

    // An upgrade of the package is no change.
    let upgraded = |package: &str| {
        let program = format!("/opt/homebrew/Cellar/{package}/9.9/bin/python3");
        let runner = crate::desk::tests::python().with_package(Some(package.to_owned()));
        servo_agent_plugin_sdk::Runner::new(program)
            .with_package(runner.package)
            .with_confined(true)
    };
    let set = |runner| *owner.office.host.runner.lock().expect("runner") = Some(runner);
    set(upgraded("python@3.14"));
    let again = owner.with_script(&checks("a.example"), SCRIPT).await;
    assert!(again.unwrap_err().contains("is on already"));

    set(upgraded("python@3.15"));
    let cheaper = SCRIPT.replace("40", "35");
    let change = owner
        .with_script(&checks("a.example, b.example"), &cheaper)
        .await;
    let change = change.expect("a change");
    let page = change.text(&uncolored);
    let (different, _) = page.split_once("\nWhen\n").expect("the first part");
    insta::assert_snapshot!("a_changed_script", different);
    owner.automations.save(&change).expect("saved");
    assert!(matches!(owner.stands().await, Standing::On(_)));
    let saved = owner.automations.saved("news", &now).await;
    let saved = saved.expect("the change");
    assert_eq!(saved.scripts["prices.py"].text, cheaper);
    owner.automations.turn_on(&saved, &now).await.expect("on");
    assert!(!store.script_draft("prices.py").exists());
    assert!(matches!(owner.stands().await, Standing::On(_)));

    // Whoever changes it, it runs nothing until the owner has seen that.
    fs::write(store.script("prices.py"), SCRIPT).expect("written");
    let run = owner.automations.run("news", false, &now).await;
    assert!(why(run).contains("prices.py is not the one you approved"));
    let listed = owner.automations.one("news", &now).await.expect("listed");
    assert_eq!(next(&listed, &now), "Off: the script changed");
    let page = owner.automations.saved("news", &now).await;
    let page = page.expect("a page").text(&uncolored);
    assert!(page.contains("+     if price < 40:"), "{page}");
}

#[tokio::test]
async fn a_script_goes_with_the_last_automation_that_has_it() {
    let owner = Owner::new();
    let store = &owner.office.desk.store;
    let proposal = owner.with_script(&checks("a.example"), SCRIPT).await;
    let proposal = proposal.expect("a proposal");
    owner
        .automations
        .turn_on(&proposal, &clock(NOW))
        .await
        .expect("on");
    let other = store.file("other");
    fs::write(&other, checks("b.example")).expect("written");
    let notes = store.checks_dir("news").join("tmp");
    fs::create_dir_all(&notes).expect("made");

    owner.automations.remove("news").await.expect("removed");
    assert!(store.script("prices.py").exists());
    assert!(!store.checks_dir("news").exists());
    owner.automations.remove("other").await.expect("removed");
    assert!(!store.script("prices.py").exists());
}

/// `news`, which starts a workflow for each commit.
const FLOW: &str = "---\ndescription: Look\ncwd: ~/news\non:\n  - cron: \"0 9 * * *\"\n\
                    workflow: look\ninputs: { what: all }\n---\n";

#[tokio::test]
async fn a_workflow_is_approved_as_it_is() {
    let owner = Owner::new();
    let host = &owner.office.host;
    let page = owner.propose(FLOW.to_owned()).await;
    let page = page.text(&uncolored);
    for line in [
        "Starts      look.",
        "Inputs      what = all",
        "Its limits  10m",
        "Its steps\n  Look",
    ] {
        assert!(page.contains(line), "{page}");
    }
    owner.turn_on(FLOW.to_owned()).await;
    owner.office.tick("28 09:00").await;
    let started = host.started.lock().expect("started")[0].clone();
    let begins = started.session.workflow.expect("a workflow");
    assert_eq!((begins.name.as_str(), started.task.as_str()), ("look", ""));
    assert_eq!(
        begins.sha256,
        Some(servo_agent_plugin_sdk::Sha256Hex::new("one"))
    );

    host.status.lock().expect("status").clear();
    *host.flow.lock().expect("flow") = Some(servo_agent_plugin_sdk::Sha256Hex::new("two"));
    owner.office.tick("29 09:00").await;
    let off = owner.office.entry().off_why;
    let why = "the workflow it starts has changed since you turned it on";
    assert_eq!(off.as_deref(), Some(why));
    assert_eq!(host.count(), 1);
    let page = owner.propose(FLOW.to_owned()).await;
    let page = page.text(&uncolored);
    assert!(
        page.contains("The files of the workflow look changed."),
        "{page}"
    );
}

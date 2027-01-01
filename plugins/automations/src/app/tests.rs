use servo_agent_plugin_sdk::{Checked, QuestionLine};

use super::*;
use crate::check::script::{Approved as ApprovedScript, Scripts};
use crate::desk::tests::{Office, clock, python};

const TEXT: &str = "#!/usr/bin/env python3\nprint()\n";
const TWO: &str = "{\"id\":\"a\",\"title\":\"One\"}\n{\"id\":\"b\",\"title\":\"Two\"}\n";

fn owner(printed: Vec<Checked>) -> (Office, Automations) {
    let office = Office::new();
    *office.host.checked.lock().expect("checked") = printed;
    let store = &office.desk.store;
    let path = store.script("prices.py");
    store.write(&path, TEXT.as_bytes()).expect("written");
    let desk = office.desk.clone();
    (office, Automations { desk })
}

fn turn_on(office: &Office) {
    let script = ApprovedScript {
        text: TEXT.to_owned(),
        runner: python(),
    };
    let scripts = Scripts::from([("prices.py".to_owned(), script)]);
    office.turn_on_with("check: prices.py", scripts, "28 08:00");
}

#[tokio::test]
async fn a_list_has_how_each_stands_and_a_page_has_the_rest() {
    let (office, automations) = owner(vec![Checked::Printed(TWO.to_owned())]);
    turn_on(&office);
    office.tick("28 08:00").await;
    let now = clock("28 08:02");
    let all = automations.own(&now).await.expect("a list");
    let one = &all.automations[0];
    assert_eq!(
        (one.name.as_str(), one.state),
        ("news", OwnAutomationState::On)
    );
    assert_eq!(one.trigger, AutomationTrigger::Script);
    assert!(one.is_approved && !one.needs_you, "{one:?}");
    assert!(
        one.checked_at.is_some() && one.check_at.is_some(),
        "{one:?}"
    );
    assert_eq!(all.day_cost_micros, automations.desk.day_cost_micros);

    let detail = automations.detail("news", &now).await.expect("a page");
    assert_eq!(detail.scripts[0].file, "prices.py");
    assert_eq!(detail.scripts[0].text, TEXT);
    assert_eq!(detail.scripts[0].language, "python");
    assert!(detail.approved_at.is_some() && detail.limits.is_some());
    let titles: Vec<_> = detail.facts.iter().map(|it| it.title.as_str()).collect();
    assert_eq!(
        &titles[..3],
        ["When", "What the script may do", "What a run may do"]
    );
    assert!(automations.detail("nothing", &now).await.is_err());
}

#[tokio::test]
async fn a_changed_script_is_on_again_only_as_it_was_seen() {
    let (office, automations) = owner(vec![Checked::Printed(TWO.to_owned())]);
    turn_on(&office);
    let store = &office.desk.store;
    let change = |text: &str| {
        let path = store.script("prices.py");
        store.write(&path, text.as_bytes()).expect("written");
    };
    change(&format!("{TEXT}print(1)\n"));
    let now = clock("28 08:02");
    let all = automations.own(&now).await.expect("a list");
    let one = &all.automations[0];
    assert_eq!(one.state, OwnAutomationState::Changed);
    assert!(one.needs_you && !one.is_approved, "{one:?}");
    assert_eq!(
        one.why.as_deref(),
        Some("prices.py is not the one that you approved")
    );

    let offer = automations.offer("news", &now).await.expect("an offer");
    let different = &offer.page.sections[0];
    assert_eq!(different.title, "What is different");
    let added =
        |line: &QuestionLine| matches!(line, QuestionLine::Added { text } if text == "print(1)");
    assert!(different.lines.iter().any(added), "{different:?}");
    assert!(offer.new_hosts.is_empty());

    // Nothing that the owner has not seen runs or is turned on.
    for digest in [None, Some("0")] {
        assert!(
            automations
                .turn_on_seen("news", digest, &now)
                .await
                .is_err()
        );
        assert!(automations.try_seen("news", digest, &now).await.is_err());
    }
    let seen = Some(offer.digest.as_str());
    let trial = automations.try_seen("news", seen, &now).await;
    let trial = trial.expect("a trial");
    assert_eq!(trial.found.len(), 2);
    assert!(trial.is_first && trial.problems.is_empty(), "{trial:?}");
    change(&format!("{TEXT}print(2)\n"));
    assert!(automations.turn_on_seen("news", seen, &now).await.is_err());
    change(&format!("{TEXT}print(1)\n"));
    let on = automations.turn_on_seen("news", seen, &now).await;
    assert!(on.expect("it is on").says.starts_with("It runs"));

    // What was approved goes on and off without another look.
    automations.turn_off("news").await.expect("off");
    let all = automations.own(&now).await.expect("a list");
    assert_eq!(all.automations[0].state, OwnAutomationState::Off);
    assert!(all.automations[0].is_approved);
    let on = automations.turn_on_seen("news", None, &now).await;
    on.expect("on again");
}

#[tokio::test]
async fn a_script_that_was_never_approved_is_shown_whole() {
    let (office, automations) = owner(Vec::new());
    office.turn_on_with("cron: \"0 8 * * *\"", Scripts::new(), "28 07:00");
    // Its script lies there already, exactly as it would be approved.
    let store = &office.desk.store;
    let file = store.file("news");
    let text = store.text(&file).expect("read").expect("a file");
    let text = text.replace("cron: \"0 8 * * *\"", "check: prices.py");
    store.write(&file, text.as_bytes()).expect("written");
    let now = clock("28 08:02");
    let offer = automations.offer("news", &now).await.expect("an offer");
    let different = &offer.page.sections[0];
    assert_eq!(different.title, "What is different");
    for line in TEXT.lines() {
        let added = |it: &QuestionLine| matches!(it, QuestionLine::Added { text } if text == line);
        assert!(different.lines.iter().any(added), "{different:?}");
    }
}

#[tokio::test]
async fn a_full_day_is_an_answer() {
    let (office, automations) = owner(Vec::new());
    turn_on(&office);
    let now = clock("28 08:02");
    let started = automations.start_now("news", false, &now).await;
    assert!(
        matches!(started, Ok(AutomationStart::Started { .. })),
        "{started:?}"
    );
    // One goes on already.
    assert!(automations.start_now("news", false, &now).await.is_err());
    let all = automations.own(&now).await.expect("a list");
    assert_eq!(all.automations[0].running.len(), 1);
}

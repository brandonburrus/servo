use std::path::Path;

use servo_agent_sdk::{RunState, RunStatus, SessionId};

use super::*;
use crate::desk::tests::{Office, clock};
use crate::log::By;
use crate::words::uncolored;

const PLAIN: Form<'static> = Form::Text(&uncolored);

const NOW: &str = "2026-12-28T08:00";

fn owner(office: &Office) -> Automations {
    Automations {
        desk: office.desk.clone(),
    }
}

/// `news` with one run that ended, one that did not start, and one that waits for the owner.
async fn busy(office: &Office) -> Automations {
    office.write("cron: \"0 9 * * *\"", "");
    let automations = owner(office);
    let saved = automations.saved("news", &clock(NOW)).await.expect("it");
    let on = automations.turn_on(&saved, &clock(NOW)).await;
    on.expect("on");
    let line = Line {
        session: Some(SessionId::from("sess_old")),
        answer: Some("Two need you.\u{1b}".to_owned()),
        why: None,
        cost_micros: 420_000,
        ..Line::skipped(
            clock("2026-12-27T09:00").timestamp(),
            By::Time,
            Outcome::Completed,
            "",
        )
    };
    let store = &office.desk.store;
    store.log("news", &line).expect("a line");
    let at = clock("2026-12-28T07:00").timestamp();
    let line = Line::skipped(at, By::Time, Outcome::Skipped, "the machine was off");
    store.log("news", &line).expect("a line");
    automations
        .run("news", false, &clock(NOW))
        .await
        .expect("a run");
    let waits = RunStatus::new(RunState::NeedsYou).with_cost_micros(840_000);
    office.host.is(1, waits);
    automations
}

fn tidy(text: &str, office: &Office) -> String {
    let home = office.host.home.display().to_string();
    text.replace(&home, "/home/me")
}

#[tokio::test]
async fn a_list_has_a_line_for_each() {
    let office = Office::new();
    let empty = owner(&office).ls(&clock(NOW), PLAIN).await;
    assert_eq!(empty.as_deref(), Ok("no automations\n"));
    let automations = busy(&office).await;
    let store = &office.desk.store;
    let broken = store.write(&store.file("bad"), b"what");
    broken.expect("written");
    let text = automations.ls(&clock(NOW), PLAIN).await.expect("a list");
    insta::assert_snapshot!(text);
}

#[tokio::test]
async fn a_list_as_json_has_what_each_is() {
    let office = Office::new();
    let automations = busy(&office).await;
    let text = automations
        .ls(&clock(NOW), Form::Json)
        .await
        .expect("a list");
    let said: Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(said["today"]["day_cost_usd"], 25.0);
    let news = &said["automations"][0];
    assert_eq!(news["state"], "on");
    assert_eq!(news["next"][0], "2026-12-28T09:00:00+00:00");
    assert_eq!(news["running"][0]["session"], "sess_1");
    assert_eq!(news["running"][0]["needs_you"], true);
    assert_eq!(news["today"]["cost_usd"], 0.84);
    assert_eq!(news["last_run"]["outcome"], "skipped");
}

#[tokio::test]
async fn one_is_shown_whole() {
    let office = Office::new();
    let automations = busy(&office).await;
    let text = automations.show("news", &clock(NOW), PLAIN).await;
    insta::assert_snapshot!(tidy(&text.expect("shown"), &office));
    let json = automations.show("news", &clock(NOW), Form::Json).await;
    let said: Value = serde_json::from_str(&json.expect("shown")).expect("JSON");
    assert_eq!(said["task"], "Read it.");
    assert_eq!(said["on_ask"], "1 day");
    assert_eq!(said["limits"]["cost_usd"], 2.0);
    assert_eq!(said["last_runs"][1]["answer"], "Two need you.\u{1b}");
    assert!(automations.show("other", &clock(NOW), PLAIN).await.is_err());
}

#[tokio::test]
async fn what_is_wrong_with_one_is_shown_first() {
    let office = Office::new();
    let automations = busy(&office).await;
    let store = &office.desk.store;
    let show = || async { automations.show("news", &clock(NOW), PLAIN).await };

    office.write("cron: \"0 7 * * *\"", "");
    let text = show().await.expect("shown");
    assert!(text.contains("not the one you approved"), "{text}");
    store.write(&store.file("news"), b"what").expect("written");
    let text = show().await.expect("shown");
    assert!(text.contains("Off, because the file must begin"), "{text}");
    assert!(!text.contains("Task"), "{text}");

    office.write("cron: \"0 9 * * *\"", "");
    std::fs::remove_dir(Path::new(&office.host.home).join("news")).expect("removed");
    let text = show().await.expect("shown");
    assert!(text.contains("Problem"), "{text}");
}

#[tokio::test]
async fn the_log_is_oldest_first_and_as_long_as_asked() {
    let office = Office::new();
    office.write("cron: \"0 9 * * *\"", "");
    let none = owner(&office).log("news", 5, &clock(NOW), PLAIN).await;
    assert_eq!(none.as_deref(), Ok("news has not run yet\n"));
    let automations = busy(&office).await;
    let text = automations.log("news", 5, &clock(NOW), PLAIN).await;
    insta::assert_snapshot!(text.expect("a log"));
    let json = automations.log("news", 1, &clock(NOW), Form::Json).await;
    let json = json.expect("a log");
    assert_eq!(json.lines().count(), 1);
    let line: Value = serde_json::from_str(&json).expect("JSON");
    assert_eq!(line["why"], "the machine was off");
}

#[tokio::test]
async fn colors_go_around_the_words_and_leave_the_columns_as_they_are() {
    let office = Office::new();
    let office = busy(&office).await;
    let paint = |role: Role, text: &str| format!("[{}]{text}[/]", role.name());
    let colored = office.ls(&clock(NOW), Form::Text(&paint)).await;
    let colored = colored.expect("a list");
    assert!(
        colored.contains("[accent]news[/]") && colored.contains("[user]on[/]"),
        "{colored}"
    );
    let shown = office.show("news", &clock(NOW), Form::Text(&paint)).await;
    let shown = shown.expect("shown");
    assert!(shown.contains("[heading]When[/]"), "{shown}");
    assert!(shown.contains("[user]On[/]"), "{shown}");
    let without = |text: &str| {
        let mut text = text.replace("[/]", "");
        for role in Role::ALL {
            text = text.replace(&format!("[{}]", role.name()), "");
        }
        text
    };
    let plain = office.ls(&clock(NOW), PLAIN).await;
    assert_eq!(Ok(without(&colored)), plain);
    let plain = office.show("news", &clock(NOW), PLAIN).await;
    assert_eq!(Ok(without(&shown)), plain);
}

use std::path::Path;

use servo_agent_plugin_sdk::{RunState, RunStatus, SessionId};

use super::*;
use crate::check::github::tests::given_up;
use crate::desk::tests::{Office, clock};
use crate::log::By;
use crate::words::uncolored;

const PLAIN: Form<'static> = Form::Text(&uncolored, plain_table);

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
    store.add_line("news", &line).expect("a line");
    let at = clock("2026-12-28T07:00").timestamp();
    let line = Line::skipped(at, By::Time, Outcome::Skipped, "the machine was off");
    store.add_line("news", &line).expect("a line");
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

/// The words of `role` as a test finds them.
fn marked(role: Role, text: &str) -> String {
    format!("[{}]{text}[/]", role.name())
}

#[tokio::test]
async fn words_and_cells_have_the_color_of_what_they_say() {
    let office = Office::new();
    let office = busy(&office).await;
    let draw: DrawTable = |table| {
        let cells = table.rows.into_iter().flatten();
        let cells: String = cells.map(|(role, text)| marked(role, &text)).collect();
        format!("{} {}\n{cells}", table.nested, table.headers.join(" "))
    };
    let look = || Form::Text(&marked, draw);
    let list = office.ls(&clock(NOW), look()).await.expect("a list");
    assert!(list.starts_with("false NAME STATE NEXT"), "{list}");
    assert!(list.contains("[accent]news[/][user]on[/]"), "{list}");
    let shown = office.show("news", &clock(NOW), look()).await;
    let shown = shown.expect("shown");
    for part in ["[heading]When[/]", "[user]On[/]", "true WHEN OUTCOME"] {
        assert!(shown.contains(part), "{shown}");
    }
    assert!(shown.contains("[user]completed[/]"), "{shown}");
}

#[tokio::test]
async fn what_it_gave_up_on_is_in_the_list_and_the_log() {
    let office = given_up().await;
    let (now, all) = (clock("28 09:06"), owner(&office));
    let list = all.ls(&now, PLAIN).await.expect("a list");
    let log = all.log("news", 9, &now, PLAIN).await.expect("a log");
    let shown = all.show("news", &now, PLAIN).await.expect("shown");
    let (_, shown) = shown.split_once("Last runs").expect("its runs");
    insta::assert_snapshot!(format!("{list}\n{log}\n{shown}"));
    let json = all.ls(&now, Form::Json).await.expect("a list");
    let said: Value = serde_json::from_str(&json).expect("JSON");
    insta::assert_snapshot!(said["automations"][0]["gave_up"].to_string());
}

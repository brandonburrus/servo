use std::path::PathBuf;

use servo_agent_plugin_sdk::Checked;

use super::{IDS_MAX, Script, Scripts, items};
use crate::desk::Standing;
use crate::desk::tests::{Office, clock, done, python};
use crate::file::Automation;
use crate::log::Outcome;

const ON: &str = "check: prices.py\n    every: 15m";
const TEXT: &str = "#!/usr/bin/env python3\nprint()\n";

/// The script that the entry `on` has.
fn read(on: &str) -> Result<Script, String> {
    let text = format!("---\ndescription: a\ncwd: /a\non:\n  - {on}\n---\nTask\n");
    let read = Automation::parse("a", &text, Some("/home/me".as_ref()))?;
    Ok(read.checks[0].script().expect("a script").clone())
}

/// A desk with `news` on, whose script prints and does what `runs` say, one after the other.
fn office(runs: Vec<Checked>) -> Office {
    let office = Office::new();
    *office.host.checked.lock().expect("checked") = runs;
    let store = &office.desk.store;
    let path = store.script("prices.py");
    store.write(&path, TEXT.as_bytes()).expect("written");
    let script = super::Approved {
        text: TEXT.to_owned(),
        runner: python(),
    };
    let scripts = Scripts::from([("prices.py".to_owned(), script)]);
    office.turn_on_with(ON, scripts, "28 08:00");
    office
}

fn printed(ids: &[&str]) -> Checked {
    let lines = ids
        .iter()
        .map(|id| format!("{{\"id\":\"{id}\",\"title\":\"About {id}\"}}\n"));
    Checked::Printed(lines.collect())
}

fn failed(said: &str) -> Checked {
    Checked::Failed {
        how: "failed with exit code 1".to_owned(),
        said: said.to_owned(),
    }
}

/// What the runs so far were for.
fn started(office: &Office) -> Vec<String> {
    let started = office.host.started.lock().expect("started");
    let ids = started
        .iter()
        .map(|run| run.item.as_ref().expect("an item"));
    ids.map(|item| item.id.clone()).collect()
}

#[test]
fn a_script_is_read_with_what_it_may_reach() {
    let script = read(
        "check: a-b.py\n    every: 1h\n    reads: [~/data, /srv/x.csv]\n    \
         hosts: [API.example.com, \"b.example.com:443\"]\n    secrets: [shop-token]",
    );
    let script = script.expect("a script");
    assert_eq!(script.file, "a-b.py");
    let reads = ["/home/me/data", "/srv/x.csv"].map(PathBuf::from);
    assert_eq!(script.reads, reads);
    assert_eq!(script.hosts, ["api.example.com", "b.example.com"]);
    // Whoever writes what those answer has a say in what the run is told.
    for (more, strangers) in [("", false), ("\n    hosts: [a.com]", true)] {
        let text = format!("---\ndescription: a\ncwd: /a\non:\n  - {ON}{more}\n---\nTask\n");
        let read = Automation::parse("a", &text, Some("/home/me".as_ref())).expect("read");
        assert_eq!(read.checks[0].hears_strangers(), strangers, "{more}");
    }
    assert_eq!(script.secrets, ["shop-token"]);

    for (on, why) in [
        ("check: ../a.py", "is a path"),
        ("check: .a.py", "cannot be the name"),
        ("check: a.sh", "must be Python or Node"),
        ("check: state.json", "must be Python or Node"),
        ("check: [a.py]", "not the name of a script"),
        ("check: a.py\n    reads: data", "must be a list"),
        ("check: a.py\n    reads: [data]", "a path in reads is data"),
        ("check: a.py\n    hosts: [\"a.com:80\"]", "only 443"),
        ("check: a.py\n    hosts: [\"https://a.com\"]", "not a host"),
        ("check: a.py\n    secrets: [path]", "a meaning of its own"),
        (
            "check: a.py\n    secrets: [node-options]",
            "a meaning of its own",
        ),
        (
            "check: a.py\n    secrets: [https-proxy]",
            "a meaning of its own",
        ),
        ("check: a.py\n    secrets: [a-b, a_b]", "two secrets"),
        (
            "check: a.py\n    secrets: [\"a b\"]",
            "the name of a secret",
        ),
        ("check: a.py\n    color: red", "color is not a setting"),
        ("git: { branch: a }\n    hosts: [a.com]", "is for check"),
        ("cron: \"0 9 * * *\"\n    every: 5m", "stands alone"),
        ("check: a.py\n  - check: a.py", "is there twice"),
    ] {
        let said = read(on).expect_err(on);
        assert!(said.contains(why), "{on}: {said}");
    }
}

#[test]
fn each_line_is_an_item_with_an_id_and_a_title() {
    let read = items(
        "{\"id\": 41, \"title\": \"One\", \"text\": \"More\", \"url\": \"https://a.com\"}\n\n\
         {\"id\": \"x\", \"title\": \"Two\", \"text\": null, \"other\": [1]}\n\
         {\"id\": \"x\", \"title\": \"Again\"}\n",
    );
    let read = read.expect("items");
    let first = (read[0].id.as_str(), read[0].whole());
    assert_eq!(first, ("41", "One\nMore\nhttps://a.com".to_owned()));
    assert_eq!((read.len(), read[1].whole()), (2, "Two".to_owned()));

    let long = format!("{{\"id\":\"a\",\"title\":\"{}\"}}", "x".repeat(16 * 1024));
    let many: String = (0..=IDS_MAX)
        .map(|id| format!("{{\"id\":{id},\"title\":\"a\"}}\n"))
        .collect();
    for (line, why) in [
        (
            "done \u{1b}[31m",
            "line 1 that is not a JSON object: done <U+001B>[31m",
        ),
        ("[]", "not a JSON object"),
        ("{\"title\": \"a\"}", "no \"id\""),
        ("{\"id\": \" \", \"title\": \"a\"}", "no \"id\""),
        ("{\"id\": \"a\"}", "no \"title\""),
        (
            "{\"id\": \"a\", \"title\": 3}",
            "\"title\" that is not text",
        ),
        (long.as_str(), "more than 16 KiB"),
        (many.as_str(), "more than 1000 items"),
    ] {
        let said = items(line).expect_err(why);
        assert!(said.contains(why), "{said}");
    }
}

#[tokio::test]
async fn what_is_new_starts_a_run_and_what_was_there_does_not() {
    let office = office(vec![
        printed(&["a", "b"]),
        printed(&["a", "b", "c"]),
        printed(&["a"]),
        printed(&["a", "b", "c"]),
    ]);
    assert_eq!(office.tick("28 08:00").await.as_deref(), Some("28 08:15"));
    assert!(started(&office).is_empty());
    {
        let checks = office.host.checks.lock().expect("checks");
        let check = &checks[0];
        assert_eq!(
            (check.automation.as_str(), check.file.as_str()),
            ("news", "prices.py")
        );
        assert_eq!(
            (check.text.as_str(), &check.runner, check.trial),
            (TEXT, &python(), false)
        );
    }

    office.tick("28 08:15").await;
    assert_eq!(started(&office), ["c"]);
    office.host.is(1, done("Fine.", 0));
    // One that went and came back is not new.
    office.tick("28 08:30").await;
    office.tick("28 08:45").await;
    assert_eq!(started(&office), ["c"]);
    let memories = office.desk.store.memories("news").expect("memories");
    let (_, last) = memories.last().expect("a check");
    assert_eq!(last.words(), "found 3, all seen before");
}

#[tokio::test]
async fn twenty_are_taken_and_the_rest_are_new_again() {
    let ids: Vec<_> = (0..25).map(|id| id.to_string()).collect();
    let ids: Vec<_> = ids.iter().map(String::as_str).collect();
    let office = office(vec![printed(&[]), printed(&ids)]);
    let new = |at: &'static str| {
        let office = &office;
        async move {
            office.tick(at).await;
            let memories = office.desk.store.memories("news").expect("memories");
            memories.last().expect("a check").1.new
        }
    };
    assert_eq!(new("28 08:00").await, 0);
    assert_eq!(new("28 08:15").await, 20);
    assert_eq!(new("28 08:30").await, 5);
    assert_eq!(new("28 08:45").await, 0);
}

#[tokio::test]
async fn five_failures_in_a_row_turn_it_off_and_no_network_is_none() {
    let bad = || failed("Traceback\nHTTP Error 503\n");
    let office = office(vec![
        printed(&["a"]),
        bad(),
        bad(),
        printed(&["a"]),
        bad(),
        Checked::Offline,
        bad(),
        bad(),
        Checked::Printed("Hello".to_owned()),
        bad(),
    ]);
    let at = |nth: u32| format!("28 {:02}:{:02}", 8 + nth / 4, nth % 4 * 15);
    for nth in 0..9 {
        office.tick(&at(nth)).await;
        assert!(office.entry().on, "{nth}");
    }
    assert!(office.host.told().is_empty());
    office.tick(&at(9)).await;
    let entry = office.entry();
    let why = "prices.py failed with exit code 1: HTTP Error 503. It failed 5 times in a row";
    assert_eq!((entry.on, entry.off_why.as_deref()), (false, Some(why)));
    assert_eq!(
        office.host.told(),
        [format!("Automation news: Turned off: {why}")]
    );
}

#[tokio::test]
async fn a_script_or_a_program_that_is_not_the_approved_one_turns_it_off() {
    let office = office(vec![Checked::Changed(
        "python3 is another version".to_owned(),
    )]);
    office.tick("28 08:00").await;
    let entry = office.entry();
    assert_eq!(entry.off_why.as_deref(), Some("python3 is another version"));

    let office = self::office(Vec::new());
    let store = &office.desk.store;
    let path = store.script("prices.py");
    store
        .write(&path, b"#!/usr/bin/env python3\nother()\n")
        .expect("written");
    assert!(office.desk.wants(&clock("28 08:00")).expect("a look"));
    office.tick("28 08:00").await;
    assert!(office.host.checks.lock().expect("checks").is_empty());
    let entry = office.entry();
    let why = "prices.py has changed since you turned it on";
    assert_eq!((entry.on, entry.off_why.as_deref()), (false, Some(why)));
    let standing = office.desk.standing("news", Some(&entry));
    let Some(Standing::Changed(_, Some(file))) = standing else {
        panic!("{standing:?}");
    };
    assert_eq!(file, "prices.py");
}

#[tokio::test]
async fn what_a_run_that_did_not_start_was_for_is_in_the_log() {
    let office = office(vec![printed(&[]), printed(&["a"])]);
    office.tick("28 08:00").await;
    *office.host.refuses.lock().expect("refuses") = Some("no model".to_owned());
    office.tick("28 08:15").await;
    let log = office.desk.store.read_log("news").expect("a log");
    assert_eq!(log[0].outcome, Outcome::Failed);
    assert_eq!(log[0].item.as_ref().map(|item| item.id.as_str()), Some("a"));
}

use std::path::PathBuf;

use super::*;
use crate::desk::tests::clock;

const NOW: &str = "2026-12-27T20:00";

fn read(more: &str, task: &str) -> Automation {
    let text = format!(
        "---\ndescription: Read the news\ncwd: ~/news\non:\n  - cron: \"0 9 * * 1-5\"\n{more}---\n{task}\n"
    );
    Automation::parse("news", &text, Some(Path::new("/home/me"))).expect("an automation")
}

fn page(more: &str, outlook: Option<&RunOutlook>) -> String {
    let now = clock(NOW);
    let home = PathBuf::from("/home/me");
    let automation = read(more, "Read it.\n\nThen tell me.");
    let parts = sections(
        &automation,
        &[],
        outlook,
        Some(&home),
        now.timestamp(),
        &now,
    );
    printed(&parts, &uncolored)
}

fn outlook(mode: PermissionMode) -> RunOutlook {
    RunOutlook::new(mode, "test/model")
        .with_priced(true)
        .with_sandboxed(true)
}

#[test]
fn a_page_says_every_setting_and_what_is_left_at_the_default() {
    insta::assert_snapshot!(page("", Some(&outlook(PermissionMode::Manual))));
}

#[test]
fn what_the_file_sets_is_apart_from_the_defaults() {
    let more = "worktree: true\non_ask: refuse\nmodel: other/model\neffort: high\nagent: reader\n\
                permissions: all\nlimits: { cost: 1, day_runs: 1, tokens: 5, day_tokens: 9 }\n\
                missed: skip\ntell: always\n";
    let outlook = RunOutlook::new(PermissionMode::All, "other/model");
    insta::assert_snapshot!(page(more, Some(&outlook)));
}

#[test]
fn how_commands_are_allowed_follows_what_a_run_would_have() {
    // The project can ask for less than the file does.
    let manual = page(
        "permissions: all\non_ask: wait\n",
        Some(&outlook(PermissionMode::Manual)),
    );
    assert!(manual.contains("Asks you first"), "{manual}");
    assert!(manual.contains("however long that takes"), "{manual}");
    let unknown = page("on_ask: 90m\n", None);
    assert!(unknown.contains("Waits up to 90 minutes"), "{unknown}");
    assert!(unknown.contains("Yours\n"), "{unknown}");
}

#[test]
fn a_change_has_a_line_around_it_and_a_gap_between_two() {
    let old = "a\nb\nc\nd\ne\nf\ng\nh";
    let new = "a\nB\nc\nd\ne\nf\ng\ng2\nh";
    let said: Vec<String> = changes(old, new).into_iter().map(line).collect();
    assert_eq!(
        said,
        ["  a", "- b", "+ B", "  c", "…", "  g", "+ g2", "  h"]
    );
    assert!(changes(old, old).is_empty());
}

fn line(line: QuestionLine) -> String {
    match line {
        QuestionLine::Added { text } => format!("+ {text}"),
        QuestionLine::Removed { text } => format!("- {text}"),
        QuestionLine::Note { text } => text,
        other => panic!("not a line of a change: {other:?}"),
    }
}

/// Two long files that share nothing are said to be that, and not compared line by line.
#[test]
fn a_change_of_everything_is_all_of_both() {
    let long = |name: &str| {
        let lines: Vec<_> = (0..2_100).map(|at| format!("{name} {at}")).collect();
        lines.join("\n")
    };
    let said = changes(&long("old"), &long("new"));
    assert_eq!(said.len(), 4_200);
    assert_eq!(line(said[0].clone()), "- old 0");
    assert_eq!(line(said[4_199].clone()), "+ new 2099");
}

#[test]
fn times_are_said_as_near_as_they_are() {
    let now = clock(NOW);
    let said = |at: &str| time(&clock(at), &now);
    assert_eq!(said("2026-12-27T21:00"), "Today, 21:00");
    assert_eq!(said("2026-12-28T09:00"), "Tomorrow, 09:00");
    assert_eq!(said("2027-01-04T09:00"), "Mon Jan 4, 09:00");
    assert_eq!(said("2028-01-04T09:00"), "Jan 4 2028, 09:00");
    let was = |at: &str| past(clock(at).timestamp(), &now);
    assert_eq!(was("2026-12-27T09:00"), "Today 09:00");
    assert_eq!(was("2026-12-20T09:00"), "Dec 20 09:00");
    assert_eq!(was("2025-12-20T09:00"), "Dec 20 2025");
}

#[test]
fn times_of_one_day_have_their_time_each() {
    let now = clock(NOW);
    let at = ["2026-12-28T09:00", "2027-01-01T10:00"].map(clock);
    assert_eq!(times(&at, &now), "Mon Dec 28 09:00, Fri Jan 1 2027 10:00");
    assert_eq!(times(&[], &now), "Never: the time has passed");
}

#[test]
fn hidden_characters_are_spelled_out() {
    assert_eq!(spelled_out("a\tb\u{1b}\u{202e}"), "a    b<U+001B><U+202E>");
}

/// What the page says of when it starts and of what a run may do.
fn github(on: &str, more: &str, outlook: &RunOutlook) -> String {
    let text = format!(
        "---\ndescription: Look after ada/news\ncwd: ~/news\non:\n  - github: {{ repo: ada/news, \
         {on} }}\n{more}---\nLook.\n"
    );
    let home = PathBuf::from("/home/me");
    let read = Automation::parse("news", &text, Some(&home)).expect("an automation");
    let now = clock(NOW);
    let mut parts = sections(
        &read,
        &[],
        Some(outlook),
        Some(&home),
        now.timestamp(),
        &now,
    );
    parts.retain(|part| !["Task", "What it can cost"].contains(&part.title.as_str()));
    printed(&parts, &uncolored)
}

#[test]
fn one_that_fixes_checks_without_asking_says_so() {
    let auto = outlook(PermissionMode::Auto).with_reviewer(Some("test/small".to_owned()));
    let more = "worktree: true\npermissions: auto\ntell: never\n";
    insta::assert_snapshot!(github("event: ci_failed, mine: true", more, &auto));
}

#[test]
fn one_that_a_model_sends_somewhere_says_so() {
    let manual = outlook(PermissionMode::Manual).with_small_model("test/small".to_owned());
    let on = "event: commented, by: anyone";
    insta::assert_snapshot!(github(on, "goes_to: dispatch\n", &manual));
}

#[test]
fn one_that_goes_on_says_in_which_session() {
    let manual = outlook(PermissionMode::Manual).with_title(Some("Release notes".to_owned()));
    let said = page("goes_to: continue\nsession: sess_1\n", Some(&manual));
    assert!(said.contains("Your session \"Release notes\""), "{said}");
    assert!(said.contains("The session's: test/model"), "{said}");
    let said = page("goes_to: continue\n", Some(&manual));
    assert!(
        said.contains("One session, which each run goes on in"),
        "{said}"
    );
}

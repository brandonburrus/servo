use servo_agent_plugin_sdk::{KeptMemory, MemoryBy, PastPart, PastText, SlashCommand as _};

use super::*;
use crate::kept::now;
use crate::settings::Change;
use crate::slash::ReflectSlash;
use crate::testing::at_once;
use crate::testing::{Does as Do, HOUR, Screen, World, ran, replied, settings, typed};

const DAY: i64 = 24 * HOUR;
const LINE: &str = "Use pnpm, not npm";
const SAID: &str = "I said pnpm, not npm";

/// A project where the line was accepted `ago` seconds ago.
fn world(ago: i64) -> World {
    let mut settings = settings();
    settings.changes = vec![Change::Memory, Change::ContextFiles, Change::Permissions];
    let world = World::with(settings);
    let root = world.reflection.root.clone().unwrap();
    std::fs::write(root.join("AGENTS.md"), format!("# Shop\n\n- {LINE}\n")).unwrap();
    let does = Does::Line {
        line: LINE.to_owned(),
        folder: None,
        instead_of: None,
    };
    let mut line = suggest::new("ses_old", 0, does, &Shown::Said(vec![LINE.to_owned()]));
    (line.id, line.state) = ("one".to_owned(), State::Accepted);
    line.decided = Some(now() - ago);
    let kept = &world.reflection.kept;
    at_once(kept.change_suggestions(&world.reflection.project, |there| there.push(line))).unwrap();
    world
}

fn parts() -> Vec<PastPart> {
    vec![
        typed(1, "add a date picker"),
        ran(2, "cd web && npm install dayjs", true),
        replied(3, "It is there."),
        typed(4, SAID),
    ]
}

fn seen(rule: &str, command: Option<u64>, starts: Option<&str>) -> Value {
    json!({ "lessons": [
        { "kind": "said", "quotes": [{ "n": 4, "text": SAID }], "failed": null, "passed": null,
          "memory": null, "known": null, "costly": null },
    ], "used": [], "again": [
        { "rule": rule, "quotes": [{ "n": 4, "text": SAID }], "command": command,
          "starts": starts },
    ] })
}

/// Read a session that started `ago` seconds ago and has the answer `seen`.
async fn read(world: &World, id: &str, ago: i64, seen: &Value) {
    let mut past = world.had(id, ago - HOUR, parts());
    let started = jiff::Timestamp::from_second(now() - ago).unwrap();
    past.started_at = Some(started.to_string());
    world.says(seen);
    let (reflection, session) = (&world.reflection, world.session.as_ref());
    let done = reflection
        .read(Some(world.notes.as_ref()), session, &past)
        .await;
    assert_eq!(done, Ok(true));
}

async fn page(world: &World, screen: Vec<Do>) -> (String, Vec<String>) {
    let screen = Screen::doing(screen);
    let slash = ReflectSlash::On(std::sync::Arc::clone(&world.reflection));
    slash.run("", &screen, world.handle()).await.unwrap();
    let pages = screen.shown.pages.lock().unwrap();
    let servo_agent_plugin_sdk::PageContent::Browser { sheets, .. } = &pages[0].content else {
        panic!("it has rows");
    };
    let details = (0..6)
        .map(|at| crate::testing::lines(sheets.read(at, servo_agent_plugin_sdk::Sheet::Details)));
    let details = details.map(|lines| lines.join("\n")).collect();
    drop(pages);
    (screen.page(), details)
}

#[tokio::test]
async fn a_line_that_did_not_help_leads_to_a_question_before_the_command() {
    let world = world(10 * DAY);
    read(
        &world,
        "ses_a",
        5 * DAY,
        &seen("one", Some(2), Some("npm  install")),
    )
    .await;
    // Nothing else is asked: the lesson is known, and code words the rule.
    let asked = world.asked();
    assert_eq!(asked.len(), 1);
    assert!(
        asked[0]
            .instructions
            .ends_with("an empty list is a good answer.")
    );
    let input: Value = serde_json::from_str(&asked[0].input).unwrap();
    assert_eq!(input["rules"], json!([{ "id": "one", "line": LINE }]));

    let there = world.reflection.suggestions();
    let rule = Does::Rule {
        pattern: "npm install".to_owned(),
        denies: false,
    };
    assert_eq!(there.len(), 2);
    assert_eq!((&there[1].does, there[1].rank), (&rule, 0));
    assert_eq!(there[0].repeated.as_ref().unwrap().said, [SAID]);

    let (list, details) = page(&world, vec![Do::Back]).await;
    assert!(list.contains("Ask before npm install: again"), "{list}");
    assert!(list.contains("Did not help"), "{list}");
    assert!(!list.contains("Accepted"), "{list}");
    let details = details.join("\n---\n");
    for part in [
        "AGENTS.md has said this since",
        "and you had to say it again on",
        "\"Use pnpm, not npm\"",
        "# What ran\ncd web && npm install dayjs",
        "You said it again on",
    ] {
        assert!(details.contains(part), "{part}: {details}");
    }

    // Once they do not want it, it does not come back.
    let kept = &world.reflection.kept;
    kept.change_suggestions(&world.reflection.project, |there| {
        there[1].state = State::Declined;
    })
    .await
    .unwrap();
    read(
        &world,
        "ses_b",
        4 * DAY,
        &seen("one", Some(2), Some("npm install")),
    )
    .await;
    assert_eq!(world.reflection.suggestions().len(), 2);
}

#[tokio::test]
async fn without_a_command_it_is_only_told() {
    let world = world(10 * DAY);
    read(&world, "ses_a", 5 * DAY, &seen("one", None, None)).await;
    let there = world.reflection.suggestions();
    assert_eq!(there.len(), 1);
    assert!(there[0].repeated.is_some());
}

#[tokio::test]
async fn a_line_that_did_not_help_can_become_a_hook() {
    let mut world = world(10 * DAY);
    let mut settings = world.reflection.settings.clone();
    settings.changes.push(Change::Hooks);
    world.reflection = world.set(settings);
    let answer = |command: Option<u64>, runs: &str| {
        let seen = seen("one", command, command.map(|_| "npm install"));
        let note = json!({ "notes": [{
            "id": 0, "keep": true, "name": "a", "about": "Use pnpm", "details": "",
            "all_said": true, "changes": "new", "for": "everybody", "stops": "no",
            "command": "", "always_runs": runs,
        }] });
        (seen, note)
    };
    let look = async |id: &str, (seen, note): (Value, Value)| {
        let mut past = world.had(id, 5 * DAY - HOUR, {
            let mut parts = parts();
            parts.insert(3, ran(4, "task fmt", true));
            parts[4].seq = 5;
            parts
        });
        past.started_at =
            Some((jiff::Timestamp::from_second(now() - 5 * DAY).unwrap()).to_string());
        let text = seen.to_string().replace("\"n\":4", "\"n\":5");
        world.says(&serde_json::from_str(&text).unwrap());
        world.says(&note);
        let (reflection, session) = (&world.reflection, world.session.as_ref());
        let done = reflection
            .read(Some(world.notes.as_ref()), session, &past)
            .await;
        assert_eq!(done, Ok(true));
    };
    // Without a command the files still say it already.
    look("ses_a", answer(None, "")).await;
    assert_eq!(world.reflection.suggestions().len(), 1);
    look("ses_b", answer(None, "task fmt")).await;
    let there = world.reflection.suggestions();
    let hook = Does::Hook {
        command: "task fmt".to_owned(),
        from: None,
    };
    assert_eq!((there.len(), &there[1].does), (2, &hook));
    // A question before a command that went against it comes first.
    let asked = world.asked().len();
    look("ses_c", answer(Some(2), "task fmt")).await;
    assert_eq!(world.asked().len(), asked + 1);
    assert_eq!(
        world.reflection.suggestions()[2].says(),
        "Ask before npm install"
    );
}

#[tokio::test]
async fn only_a_session_that_had_the_line_and_within_thirty_days_counts() {
    let nothing = json!({ "lessons": [], "used": [] });
    for (accepted, started) in [(3 * DAY, 5 * DAY), (40 * DAY, 5 * DAY)] {
        let world = world(accepted);
        read(&world, "ses_a", started, &nothing).await;
        let asked = &world.asked()[0];
        assert!(!asked.instructions.contains("`again`"), "{accepted}");
        assert!(!asked.input.contains("\"rules\""));
    }
    // It was taken out of the file since.
    let world = world(10 * DAY);
    let root = world.reflection.root.clone().unwrap();
    std::fs::write(root.join("AGENTS.md"), "# Shop\n").unwrap();
    read(&world, "ses_a", 5 * DAY, &nothing).await;
    assert!(!world.asked()[0].instructions.contains("`again`"));
}

#[tokio::test]
async fn a_memory_that_did_not_help_leads_to_one_too() {
    let world = world(40 * DAY);
    world.note("pnpm", LINE, MemoryBy::Reflection);
    let mut start = SessionMemory::new("pnpm");
    start.listed = true;
    world.notes.start.lock().unwrap().push(start);
    let mut seen = seen("pnpm", Some(2), Some("npm install"));
    seen["lessons"][0]["known"] = json!("pnpm");
    read(&world, "ses_a", 5 * DAY, &seen).await;
    assert_eq!(world.reflection.suggestions().len(), 2);
    let (_, details) = page(&world, vec![Do::Back]).await;
    let details = details.join("\n");
    assert!(details.contains("A memory says this, and you had to say it again on"));
}

#[test]
fn what_does_not_stand_in_the_session_counts_for_nothing() {
    let text = Text::new(PastText::new(parts(), 4), u64::MAX, 0);
    let rules = [Rule {
        id: "one".to_owned(),
        says: LINE.to_owned(),
        file: None,
    }];
    let ran = |command, starts| {
        let (found, dropped) = check(&seen("one", command, starts).to_string(), &text, &rules);
        assert!(dropped.is_empty());
        found[0].ran.clone().map(|(_, starts)| starts)
    };
    assert_eq!(
        ran(Some(2), Some("npm install")).as_deref(),
        Some("npm install")
    );
    assert_eq!(ran(Some(2), Some("cd web")).as_deref(), Some("cd web"));
    for (command, starts) in [
        (Some(2), Some("yarn add")),
        // It is no command there, but part of one.
        (Some(2), Some("install dayjs")),
        (Some(2), Some("npm install dayjs --force")),
        (Some(2), Some("")),
        (Some(2), None),
        (Some(3), Some("npm install")),
        (None, Some("npm install")),
    ] {
        assert_eq!(ran(command, starts), None, "{command:?} {starts:?}");
    }

    let why = |answer: Value| check(&answer.to_string(), &text, &rules);
    assert_eq!(why(seen("other", None, None)), (Vec::new(), vec![NO_RULE]));
    let mut made_up = seen("one", None, None);
    made_up["again"][0]["quotes"][0]["text"] = json!("never use npm");
    assert_eq!(why(made_up), (Vec::new(), vec![NOT_SAID]));
    let old = Text::new(PastText::new(parts(), 4), u64::MAX, 4);
    let said = seen("one", None, None).to_string();
    assert_eq!(check(&said, &old, &rules), (Vec::new(), Vec::new()));
}

#[test]
fn a_memory_for_every_project_is_none_of_this_one() {
    let mut note = KeptMemory::new("pnpm", LINE, MemoryBy::Reflection, "digest");
    note.everywhere = true;
    let mut start = SessionMemory::new("pnpm");
    (start.listed, start.everywhere) = (true, true);
    assert!(listed(&Memories::new(vec![note]), &[start]).is_empty());
}

#[test]
fn a_rule_has_one_command_of_the_line() {
    let line = "cd web && npm install dayjs; npm test";
    for (starts, is) in [
        ("npm install", Some("npm install")),
        ("cd web && npm install", Some("npm install")),
        ("cd web && npm install dayjs;", Some("npm install dayjs")),
        ("npm install dayjs; npm test", None),
        ("cd web", Some("cd web")),
        ("cd web && cd lib", None),
        ("install dayjs", None),
        ("npm run", None),
        ("", None),
    ] {
        assert_eq!(super::start_in(line, starts).as_deref(), is, "{starts}");
    }
}

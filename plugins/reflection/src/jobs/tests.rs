use std::fs;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use servo_agent_plugin_sdk::{PastPart, PastSession, PastText, SlashCommand as _};

use super::*;
use crate::settings::Change;
use crate::slash::ReflectSlash;
use crate::suggest::{Does, State, Suggestion, file_edit};
use crate::testing::{
    Does as Do, HOUR, RELEASE, Screen, World, drawn, lines, ran, replied, settings, typed,
};

const DO: &str = "1. Run `task schema`.";

fn world() -> World {
    let mut settings = settings();
    settings.changes = vec![Change::Skills];
    World::with(settings)
}

/// A field that is added, with what goes with it.
fn did_at(at: u64) -> Vec<PastPart> {
    vec![
        typed(at, "add the field"),
        ran(at + 1, &format!("rg field{at} sdk"), true),
        ran(at + 2, "task schema", true),
        ran(at + 3, "task types", false),
        ran(at + 4, "cd app && npm run types", true),
        ran(at + 5, "cargo test -p sdk 2>&1 | tail", true),
        replied(at + 6, "Done."),
    ]
}

fn seen(times: &Value, before: Option<&str>) -> Value {
    json!({ "lessons": [], "used": [], "jobs": [
        { "what": "Add a field to a wire type", "times": times, "before": before },
    ] })
}

fn wrote(same_as: Option<&str>, name: &str, says: &str) -> Value {
    json!({ "same_as": same_as, "name": name, "description": says, "instructions":
        if says.is_empty() { "" } else { DO } })
}

async fn read(world: &World, past: &PastSession) -> String {
    let (reflection, session) = (&world.reflection, world.session.as_ref());
    let done = reflection
        .read(Some(world.notes.as_ref()), session, past)
        .await;
    assert_eq!(done, Ok(true));
    let passes = reflection.kept.about(&past.id).unwrap().passes;
    passes.last().expect("a pass").dropped.join("\n")
}

fn skill(one: &Suggestion) -> &Skill {
    match &one.does {
        Does::Skill(skill) => skill,
        other => panic!("{other:?}"),
    }
}

fn time(lines: &[&str]) -> Time {
    let parts = lines.iter().zip(1..).map(|(line, n)| ran(n, line, true));
    let text = Text::new(PastText::new(parts.collect(), 99), 100_000, 0);
    Time::ran(&text, &(1..=99).collect::<Vec<_>>())
}

#[test]
fn a_job_has_steps_that_passed() {
    let text = Text::new(PastText::new(did_at(1), 7), 100_000, 0);
    let found = |times: Value| check(&seen(&times, None).to_string(), &text);
    assert_eq!(found(json!([[6, 3, 5]]))[0].times, [[3, 5, 6]]);
    // One that failed, one that only looks, a message, and nothing.
    for times in [
        json!([[3, 4, 5]]),
        json!([[2, 3, 5]]),
        json!([[1, 3, 5]]),
        json!([]),
    ] {
        assert!(found(times.clone()).is_empty(), "{times}");
    }
    assert!(check("no", &text).is_empty());

    let job = steps(&time(&[
        "task schema",
        "git status; git add src && ./scripts/types.sh out",
        "npm run build",
        "cargo test --no-verify",
        "TOKEN=abc deploy",
    ]));
    assert_eq!(
        job,
        ["task schema", "git add", "types.sh out", "npm run build"],
        "neither a value nor a check that is off"
    );
}

#[test]
fn it_is_the_same_job_when_the_steps_come_in_the_same_order() {
    let first = time(&["task schema", "task types", "cargo test -p sdk"]);
    let same = ["task schema -f", "git add .", "task types", "cargo test"];
    assert!(is_same(&first, &time(&same)));
    assert!(!is_same(
        &first,
        &time(&["cargo test", "task types", "task schema"])
    ));
    assert!(!is_same(&first, &time(&["task schema", "task types"])));
}

#[tokio::test]
async fn the_second_time_it_becomes_a_skill_that_the_owner_accepts() {
    let world = world();
    let first = world.had("ses_1", 30 * HOUR, did_at(1));
    world.says(&seen(&json!([[3, 5, 6]]), None));
    let why = read(&world, &first).await;
    assert!(why.contains("came up only once"), "{why}");
    let noted = world.reflection.kept.noted("/work/shop").unwrap();
    assert!(noted[0].came == Came::Job && noted[0].messages == [3, 5, 6]);

    let second = world.had("ses_2", 5 * HOUR, did_at(4));
    world.says(&seen(&json!([[6, 8, 9]]), Some(&noted[0].id)));
    world.says(&wrote(None, "Not a name", "Adds a field"));
    world.says(&wrote(None, "add-field", "Adds a field"));
    assert_eq!(read(&world, &second).await, "");
    let asked = world.asked();
    assert!(asked[1].instructions.ends_with(LOOKS));
    let input: Value = serde_json::from_str(&asked[1].input).unwrap();
    assert_eq!(
        input["jobs_before"][0]["what"],
        "Add a field to a wire type"
    );
    let input: Value = serde_json::from_str(&asked[3].input).unwrap();
    assert_eq!(input["times"][0]["user_typed"][0], "add the field");
    let commands = &input["times"][1]["commands_that_passed"];
    assert_eq!(commands[1], "cd app && npm run types");
    assert!(input["skills"][0].get("text").is_none());
    assert_eq!(input["skills"][1]["text"], RELEASE);
    let why = input["wrong"]["why"].as_str().unwrap();
    assert!(why.contains("lowercase"), "{why}");

    let there = world.reflection.suggestions();
    let row: &'static str = format!("suggestion:{}", there[0].id).leak();
    let slash = ReflectSlash::On(Arc::clone(&world.reflection));
    let screen = Screen::doing([Do::Act("edit", row), Do::Act("accept", row)]);
    screen.set.refuses.store(true, Ordering::SeqCst);
    slash.run("", &screen, world.handle()).await.unwrap();
    assert!(!screen.told().is_empty(), "the host refused it");
    let screen = Screen::doing([Do::Act("accept", row)]);
    slash.run("", &screen, world.handle()).await.unwrap();
    let root = world.reflection.root.clone().unwrap();
    let file = fs::read_to_string(root.join(".servo/skills/add-field/SKILL.md")).unwrap();
    assert_eq!(file, skill(&there[0]).text);

    let pages = screen.shown.pages.lock().unwrap();
    assert!(drawn(&pages[0]).contains("- add-field: new skill"));
    let servo_agent_plugin_sdk::PageContent::Browser { browser, sheets } = &pages[0].content else {
        panic!("it has rows");
    };
    let actions = browser.rows[1].actions.iter();
    let actions: Vec<&str> = actions.map(|action| &*action.id).collect();
    assert_eq!(actions, ["accept", "review", "decline", "open"]);
    let page = lines(sheets.read(1, servo_agent_plugin_sdk::Sheet::Details)).join("\n");
    for says in [
        "+name: add-field",
        "Add a field to a wire type, on ",
        "# What ran the last time\ntask schema\ncd app && npm run types",
    ] {
        assert!(page.contains(says), "{says} in {page}");
    }
}

#[tokio::test]
async fn other_steps_under_the_same_name_do_not_count() {
    let world = world();
    let mut parts = did_at(1);
    parts.extend([
        typed(10, "and that one"),
        ran(11, "make one", true),
        ran(12, "make two", true),
        ran(13, "make three", true),
    ]);
    let past = world.had("ses_1", 5 * HOUR, parts);
    world.says(&seen(&json!([[3, 5, 6], [11, 12, 13]]), None));
    assert!(read(&world, &past).await.contains("only once"));
    let noted = world.reflection.kept.noted("/work/shop").unwrap();
    assert_eq!(noted[0].messages, [11, 12, 13], "the last one waits");
}

#[tokio::test]
async fn one_that_is_there_is_changed_or_left_alone() {
    let world = world();
    let root = world.reflection.root.clone().unwrap();
    let next = async |at: usize, answers: &[Value]| {
        let mut parts = did_at(1);
        parts.extend(did_at(11));
        let past = world.had(&format!("ses_{at}"), 5 * HOUR, parts);
        world.says(&seen(&json!([[3, 5, 6], [13, 15, 16]]), None));
        answers.iter().for_each(|answer| world.says(answer));
        read(&world, &past).await
    };
    let covers = next(1, &[wrote(Some("mine"), "", "")]).await;
    assert!(covers.contains("covers it"), "{covers}");
    assert!(
        next(2, &[wrote(None, "", "")])
            .await
            .contains("no skill would")
    );
    assert!(next(3, &[json!("no")]).await.contains("gave no skill"));
    let mut off = wrote(None, "a", "It is");
    off["instructions"] = json!("Run `git commit --no-verify`.");
    let mut large = wrote(None, "a", "It is");
    large["instructions"] = json!("x".repeat(17_000));
    let wrong = [
        [
            wrote(Some("mine"), "", "It is"),
            wrote(None, "mine", "It is"),
        ],
        [
            wrote(None, "a", &"x".repeat(501)),
            wrote(None, "a", "It \u{202e}is"),
        ],
        [off, large],
    ];
    for (at, answers) in wrong.iter().enumerate() {
        let why = next(at + 4, answers).await;
        assert!(why.contains("does not work"), "{at}: {why}");
    }
    assert!(world.reflection.suggestions().is_empty());

    let better = wrote(Some("release"), "", "Ships a version");
    assert_eq!(next(9, std::slice::from_ref(&better)).await, "");
    let there = world.reflection.suggestions();
    let one = skill(&there[0]);
    assert!(one.text.contains("user-invocable: false"), "{}", one.text);
    assert_eq!(one.old.as_deref(), Some(RELEASE));
    assert!(file_edit(&root, &there[0].does).is_err(), "it is gone");
    let file = root.join(&one.file);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, RELEASE).unwrap();
    assert!(file_edit(&root, &there[0].does).unwrap().is_some());

    let kept = &world.reflection.kept;
    kept.change_suggestions("/work/shop", |there| there[0].state = State::Declined)
        .await
        .unwrap();
    let again = next(10, &[better]).await;
    assert!(again.contains("declined it"), "{again}");
    let asked = world.asked();
    assert!(asked[asked.len() - 2].input.contains("A skill release: "));
}

#[tokio::test]
async fn every_job_of_a_session_is_taken_up() {
    let world = world();
    let parts = [did_at(1), did_at(11), did_at(21)].concat();
    let past = world.had("ses_1", 5 * HOUR, parts);
    let ran = |at: u64| vec![at + 2, at + 4, at + 5];
    let one = |what: &str, times: Value| json!({ "what": what, "times": times, "before": null });
    world.says(&json!({ "lessons": [], "used": [], "jobs": [
        one("Something else", json!([ran(1)])),
        one("Add a field to a wire type", json!([ran(11), ran(21)])),
    ] }));
    world.says(&wrote(None, "wire-field", "Adds a field"));
    assert!(read(&world, &past).await.contains("only once so far"));
    assert_eq!(skill(&world.reflection.suggestions()[0]).name, "wire-field");
    let noted = world.reflection.kept.noted("/work/shop").unwrap();
    assert_eq!((noted.len(), &*noted[0].messages), (1, &ran(1)[..]));
}

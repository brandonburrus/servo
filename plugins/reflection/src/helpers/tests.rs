use std::fs;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use servo_agent_plugin_sdk::{PastPart, PastSession, PastText, PastWhat, SlashCommand as _};

use super::*;
use crate::by_hand;
use crate::settings::Change;
use crate::slash::ReflectSlash;
use crate::suggest::{Does, State, Suggestion, file_edit};
use crate::testing::{
    Agents, Does as Do, HOUR, Screen, TIDIER, World, drawn, lines, replied, settings, told, typed,
};

const ASKS: &str = "have another agent look for race conditions, change nothing";

fn world() -> World {
    let mut settings = settings();
    settings.changes = vec![Change::Agents];
    World::with(settings)
}

fn asked_at(at: u64) -> Vec<PastPart> {
    vec![
        typed(at, ASKS),
        reading(told(at + 1, "Look for races", 3)),
        replied(at + 2, "None."),
    ]
}

fn reading(part: PastPart) -> PastPart {
    let PastWhat::Agent(task) = part.what else {
        return part;
    };
    PastPart::new(part.seq, PastWhat::Agent(task.with_read_only(true)))
}

fn seen(times: &Value, before: Option<&str>) -> Value {
    json!({ "lessons": [], "used": [], "helpers": [
        { "what": "Look for race conditions", "times": times, "before": before },
    ] })
}

fn wrote(same_as: Option<&str>, name: &str, says: &str) -> Value {
    json!({ "same_as": same_as, "name": name, "description": says,
        "instructions": says, "read_only": false })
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

fn helper(one: &Suggestion) -> &Helper {
    match &one.does {
        Does::Agent(helper) => helper,
        other => panic!("{other:?}"),
    }
}

#[test]
fn only_an_agent_that_the_owner_asked_for_counts() {
    let defined = PastPart::new(
        9,
        PastWhat::Agent(
            servo_agent_plugin_sdk::PastTask::new("Tidy")
                .with_definition(Some("tidier".to_owned())),
        ),
    );
    let mut parts = asked_at(1);
    parts.extend([typed(5, "thanks"), typed(8, "ask @tidier"), defined]);
    let text = Text::new(PastText::new(parts, 9), 100_000, 0);
    let found = |times: Value| check(&seen(&times, None).to_string(), &text);
    assert_eq!(found(json!([[1], [1]]))[0].times, [[1]]);
    // No agent came of it, one from a definition, and a message that is none.
    for times in [json!([[5]]), json!([[8]]), json!([[2]]), json!([])] {
        assert!(found(times.clone()).is_empty(), "{times}");
    }
    assert!(check("no", &text).is_empty());
}

#[tokio::test]
async fn the_second_time_it_becomes_a_definition_that_the_owner_accepts() {
    let world = world();
    let first = world.had("ses_1", 30 * HOUR, asked_at(1));
    world.says(&seen(&json!([[1]]), None));
    let why = read(&world, &first).await;
    assert!(why.contains("such an agent only once"), "{why}");
    let noted = world.reflection.kept.noted("/work/shop").unwrap();
    assert!(noted[0].came == by_hand::Came::Helper && noted[0].messages == [1]);

    let second = world.had("ses_2", 5 * HOUR, asked_at(4));
    world.says(&seen(&json!([[4]]), Some(&noted[0].id)));
    world.says(&wrote(None, "Not a name", "Looks for races"));
    world.says(&wrote(None, "race-reviewer", "Looks for races"));
    assert_eq!(read(&world, &second).await, "");
    let asked = world.asked();
    let both = format!("{}{LOOKS}", by_hand::TOLD);
    assert!(asked[1].instructions.ends_with(&both));
    assert!(!asked[1].instructions.contains("by_hand"));
    let input: Value = serde_json::from_str(&asked[1].input).unwrap();
    assert_eq!(
        input["helpers_before"][0]["what"],
        "Look for race conditions"
    );
    assert_eq!(input["session"][1]["agent_was_told"], "Look for races");
    let input: Value = serde_json::from_str(&asked[3].input).unwrap();
    assert_eq!(input["times"][0]["user_typed"][0], ASKS);
    assert_eq!(input["times"][1]["agents_were_told"][0]["read_only"], true);
    assert!(input["agents"][0].get("text").is_none());
    assert_eq!(input["agents"][1]["text"], TIDIER);
    assert!(
        input["wrong"]["why"]
            .as_str()
            .unwrap()
            .contains("lowercase")
    );

    let there = world.reflection.suggestions();
    let one = helper(&there[0]);
    assert!(one.read_only, "each was started that way");
    let row: &'static str = format!("suggestion:{}", there[0].id).leak();
    let screen = Screen::doing([
        Do::Act("edit", row),
        Do::Act("accept", row),
        Do::Act("accept", row),
    ]);
    screen.set.refuses.store(true, Ordering::SeqCst);
    let slash = ReflectSlash::On(Arc::clone(&world.reflection));
    slash.run("", &screen, world.handle()).await.unwrap();
    assert!(!screen.told().is_empty(), "the host refused it");
    screen.set.refuses.store(false, Ordering::SeqCst);
    let screen = Screen::doing([Do::Act("accept", row)]);
    slash.run("", &screen, world.handle()).await.unwrap();
    let root = world.reflection.root.clone().unwrap();
    let file = fs::read_to_string(root.join(".servo/agents/race-reviewer.md")).unwrap();
    assert_eq!(file, one.text);

    let pages = screen.shown.pages.lock().unwrap();
    assert!(drawn(&pages[0]).contains("- race-reviewer: new agent"));
    let servo_agent_plugin_sdk::PageContent::Browser { browser, sheets } = &pages[0].content else {
        panic!("it has rows");
    };
    let actions = browser.rows[1].actions.iter();
    let actions: Vec<&str> = actions.map(|action| &*action.id).collect();
    assert_eq!(actions, ["accept", "review", "decline", "open"]);
    let page = lines(sheets.read(1, servo_agent_plugin_sdk::Sheet::Details)).join("\n");
    for says in [
        "This agent changes no files.",
        "+name: race-reviewer",
        "# You asked for it by hand\nLook for race conditions, on ",
        ASKS,
    ] {
        assert!(page.contains(says), "{says} in {page}");
    }
}

#[tokio::test]
async fn one_that_is_there_is_changed_or_left_alone() {
    let world = world();
    let root = world.reflection.root.clone().unwrap();
    let next = async |at: usize, answers: &[Value]| {
        let mut parts = asked_at(1);
        parts.extend(asked_at(5));
        let past = world.had(&format!("ses_{at}"), 5 * HOUR, parts);
        world.says(&seen(&json!([[1], [5]]), None));
        answers.iter().for_each(|answer| world.says(answer));
        read(&world, &past).await
    };
    let covers = next(1, &[wrote(Some("mine"), "", "")]).await;
    assert!(covers.contains("covers it"), "{covers}");
    assert!(
        next(2, &[wrote(None, "", "")])
            .await
            .contains("no agent definition would")
    );
    assert!(next(3, &[json!("no")]).await.contains("gave no agent"));
    let long = "x".repeat(501);
    let wrong = [
        [
            wrote(Some("mine"), "", "It is"),
            wrote(None, "mine", "It is"),
        ],
        [wrote(None, "a", &long), wrote(None, "a", "It \u{202e}is")],
        [
            wrote(None, "a", &"x".repeat(17_000)),
            wrote(Some("none"), "", "It is"),
        ],
    ];
    for (at, answers) in wrong.iter().enumerate() {
        let why = next(at + 4, answers).await;
        assert!(why.contains("does not work"), "{at}: {why}");
    }
    assert!(world.reflection.suggestions().is_empty());

    assert_eq!(
        next(9, &[wrote(Some("tidier"), "", "Tidies after a change")]).await,
        ""
    );
    let there = world.reflection.suggestions();
    let one = helper(&there[0]);
    assert!(
        one.read_only && one.text.contains("model: small"),
        "{}",
        one.text
    );
    assert_eq!(one.old.as_deref(), Some(TIDIER));
    let file = root.join(&one.file);
    assert!(file_edit(&root, &there[0].does).is_err(), "it is gone");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, TIDIER).unwrap();
    assert!(file_edit(&root, &there[0].does).unwrap().is_some());
    fs::write(&file, &one.text).unwrap();
    assert_eq!(file_edit(&root, &there[0].does), Ok(None));
    let new = Helper {
        old: None,
        text: "x".to_owned(),
        ..one.clone()
    };
    assert!(
        file_edit(&root, &Does::Agent(new))
            .unwrap_err()
            .contains("by now")
    );

    let kept = &world.reflection.kept;
    kept.change_suggestions("/work/shop", |there| there[0].state = State::Declined)
        .await
        .unwrap();
    let again = next(10, &[wrote(Some("tidier"), "", "Tidies after a change")]).await;
    assert!(again.contains("declined it"), "{again}");
    let asked = world.asked();
    assert!(
        asked[asked.len() - 2]
            .input
            .contains("An agent definition tidier: ")
    );
}

#[test]
fn a_definition_needs_instructions_and_a_place_in_the_project() {
    let sources = Agents("/work".into());
    let root = Path::new("/work");
    let file = root.join(".servo/agents/a.md");
    let bare = "---\nname: a\ndescription: b\n---\n";
    let done = checked(&sources, root, &file, bare, None);
    assert_eq!(done, Err("it has no instructions".to_owned()));
    let text = format!("{bare}Do it.\n");
    assert!(checked(&sources, root, Path::new("/a.md"), &text, None).is_err());
    assert_eq!(
        checked(&sources, root, &file, &text, None).unwrap().text,
        text
    );
}

#[tokio::test]
async fn every_helper_of_a_session_is_taken_up() {
    let world = world();
    let parts = [asked_at(1), asked_at(11), asked_at(21)].concat();
    let past = world.had("ses_1", 5 * HOUR, parts);
    let one = |what: &str, times: Value| json!({ "what": what, "times": times, "before": null });
    world.says(&json!({ "lessons": [], "used": [], "helpers": [
        one("Look at names", json!([[1]])),
        one("Look for race conditions", json!([[11], [21]])),
    ] }));
    world.says(&wrote(None, "racer", "Looks for races"));
    assert!(read(&world, &past).await.contains("only once so far"));
    assert_eq!(helper(&world.reflection.suggestions()[0]).name, "racer");
    let noted = world.reflection.kept.noted("/work/shop").unwrap();
    assert_eq!((noted.len(), &*noted[0].messages), (1, &[1][..]));
}

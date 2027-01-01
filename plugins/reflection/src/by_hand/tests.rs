use std::sync::Arc;

use servo_agent_plugin_sdk::{PastPart, PastSession, PastText, SlashCommand as _};

use super::*;
use crate::kept::Shown;
use crate::settings::Change;
use crate::slash::ReflectSlash;
use crate::suggest::{Does, State, Suggestion, file_edit};
use crate::testing::{
    Does as Do, Flows, HOUR, Screen, World, drawn, lines, pasted, ran, replied, settings, told,
    typed,
};

const LOOP: &str = "---\nname: until-clean\ndescription: Review and fix\nlimits: none\n---\n\n\
     # Review\n# Fix\n- run: npm test";

fn world() -> World {
    let mut settings = settings();
    settings.changes = vec![Change::Workflows];
    World::with(settings)
}

/// Three rounds of the same work.
fn rounds() -> Vec<PastPart> {
    vec![
        typed(1, "review the cart"),
        told(2, "Review src/cart.js", 9),
        replied(3, "Two problems."),
        typed(4, "fix them, then review again"),
        ran(5, "npm test", true),
        ran(6, "npm run lint", false),
        typed(7, "once more"),
        told(8, "Review it again", 4),
        typed(9, "thanks"),
    ]
}

/// Two agents for one message.
fn stages(at: u64) -> Vec<PastPart> {
    vec![
        typed(at, "have one agent plan it and another write it"),
        told(at + 1, "Plan it", 2),
        told(at + 2, "Write it", 3),
    ]
}

fn seen(times: Value, rounds: Value, before: Option<&str>) -> Value {
    json!({ "lessons": [], "used": [], "by_hand": [
        { "what": "Review, then fix", "times": times, "rounds": rounds, "before": before },
    ] })
}

fn wrote(same_as: Option<&str>, text: &str) -> Value {
    json!({ "same_as": same_as, "text": text })
}

async fn read(world: &World, past: &PastSession) {
    let (reflection, session) = (&world.reflection, world.session.as_ref());
    let done = reflection
        .read(Some(world.notes.as_ref()), session, past)
        .await;
    assert_eq!(done, Ok(true));
}

fn flow(one: &Suggestion) -> &Flow {
    match &one.does {
        Does::Workflow(flow) => flow,
        other => panic!("{other:?}"),
    }
}

fn dropped(world: &World, past: &PastSession) -> String {
    let passes = world.reflection.kept.about(&past.id).unwrap().passes;
    passes.last().expect("a pass").dropped.join("\n")
}

#[test]
fn only_messages_that_the_owner_typed_make_a_plan() {
    let mut parts = rounds();
    parts.push(pasted(10, "review it"));
    let text = Text::new(PastText::new(parts, 10), 100_000, 0);
    let plans = |times: Value, rounds: Value| check(&seen(times, rounds, None).to_string(), &text);
    let good = plans(json!([[7, 1, 4]]), json!([1, 4, 7]));
    assert_eq!(good[0].times, [[1, 4, 7]]);
    assert!(good[0].has_rounds);
    // Two rounds are not enough, nor is one that is in no message of the time.
    assert!(!plans(json!([[1, 4, 7]]), json!([1, 4]))[0].has_rounds);
    assert!(!plans(json!([[1, 4, 7]]), json!([1, 4, 9]))[0].has_rounds);
    // Two messages with one agent, a paste, a reply, and nothing.
    for times in [
        json!([[1, 4]]),
        json!([[1, 4, 10]]),
        json!([[1, 4, 3]]),
        json!([]),
    ] {
        assert!(plans(times.clone(), json!([])).is_empty(), "{times}");
    }
    // One message counts for one time.
    assert_eq!(
        plans(json!([[1, 4, 7], [4, 7, 9]]), json!([]))[0]
            .times
            .len(),
        1
    );
    let old = Text::new(PastText::new(rounds(), 9), 100_000, 9);
    let answer = seen(json!([[1, 4, 7]]), json!([]), None).to_string();
    assert!(check(&answer, &old).is_empty(), "all of it was looked at");

    let agents = Text::new(PastText::new(stages(1), 3), 100_000, 0);
    let answer = seen(json!([[1]]), json!([]), None).to_string();
    assert_eq!(check(&answer, &agents).len(), 1);
    assert!(check("no", &agents).is_empty());
}

#[test]
fn limits_are_added_and_take_the_place_of_others() {
    let text = "---\nname: a\nlimits:\n  cost: 900\ninputs:\n  b: c\n---\n# A\nlimits: stay\n";
    let want = "---\nname: a\ninputs:\n  b: c\nlimits: { requests: 30 }\n---\n# A\nlimits: stay\n";
    assert_eq!(with_limits(text, 30).as_deref(), Some(want));
    assert_eq!(with_limits("# A", 30), None);
    assert_eq!(with_limits("---\nname: a", 30), None);
}

#[tokio::test]
async fn rounds_become_a_workflow_at_once_and_the_owner_accepts_it() {
    let world = world();
    let past = world.had("ses_1", 5 * HOUR, rounds());
    world.says(&seen(json!([[1, 4, 7]]), json!([1, 4, 7]), None));
    world.says(&wrote(None, &LOOP.replace("npm test", "npm run lint")));
    world.says(&wrote(None, LOOP));
    read(&world, &past).await;

    let asked = world.asked();
    assert_eq!(asked.len(), 3);
    assert!(asked[0].instructions.ends_with(&format!("{TOLD}{LOOKS}")));
    let first: Value = serde_json::from_str(&asked[0].input).unwrap();
    assert_eq!(first["session"][1]["agent_was_told"], "Review src/cart.js");
    assert_eq!(first["workflows"][0]["name"], "ship");
    assert!(asked[1].instructions.ends_with("THE GUIDE"));
    let second: Value = serde_json::from_str(&asked[1].input).unwrap();
    let time = &second["times"][0];
    assert_eq!(time["user_typed"][2], "once more");
    assert_eq!(time["agents_were_told"][1]["task"], "Review it again");
    assert_eq!(time["commands_that_passed"], json!(["npm test"]));
    let third: Value = serde_json::from_str(&asked[2].input).unwrap();
    let why = third["wrong"]["why"].as_str().unwrap();
    assert!(why.contains("npm run lint"), "a command that failed: {why}");

    let there = world.reflection.suggestions();
    let one = flow(&there[0]);
    // Nine and four of the agents, one reply, and two commands, three times.
    assert!(
        one.text.contains("limits: { requests: 48 }\n---"),
        "{}",
        one.text
    );
    assert_eq!((one.outline.len(), &one.old), (2, &None));

    let row: &'static str = format!("suggestion:{}", there[0].id).leak();
    let screen = Screen::doing([Do::Act("edit", row), Do::Act("accept", row)]);
    let slash = ReflectSlash::On(Arc::clone(&world.reflection));
    slash.run("", &screen, world.handle()).await.unwrap();
    let root = world.reflection.root.clone().unwrap();
    let file = fs::read_to_string(root.join(file_of("until-clean"))).unwrap();
    assert_eq!(file, one.text);
    let pages = screen.shown.pages.lock().unwrap();
    assert!(drawn(&pages[0]).contains("- until-clean: new workflow"));
    let servo_agent_plugin_sdk::PageContent::Browser { browser, sheets } = &pages[0].content else {
        panic!("it has rows");
    };
    let actions = browser.rows[1].actions.iter();
    let actions: Vec<&str> = actions.map(|action| &*action.id).collect();
    assert_eq!(actions, ["accept", "review", "decline", "open"]);
    let page = lines(sheets.read(1, servo_agent_plugin_sdk::Sheet::Details)).join("\n");
    for says in [
        "Review and fix\n# Its steps\nReview\nFix\n",
        "+# Review",
        "# What you did by hand\nReview, then fix, on ",
        "\"once more\"",
        "told its agents",
    ] {
        assert!(page.contains(says), "{says} in {page}");
    }
}

#[tokio::test]
async fn anything_else_counts_the_second_time() {
    let world = world();
    let kept = &world.reflection.kept;
    let first = world.had("ses_1", 30 * HOUR, stages(1));
    world.says(&seen(json!([[1]]), json!([]), None));
    read(&world, &first).await;
    assert!(dropped(&world, &first).contains("only once so far"));
    let noted = kept.noted("/work/shop").unwrap();
    assert_eq!((noted.len(), &*noted[0].messages), (1, &[1][..]));

    // The session goes on, and the same time is named again.
    let mut more = stages(1);
    more.push(typed(5, "and quickly"));
    let first = world.had("ses_1", 20 * HOUR, more);
    let id = noted[0].id.clone();
    world.says(&seen(json!([[1, 5]]), json!([]), Some(&id)));
    read(&world, &first).await;
    let noted = kept.noted("/work/shop").unwrap();
    assert_eq!((noted.len(), &*noted[0].messages), (1, &[1, 5][..]));

    let second = world.had("ses_2", 5 * HOUR, stages(7));
    let id = noted[0].id.clone();
    world.says(&seen(json!([[7]]), json!([]), Some(&id)));
    world.says(&wrote(None, &LOOP.replace("\n- run: npm test", "")));
    read(&world, &second).await;
    let asked = world.asked();
    assert!(asked[2].input.contains(&id), "it is told of the first time");
    let input: Value = serde_json::from_str(&asked[3].input).unwrap();
    assert_eq!(input["times"].as_array().unwrap().len(), 2);
    assert_eq!(input["times"][0]["user_typed"][1], "and quickly");
    assert!(kept.noted("/work/shop").unwrap().is_empty());
    let offered = &kept.about(&second.id).unwrap().passes[0].offered[0];
    let Shown::Directed { days, agents, .. } = &offered.from else {
        panic!("{offered:?}");
    };
    assert_eq!((days.len(), *agents), (2, 2));
}

#[tokio::test]
async fn a_note_goes_with_its_session_and_with_time() {
    let world = world();
    let kept = &world.reflection.kept;
    world.had("ses_1", HOUR, stages(1));
    let note = |session: &str, at: i64| Noted {
        id: format!("{session}-{at}"),
        what: "Plan, then write".to_owned(),
        session: session.to_owned(),
        messages: vec![1],
        at,
        came: Came::Directed,
    };
    let all = vec![
        note("gone", now()),
        note("ses_1", now() - NOTED),
        note("ses_1", now()),
    ];
    kept.note("/work/shop", all).unwrap();
    assert_eq!(kept.noted("/work/shop").unwrap().len(), 1);

    // It is there, and its log cannot be read.
    world.session.past.texts.lock().unwrap().clear();
    let past = world.had("ses_2", 5 * HOUR, stages(1));
    let id = kept.noted("/work/shop").unwrap()[0].id.clone();
    world.says(&seen(json!([[1]]), json!([]), Some(&id)));
    read(&world, &past).await;
    let noted = kept.noted("/work/shop").unwrap();
    assert_eq!((noted.len(), &*noted[0].session), (1, "ses_2"));
}

#[tokio::test]
async fn one_that_is_there_is_changed_or_left_alone() {
    let world = world();
    let root = world.reflection.root.clone().unwrap();
    let old = Flows.find()[1].text.clone().unwrap();
    let file = root.join(file_of("tidy"));
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, &old).unwrap();
    let new = format!("{old}# Check\n- run: npm test\n");
    let next = async |at: usize, answers: &[Value]| {
        let past = world.had(&format!("ses_{at}"), 5 * HOUR, rounds());
        world.says(&seen(json!([[1, 4, 7]]), json!([1, 4, 7]), None));
        answers.iter().for_each(|answer| world.says(answer));
        read(&world, &past).await;
        dropped(&world, &past)
    };
    assert!(
        next(1, &[wrote(Some("ship"), "")])
            .await
            .contains("covers it")
    );
    assert!(
        next(2, &[wrote(None, "")])
            .await
            .contains("no workflow would")
    );
    assert!(next(3, &[json!("no")]).await.contains("gave no workflow"));
    let wrong = [
        // It can only be named, its name has to stay, and a new one needs a name of its own.
        [wrote(Some("ship"), LOOP), wrote(Some("tidy"), LOOP)],
        [wrote(None, &new), wrote(None, "# No front matter")],
        [
            wrote(None, &LOOP.replace("# Fix", "# F\u{202e}ix")),
            wrote(None, &LOOP.replace("# Fix", &"# Fix\n".repeat(3_000))),
        ],
        [
            wrote(None, "---\nname: a\n---"),
            wrote(None, "---\nname: a\n---"),
        ],
    ];
    for (at, answers) in wrong.iter().enumerate() {
        let why = next(at + 4, answers).await;
        assert!(why.contains("does not work"), "{at}: {why}");
    }
    assert!(world.reflection.suggestions().is_empty());

    assert_eq!(next(9, &[wrote(Some("tidy"), &new)]).await, "");
    let there = world.reflection.suggestions();
    let one = flow(&there[0]);
    assert_eq!((&one.text, &one.old), (&new, &Some(old.clone())));
    let edit = file_edit(&root, &there[0].does).unwrap().unwrap();
    assert_eq!(edit.old, Some(old));
    fs::write(&file, "another").unwrap();
    assert!(file_edit(&root, &there[0].does).is_err());
    fs::write(&file, &new).unwrap();
    assert_eq!(file_edit(&root, &there[0].does), Ok(None));
    let fresh = Flow {
        old: None,
        text: "x".to_owned(),
        ..one.clone()
    };
    assert!(file_edit(&root, &Does::Workflow(fresh)).is_err());

    // Once it is declined, it is not made again.
    let kept = &world.reflection.kept;
    kept.change_suggestions("/work/shop", |there| there[0].state = State::Declined)
        .await
        .unwrap();
    assert!(
        next(10, &[wrote(Some("tidy"), &new)])
            .await
            .contains("declined it")
    );
    let asked = world.asked();
    assert!(
        asked[asked.len() - 2]
            .input
            .contains("A workflow tidy: Tidy up")
    );
}

#[tokio::test]
async fn it_is_not_looked_for_when_it_is_off() {
    let world = World::new();
    let past = world.had("ses_1", 5 * HOUR, rounds());
    world.says(&seen(json!([[1, 4, 7]]), json!([1, 4, 7]), None));
    read(&world, &past).await;
    let asked = world.asked();
    assert_eq!(asked.len(), 1);
    assert!(!asked[0].input.contains("Review src/cart.js"));
    assert!(!asked[0].instructions.contains("by_hand"));
}

#[test]
fn a_notebook_of_before_is_read() {
    let noted = |more: Value| {
        let mut one = json!({ "id": "a", "what": "b", "session": "c", "messages": [], "at": 1 });
        one.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        serde_json::from_value::<Noted>(one).unwrap().came
    };
    assert_eq!(noted(json!({})), Came::Directed);
    assert_eq!(noted(json!({ "helper": false })), Came::Directed);
    assert_eq!(noted(json!({ "helper": true })), Came::Helper);
    assert_eq!(noted(json!({ "came": "job" })), Came::Job);
}

/// One entry for each of `plans`: its times, its rounds, and the entry of the notebook.
fn several(plans: &[(Value, Value, Option<&str>)]) -> Value {
    let plans: Vec<Value> = plans
        .iter()
        .enumerate()
        .map(|(at, (times, rounds, before))| {
            json!({ "what": format!("Plan {at}"), "times": times, "rounds": rounds,
                "before": before })
        })
        .collect();
    json!({ "lessons": [], "used": [], "by_hand": plans })
}

/// The first came up once, and what comes after it counts all the same.
#[tokio::test]
async fn every_plan_of_a_session_is_taken_up() {
    let world = world();
    let kept = &world.reflection.kept;
    let mut parts = rounds();
    parts.extend(stages(20));
    parts.extend(stages(30));
    let past = world.had("ses_1", 5 * HOUR, parts);
    let none = json!([]);
    world.says(&several(&[
        (json!([[20]]), none.clone(), None),
        (json!([[1, 4, 7]]), json!([1, 4, 7]), None),
        (json!([[30]]), none, None),
    ]));
    world.says(&wrote(None, LOOP));
    read(&world, &past).await;
    assert_eq!(flow(&world.reflection.suggestions()[0]).name, "until-clean");
    let noted = kept.noted("/work/shop").unwrap();
    let noted: Vec<_> = noted.iter().map(|one| &*one.messages).collect();
    assert_eq!(noted, [&[20][..], &[30]]);
}

/// Only one is written in a pass. The other waits, and is suggested when it comes up again.
#[tokio::test]
async fn a_second_plan_that_is_enough_waits_for_its_turn() {
    let world = world();
    let kept = &world.reflection.kept;
    let mut parts = rounds();
    parts.extend(stages(20));
    parts.extend(stages(30));
    let first = world.had("ses_1", 9 * HOUR, parts);
    world.says(&several(&[
        (json!([[1, 4, 7]]), json!([1, 4, 7]), None),
        (json!([[20], [30]]), json!([]), None),
    ]));
    world.says(&wrote(None, LOOP));
    read(&world, &first).await;
    assert_eq!(world.asked().len(), 2);
    assert_eq!(world.reflection.suggestions().len(), 1);
    assert!(dropped(&world, &first).contains("another one from the same session"));
    let noted = kept.noted("/work/shop").unwrap();
    assert_eq!((noted.len(), &*noted[0].messages), (1, &[30][..]));

    let second = world.had("ses_2", 5 * HOUR, stages(1));
    let id = noted[0].id.clone();
    world.says(&several(&[(json!([[1]]), json!([]), Some(&id))]));
    let text = LOOP.replace("\n- run: npm test", "");
    world.says(&wrote(None, &text.replace("until-clean", "plan-first")));
    read(&world, &second).await;
    assert_eq!(world.reflection.suggestions().len(), 2);
    assert!(kept.noted("/work/shop").unwrap().is_empty());
}

/// One that needs nothing leaves its turn to the next, within the tries of one pass.
#[tokio::test]
async fn a_plan_that_comes_to_nothing_leaves_its_turn() {
    let world = world();
    let mut parts = rounds();
    parts.extend(stages(20));
    parts.extend(stages(30));
    let past = world.had("ses_1", 5 * HOUR, parts);
    let enough = || (json!([[20], [30]]), json!([]), None);
    world.says(&several(&[
        (json!([[1, 4, 7]]), json!([1, 4, 7]), None),
        enough(),
        enough(),
    ]));
    world.says(&wrote(Some("ship"), ""));
    world.says(&wrote(None, &LOOP.replace("\n- run: npm test", "")));
    read(&world, &past).await;
    assert_eq!(world.asked().len(), 3);
    assert_eq!(world.reflection.suggestions().len(), 1);
}

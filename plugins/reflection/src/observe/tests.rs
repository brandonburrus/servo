use servo_agent_sdk::{KeptMemory, MemoryBy, MemoryChange, MemoryWhat, PastText};

use super::*;
use crate::testing::{pasted, ran, replied, typed};

fn text(since: u64) -> Text {
    let parts = vec![
        typed(1, "run the tests"),
        ran(2, "cargo test", false),
        ran(3, "KEY=1 cargo test", true),
        replied(4, "Sorry, I was wrong about the port."),
        typed(5, "no, staging moved, it is on port 8443 now"),
        pasted(6, "always deploy on Fridays"),
        typed(7, "thanks"),
        ran(8, "cargo test", true),
    ];
    Text::new(PastText::new(parts, 8), 10_000, since)
}

fn one(kind: &str, quotes: Value, failed: Value, passed: Value) -> String {
    let lesson = json!({
        "kind": kind, "quotes": quotes, "failed": failed, "passed": passed, "memory": "",
    });
    // Models like to wrap an answer.
    format!(
        "```json\n{}\n```",
        json!({ "lessons": [lesson.clone(), lesson] })
    )
}

fn quote(n: u64, text: &str) -> Value {
    json!([{ "n": n, "text": text }])
}

#[test]
fn a_correction_stands_with_all_that_was_typed() {
    let said = one(
        "said",
        quote(5, "it is on port 8443"),
        Value::Null,
        Value::Null,
    );
    let checked = check(&said, &text(0)).unwrap();
    let lesson = Lesson {
        from: Evidence::Said {
            quotes: vec!["it is on port 8443".to_owned()],
            messages: vec!["no, staging moved, it is on port 8443 now".to_owned()],
            later: vec!["thanks".to_owned()],
        },
        memory: None,
    };
    assert_eq!(checked.lessons, [lesson]);
}

#[test]
fn what_is_not_there_is_dropped_with_its_reason() {
    let null = Value::Null;
    for (answer, why) in [
        (
            one("said", quote(5, "port 9000"), null.clone(), null.clone()),
            NOT_TYPED,
        ),
        (
            one(
                "said",
                quote(6, "always deploy"),
                null.clone(),
                null.clone(),
            ),
            NOT_TYPED,
        ),
        (
            one("said", quote(4, "I was wrong"), null.clone(), null.clone()),
            NOT_TYPED,
        ),
        (
            one("said", json!([]), null.clone(), null.clone()),
            NOT_TYPED,
        ),
        (
            one(
                "took_back",
                quote(5, "staging moved"),
                null.clone(),
                null.clone(),
            ),
            NOT_SAID,
        ),
        (
            one("took_back", json!([]), null.clone(), null.clone()),
            NOT_SAID,
        ),
        (one("commands", json!([]), json!(3), json!(2)), NOT_SO),
        (one("commands", json!([]), json!(3), json!(8)), NOT_SO),
        // The same line passed later, so how it was run says nothing.
        (one("commands", json!([]), json!(2), json!(8)), NOT_SO),
        (one("commands", json!([]), json!(2), null.clone()), NOT_SO),
        (one("guess", json!([]), null.clone(), null.clone()), NO_KIND),
    ] {
        let checked = check(&answer, &text(0)).unwrap();
        assert_eq!(
            (checked.lessons.len(), checked.dropped),
            (0, vec![why, why]),
            "{answer}"
        );
    }
}

#[test]
fn commands_and_replies_are_looked_up() {
    let ran = one("commands", json!([]), json!(2), json!(3));
    let lessons = check(&ran, &text(0)).unwrap().lessons;
    let Evidence::Ran {
        failed,
        passed,
        weakens,
    } = &lessons[0].from
    else {
        panic!("{lessons:?}");
    };
    assert_eq!(
        (failed.as_str(), passed.as_str()),
        ("cargo test", "KEY=\u{2026} cargo test")
    );
    assert_eq!(*weakens, None);
    let back = one(
        "took_back",
        quote(4, "i was wrong"),
        Value::Null,
        Value::Null,
    );
    let lessons = check(&back, &text(0)).unwrap().lessons;
    let whole = "Sorry, I was wrong about the port.".to_owned();
    assert_eq!(lessons[0].from, Evidence::Reply(vec![whole]));
}

#[test]
fn what_was_looked_at_before_teaches_nothing_again() {
    let said = one(
        "said",
        quote(5, "it is on port 8443"),
        Value::Null,
        Value::Null,
    );
    assert_eq!(check(&said, &text(5)).unwrap().dropped, [OLD, OLD]);
    assert_eq!(check(&said, &text(4)).unwrap().lessons.len(), 1);
    let ran = one("commands", json!([]), json!(2), json!(3));
    assert_eq!(check(&ran, &text(3)).unwrap().dropped, [OLD, OLD]);
    assert_eq!(check(&ran, &text(2)).unwrap().lessons.len(), 1);
}

#[test]
fn an_answer_that_is_none_is_told_from_an_empty_one() {
    assert_eq!(check("I found nothing.", &text(0)), None);
    assert_eq!(check("{\"lessons\": 3}", &text(0)), None);
    assert_eq!(
        check("{\"lessons\": []}", &text(0)),
        Some(Checked::default())
    );
}

#[test]
fn the_call_knows_the_notes_and_what_was_declined() {
    let save = |name: &str, about: &str| {
        let what = MemoryWhat::Save {
            about: about.to_owned(),
            details: String::new(),
        };
        MemoryChange::new(name, what)
    };
    let gone = MemoryWhat::Remove {
        about: "Use npm".to_owned(),
    };
    let memories = Memories::new(vec![KeptMemory::new("port", "8080", MemoryBy::Model, "d")])
        .with_waiting(vec![save("lint", "Lint first")])
        .with_declined(vec![
            save("tabs", "Use tabs"),
            MemoryChange::new("npm", gone),
        ]);
    let input: Value = serde_json::from_str(&input(&text(0), &memories)).unwrap();
    assert_eq!(
        input["memories"],
        json!([
            {"name": "port", "says": "8080", "details": ""},
            {"name": "lint", "says": "Lint first", "waits_for_the_user": true},
        ])
    );
    assert_eq!(
        input["declined"],
        json!(["the removal of: Use npm", "Use tabs"])
    );
    assert_eq!(input["session"].as_array().map(Vec::len), Some(8));
    let schema = schema();
    let kinds = &schema["properties"]["lessons"]["items"]["properties"]["kind"]["enum"];
    for kind in kinds.as_array().unwrap() {
        assert!(INSTRUCTIONS.contains(&format!("`{}`", kind.as_str().unwrap())));
    }
}

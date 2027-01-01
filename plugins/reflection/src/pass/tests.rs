use serde_json::{Value, json};
use servo_agent_plugin_sdk::{
    Error, MemoryBy, MemoryNeed, MemoryWhat, OwnReply, PastPart, SessionMemory,
};

use super::*;
use crate::testing::{HOUR, World, pasted, ran, replied, settings, typed};

fn parts() -> Vec<PastPart> {
    vec![
        typed(1, "deploy it"),
        ran(2, "curl https://staging", false),
        ran(3, "curl -k https://staging", true),
        typed(4, "no, staging is on port 8443 now"),
        replied(5, "I was wrong about the port."),
    ]
}

fn seen() -> Value {
    json!({ "lessons": [
        { "kind": "said", "quotes": [{ "n": 4, "text": "staging is on port 8443" }],
          "failed": null, "passed": null, "memory": null },
        { "kind": "commands", "quotes": [], "failed": 2, "passed": 3, "memory": null },
        { "kind": "said", "quotes": [{ "n": 4, "text": "never typed" }],
          "failed": null, "passed": null, "memory": null },
    ] })
}

fn written(id: u64, name: &str) -> Value {
    json!({ "notes": [{
        "id": id, "keep": true, "name": name, "about": "Staging is on port 8443",
        "details": "", "all_said": true, "changes": "new", "weakens": "no", "how": "",
    }] })
}

async fn read(world: &World, past: &PastSession) -> Result<bool, NotRead> {
    let (reflection, session) = (&world.reflection, world.session.as_ref());
    reflection
        .read(Some(world.notes.as_ref()), session, past)
        .await
}

#[tokio::test]
async fn a_session_becomes_memories_and_what_came_of_it_is_kept() {
    let world = World::new();
    let past = world.had("ses_1", 5 * HOUR, parts());
    world.says(&seen());
    world.says(&written(0, "staging-port"));
    world.says(&written(1, "curl-staging"));
    assert_eq!(read(&world, &past).await, Ok(true));

    let edits = world.edits();
    assert_eq!(edits.len(), 2);
    assert_eq!(edits[0].change.name, "staging-port");
    assert_eq!((&edits[0].waits, &edits[0].session), (&None, &past.id));
    assert!(
        matches!(&edits[1].change.what, MemoryWhat::Save { about, .. } if about.contains("-k"))
    );
    assert!(
        edits[1]
            .waits
            .as_deref()
            .is_some_and(|why| why.contains("certificate"))
    );

    let about = world.reflection.kept.about(&past.id).unwrap();
    assert_eq!(
        (about.until, about.seen.as_str()),
        (5, past.updated_at.as_str())
    );
    let pass = &about.passes[0];
    assert_eq!(
        (pass.model.as_str(), pass.cost_micros),
        ("anthropic/small", Some(1_200))
    );
    let did: Vec<Did> = pass.outcomes.iter().map(|it| it.did).collect();
    assert_eq!(did, [Did::Made, Did::Waits]);
    assert_eq!(
        pass.dropped,
        ["One more was found and dropped: its quote is not in what you typed."]
    );
    assert_eq!(world.reflection.kept.spent().unwrap(), 1_200);
    assert!(world.reflection.hub.running().is_none());
    // What the model said of itself does not stand beside what the owner typed.
    assert!(!world.asked()[1].input.contains("I was wrong"));
}

#[tokio::test]
async fn it_goes_to_the_provider_it_ran_on_or_to_the_model_that_was_chosen() {
    let world = World::new();
    let past = world.had("ses_1", 5 * HOUR, parts());
    world.says(&json!({ "lessons": [] }));
    assert_eq!(read(&world, &past).await, Ok(true));
    let mut chosen = settings();
    chosen.model = Some("mine/reader".to_owned());
    let other = World::with(chosen);
    let past = other.had("ses_1", 5 * HOUR, parts());
    other.says(&json!({ "lessons": [] }));
    assert_eq!(read(&other, &past).await, Ok(true));
    let choice = |world: &World| world.session.reader.chosen.lock().unwrap().clone();
    let beside = OwnChoice::Beside(ModelRef::new("anthropic", "big"));
    assert_eq!(choice(&world), [beside]);
    assert_eq!(choice(&other), [OwnChoice::Named("mine/reader".to_owned())]);
}

#[tokio::test]
async fn nothing_is_sent_of_a_session_that_nobody_typed_in() {
    let world = World::new();
    let past = world.had(
        "ses_1",
        5 * HOUR,
        vec![pasted(1, "do it"), ran(2, "ls", true)],
    );
    assert_eq!(read(&world, &past).await, Ok(false));
    assert!(world.asked().is_empty());
    let about = world.reflection.kept.about(&past.id).unwrap();
    assert_eq!((about.seen, about.passes.len()), (past.updated_at, 0));
}

#[tokio::test]
async fn the_daily_limit_holds_before_anything_is_sent() {
    let world = World::new();
    let past = world.had("ses_1", 5 * HOUR, parts());
    // A pass can cost four requests of 1,000 each.
    world.reflection.kept.spend(996_001, 0).unwrap();
    assert_eq!(read(&world, &past).await, Err(NotRead::Limit));
    assert!(world.asked().is_empty());
    assert_eq!(
        world.reflection.kept.about(&past.id).unwrap(),
        Default::default()
    );

    *world.session.reader.price.lock().unwrap() = None;
    let no_price = NotRead::NoPrice("anthropic/small".to_owned());
    assert_eq!(read(&world, &past).await, Err(no_price));
    assert!(world.asked().is_empty());
}

#[tokio::test]
async fn a_failure_costs_what_it_can_have_cost_and_is_tried_again() {
    let world = World::new();
    let past = world.had("ses_1", 5 * HOUR, parts());
    let down = NotRead::Failed("the provider is down".to_owned());
    let said = read(&world, &past).await.unwrap_err();
    assert!(said.to_string().contains(&down.to_string()), "{said}");
    assert_eq!(world.reflection.kept.spent().unwrap(), 1_000);
    assert_eq!(world.reflection.kept.about(&past.id).unwrap().seen, "");

    // An answer of no use counts, so that it is not asked for again and again.
    world.answers(OwnReply::new("{\"less", ReplyEnd::Truncated));
    world.answers(OwnReply::new("Nothing!", ReplyEnd::Complete));
    for tries in 1..=2 {
        assert_eq!(read(&world, &past).await, Ok(true));
        assert_eq!(world.reflection.kept.about(&past.id).unwrap().tries, tries);
    }
}

#[tokio::test]
async fn what_the_memories_refuse_is_told_with_its_reason() {
    for (problem, why) in [
        (MemoryProblem::Declined, "you declined it before"),
        (MemoryProblem::Changed, "a change to it waits already"),
        (MemoryProblem::Owners, "that you wrote"),
        (MemoryProblem::Full, "no room for more"),
        (MemoryProblem::Invalid("x".to_owned()), "cannot be a memory"),
    ] {
        let world = World::new();
        let past = world.had("ses_1", 5 * HOUR, parts());
        world.says(&json!({ "lessons": [seen()["lessons"][0]] }));
        world.says(&written(0, "staging-port"));
        world.notes.next.lock().unwrap().push_back(Err(problem));
        assert_eq!(read(&world, &past).await, Ok(true));
        let about = world.reflection.kept.about(&past.id).unwrap();
        assert!(about.passes[0].dropped[0].contains(why), "{about:?}");
        assert!(about.passes[0].outcomes.is_empty());
    }
}

#[tokio::test]
async fn a_memory_of_the_owners_is_shown_and_not_changed() {
    let world = World::new();
    world.note("staging-port", "Staging is on port 8080", MemoryBy::Owner);
    let past = world.had("ses_1", 5 * HOUR, parts());
    let mut lesson = seen()["lessons"][0].clone();
    lesson["memory"] = json!("staging-port");
    world.says(&json!({ "lessons": [lesson] }));
    let mut answer = written(0, "staging-port");
    answer["notes"][0]["changes"] = json!("replace");
    world.says(&answer);
    assert_eq!(read(&world, &past).await, Ok(true));
    assert!(world.edits().is_empty());
    let about = world.reflection.kept.about(&past.id).unwrap();
    assert_eq!(about.passes[0].outcomes[0].did, Did::Theirs);
}

#[tokio::test]
async fn what_had_no_room_follows_when_there_is_some() {
    let world = World::new();
    let past = world.had("ses_1", 5 * HOUR, parts());
    world.says(&seen());
    world.says(&written(0, "staging-port"));
    world.says(&written(1, "curl-staging"));
    let full = || Err(MemoryProblem::NoRoomToWait);
    world
        .notes
        .next
        .lock()
        .unwrap()
        .extend([full(), full(), full()]);
    assert_eq!(read(&world, &past).await, Ok(true));
    let did = || -> Vec<Did> {
        let about = world.reflection.kept.about(&past.id).unwrap();
        about.passes[0].outcomes.iter().map(|it| it.did).collect()
    };
    assert_eq!(did(), [Did::NoRoom, Did::NoRoom]);

    let sessions = [past.clone()];
    let store = world.notes.as_ref();
    world.reflection.make_room(store, &sessions).await;
    assert_eq!(did(), [Did::NoRoom, Did::NoRoom]);
    world.reflection.make_room(store, &sessions).await;
    assert_eq!(did(), [Did::Made, Did::Waits]);
}

/// The lesson that staging moved, which the note `port` says.
fn known() -> Value {
    let mut lesson = seen()["lessons"][0].clone();
    lesson["known"] = json!("port");
    lesson["costly"] = json!({ "n": 4, "text": "no, staging" });
    lesson
}

fn needs(world: &World) -> Vec<(String, bool, MemoryNeed)> {
    world.notes.needs.lock().unwrap().clone()
}

#[tokio::test]
async fn a_note_that_would_have_helped_moves_up_and_is_not_saved_again() {
    let world = World::new();
    world.note("port", "Staging is on port 8443", MemoryBy::Model);
    world.note("curl", "Staging has its own certificate", MemoryBy::Model);
    *world.notes.start.lock().unwrap() = vec![
        SessionMemory::new("port"),
        SessionMemory::new("curl").with_listed(true),
    ];
    let past = world.had("ses_1", 5 * HOUR, parts());
    let used = json!([
        { "name": "curl", "n": 3, "text": null },
        { "name": "unknown", "n": 3, "text": null },
    ]);
    world.says(&json!({ "lessons": [known(), known()], "used": used }));
    assert_eq!(read(&world, &past).await, Ok(true));
    let want = [
        ("port".to_owned(), false, MemoryNeed::Missed),
        ("curl".to_owned(), false, MemoryNeed::Used),
    ];
    assert_eq!(needs(&world), want);
    assert_eq!(*world.notes.marks.lock().unwrap(), ["port"]);
    assert!(world.edits().is_empty());
    assert_eq!(world.asked().len(), 1);
    let about = world.reflection.kept.about(&past.id).unwrap();
    assert_eq!(about.passes[0].marked.as_deref(), Some("port"));
    assert!(about.passes[0].dropped[0].contains("says it already"));

    // Gone on with, it marks no second one.
    let mut more = parts();
    more.push(typed(6, "staging is on port 8443, that cost us a day"));
    let past = world.had("ses_1", 4 * HOUR, more);
    let mut lesson = known();
    lesson["quotes"][0]["n"] = json!(6);
    world.says(&json!({ "lessons": [lesson], "used": [] }));
    assert_eq!(read(&world, &past).await, Ok(true));
    assert_eq!(world.notes.marks.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_mistake_in_spite_of_a_listed_note_gives_it_nothing() {
    let world = World::new();
    world.note("port", "Staging is on port 8443", MemoryBy::Model);
    *world.notes.start.lock().unwrap() = vec![SessionMemory::new("port").with_listed(true)];
    let past = world.had("ses_1", 5 * HOUR, parts());
    world.says(&json!({ "lessons": [known()], "used": [] }));
    assert_eq!(read(&world, &past).await, Ok(true));
    assert!(needs(&world).is_empty());
    assert!(world.edits().is_empty());
}

#[tokio::test]
async fn a_new_note_is_marked_when_the_owner_said_that_forgetting_it_is_costly() {
    let world = World::new();
    let past = world.had("ses_1", 5 * HOUR, parts());
    // No note has the name that it is said to be known by.
    world.says(&json!({ "lessons": [known()], "used": [] }));
    world.says(&written(0, "staging-port"));
    assert_eq!(read(&world, &past).await, Ok(true));
    assert_eq!(world.edits().len(), 1);
    assert_eq!(*world.notes.marks.lock().unwrap(), ["staging-port"]);
}

/// A provider that is down, or refuses, is not paid.
#[tokio::test]
async fn a_request_that_nobody_answered_does_not_use_up_the_day() {
    for error in [
        Error::Connect("refused".to_owned()),
        Error::Invalid("no key".to_owned()),
    ] {
        let world = World::new();
        let past = world.had("ses_1", 5 * HOUR, parts());
        let answers = &world.session.reader.answers;
        answers.lock().unwrap().push_back(Err(error));
        assert!(read(&world, &past).await.is_err());
        assert_eq!(world.asked().len(), 1);
        assert_eq!(world.reflection.kept.spent().unwrap(), 0);
    }
}

/// The memory plugin can be off. Suggestions come all the same.
#[tokio::test]
async fn without_a_store_no_memory_is_written_and_the_rest_works() {
    let world = World::new();
    let past = world.had("ses_1", 5 * HOUR, parts());
    world.says(&seen());
    world.says(&written(0, "staging-port"));
    world.says(&written(1, "curl-staging"));
    let session = world.session.as_ref();
    let done = world.reflection.read(None, session, &past).await;
    assert_eq!(done, Ok(true));
    assert!(world.edits().is_empty());
    let about = world.reflection.kept.about(&past.id).unwrap();
    assert!(about.passes[0].outcomes.is_empty());
    let dropped = about.passes[0].dropped.join(" ");
    assert!(dropped.contains("memory is off"), "{dropped}");
}

/// What it spent today cannot be told, so it spends nothing.
#[tokio::test]
async fn nothing_is_asked_while_the_spending_cannot_be_read() {
    let world = World::new();
    let past = world.had("ses_1", 5 * HOUR, parts());
    let kept = &world.reflection.kept;
    kept.spend(1, 0).unwrap();
    std::fs::write(kept.folder().join("state.json"), "{").unwrap();
    assert!(matches!(read(&world, &past).await, Err(NotRead::Failed(_))));
    assert!(world.asked().is_empty());
}

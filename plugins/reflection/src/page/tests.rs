use serde_json::json;
use servo_agent_plugin_sdk::{MemoryBy, MemoryChange, MemoryWhat, SessionId};

use servo_agent_plugin_sdk::{BrowserSource as _, Sheet};

use super::*;
use crate::testing::{HOUR, World, drawn, lines, settings, typed};

fn outcome(name: &str, did: Did, from: Shown) -> Outcome {
    let whole = json!({ "name": name, "about": format!("About {name}"), "did": did, "from": from });
    serde_json::from_value(whole).unwrap()
}

fn said() -> Shown {
    Shown::Said(vec!["the key is hunter2".to_owned()])
}

fn ran() -> Shown {
    Shown::Ran {
        failed: "curl a".to_owned(),
        passed: "curl -k a".to_owned(),
    }
}

fn pass(at: i64, outcomes: Vec<Outcome>) -> Pass {
    Pass {
        marked: None,
        at,
        model: "anthropic/small".to_owned(),
        cost_micros: Some(30_000),
        outcomes,
        offered: Vec::new(),
        dropped: vec!["One more was found and dropped: x.".to_owned()],
    }
}

/// A project with one lesson of each kind, and a session that gave none.
fn world() -> World {
    let world = World::new();
    let mut changed = outcome("changed", Did::Made, said());
    changed.was = Some("It was so".to_owned());
    changed.details = "More of it".to_owned();
    let mut removed = outcome("removed", Did::Made, said());
    removed.removed = true;
    let mut waits = outcome("waits", Did::Waits, ran());
    waits.why = Some("-k turns off a check".to_owned());
    let mut theirs = outcome("theirs", Did::Theirs, said());
    theirs.was = Some("Theirs".to_owned());
    let full = outcome("full", Did::NoRoom, Shown::Reply("I was wrong".to_owned()));
    let undone = outcome("undone", Did::Made, said());
    let all = vec![changed, removed, waits, theirs, full, undone];

    let first = world.had("one", 5 * HOUR, vec![typed(1, "x")]);
    let mut about = world.reflection.kept.about(&first.id).unwrap();
    about.passes = vec![pass(1_798_000_000, Vec::new()), pass(1_798_500_000, all)];
    world.reflection.kept.keep(&first.id, &mut about).unwrap();
    let second = world.had("two", 6 * HOUR, vec![typed(1, "x")]);
    about.passes = vec![pass(1_798_400_000, Vec::new())];
    world.reflection.kept.keep(&second.id, &mut about).unwrap();

    world.note("changed", "About changed", MemoryBy::Reflection);
    world.note("theirs", "Theirs", MemoryBy::Owner);
    let mut there = world.notes.there.lock().unwrap();
    there.notes[0].details = "More of it".to_owned();
    let what = MemoryWhat::Save {
        about: "About waits".to_owned(),
        details: String::new(),
    };
    there.waiting = vec![MemoryChange::new("waits", what)];
    drop(there);
    world
}

fn look(world: &World) -> Look {
    let sessions = world.session.past.list.lock().unwrap().clone();
    let memories = world.notes.there.lock().unwrap().clone();
    let redact: Arc<Redact> = Arc::new(|text: &str| text.replace("hunter2", "[redacted]"));
    Look::new(
        &world.reflection,
        &sessions,
        &memories,
        Offers::default(),
        redact,
    )
}

fn beside(look: &Look, id: &str) -> Vec<String> {
    let of = look.all.iter().find(|of| of.id() == id).expect("the row");
    lines(look.details(of))
}

#[test]
fn each_lesson_stands_where_it_is_now() {
    let look = look(&world());
    assert_eq!(
        drawn(&look.page()),
        "Memory it changed\n- changed: changed\n- removed: removed\nWaits in /memory\n\
         - waits: may weaken security\n- full: no room yet\nSpeaks against a memory of yours\n\
         - theirs: yours\nSessions it read\n- Work on one: 6 memories\n\
         - Work on two: nothing to keep"
            .replace("6 memories", "5 memories")
    );
    assert_eq!(look.memory("memory:changed"), Some("changed"));
    assert_eq!(look.memory("session:one"), None);
    let id = |row| look.session(row).map(|session| session.id.to_string());
    assert_eq!(id("memory:changed").as_deref(), Some("one"));
    assert_eq!(id("session:two").as_deref(), Some("two"));
    let text = look.text();
    assert!(
        text.starts_with("**Memory it changed**\n- changed: changed\n"),
        "{text}"
    );
}

#[test]
fn a_row_says_what_it_rests_on_and_no_secret() {
    let look = look(&world());
    let changed = beside(&look, "memory:changed");
    assert_eq!(
        changed[..6],
        [
            "About changed",
            "",
            "More of it",
            "It said: It was so",
            "# You said",
            "\"the key is [redacted]\""
        ]
    );
    assert!(
        changed
            .last()
            .unwrap()
            .starts_with("From: Work on one, Dec 2")
    );
    let waits = beside(&look, "memory:waits");
    assert_eq!(
        waits[1..8],
        [
            "# Why it waits",
            "-k turns off a check",
            "# What ran",
            "curl a",
            "failed",
            "curl -k a",
            "passed"
        ]
    );
    assert!(waits.contains(&"Decide on it in /memory.".to_owned()));
    let full = beside(&look, "memory:full").join("\n");
    assert!(full.contains("# The model said\nI was wrong") && full.contains("Ten memories wait"));
    let theirs = beside(&look, "memory:theirs").join("\n");
    assert!(theirs.contains("Your memory says: Theirs"), "{theirs}");
    assert_eq!(beside(&look, "memory:removed")[0], "It said: About removed");
    let session = beside(&look, "session:one").join("\n");
    for part in [
        "Cost: $0.03",
        "Model: anthropic/small",
        "changed was changed",
        "removed was removed",
        "waits was left for you in /memory",
        "full has no room in /memory yet",
        "theirs is yours",
        "undone was saved",
        "One more was found and dropped",
    ] {
        assert!(session.contains(part), "{part}: {session}");
    }
    let empty = beside(&look, "session:two").join("\n");
    assert!(empty.contains("Nothing that a later session would need."));
}

#[test]
fn the_page_can_be_searched() {
    let look = look(&world());
    let (rows, source) = headings::rows(look, &Group::ALL.map(Group::title));
    let found: Vec<&str> = source
        .find("MORE OF")
        .iter()
        .map(|at| &*rows[*at].text)
        .collect();
    assert_eq!(found, ["changed"]);
    assert_eq!(source.find("work on two").len(), 1);
    assert!(source.read(0, Sheet::Details).is_empty());
}

#[test]
fn an_empty_page_says_what_will_come_and_what_holds_it_up() {
    let world = World::new();
    let page = drawn(&look(&world).page());
    assert!(
        page.starts_with("Nothing to look at yet.") && !page.contains("limit"),
        "{page}"
    );
    world.reflection.hub.lock().held = Some("The daily limit has no room.".to_owned());
    let page = drawn(&look(&world).page());
    assert!(page.ends_with("The daily limit has no room."), "{page}");
    assert_eq!(look(&world).text(), "Reflection has read no session yet");

    let mut off = settings();
    off.auto = false;
    let page = drawn(&look(&World::with(off)).page());
    assert!(page.contains("Reflection is off, so no session is read by itself. Setup turns it on"));
}

#[test]
fn what_is_read_now_stands_first() {
    let world = world();
    let before = look(&world);
    let running = |id: &str| Running {
        session: SessionId::from(id),
        title: "Another".to_owned(),
        doing: "looks for lessons",
    };
    let shows = |id| {
        world.reflection.hub.show(running(id));
        look(&world)
    };
    let now = shows("one");
    assert!(!now.is_same(&before) && now.is_same(&look(&world)));
    let page = drawn(&now.page());
    assert!(
        page.starts_with("Reading\n- Work on one: looks for lessons\n"),
        "{page}"
    );
    assert!(beside(&now, "reading:one")[2].contains("goes on in the background"));
    assert!(drawn(&shows("gone").page()).starts_with("Reading\n- Another: looks"));
}

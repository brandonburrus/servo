use std::sync::atomic::Ordering;

use serde_json::json;
use servo_agent_sdk::{MemoryBy, MemoryHandle};

use super::*;
use crate::testing::{Does, HOUR, Screen, World, typed};

async fn runs(slash: &ReflectSlash, args: &str, screen: &Screen, world: &World) {
    let done = slash.run(args, screen, world.handle()).await;
    // This surface opens no other session.
    assert!(done.is_ok() || !screen.went.lock().unwrap().is_empty());
}

fn on(world: &World) -> ReflectSlash {
    ReflectSlash::On(Arc::clone(&world.reflection))
}

/// A project where one session gave one memory.
async fn learned() -> World {
    let world = World::new();
    world.had("one", 5 * HOUR, vec![typed(1, "staging is on port 8443")]);
    world.says(&json!({ "lessons": [{
        "kind": "said", "quotes": [{ "n": 1, "text": "port 8443" }],
        "failed": null, "passed": null, "memory": null,
    }] }));
    world.says(&json!({ "notes": [{
        "id": 0, "keep": true, "name": "staging-port", "about": "Staging is on 8443",
        "details": "", "all_said": true, "changes": "new",
    }] }));
    assert_eq!(world.round().await, None);
    world.note("staging-port", "Staging is on 8443", MemoryBy::Reflection);
    world
}

#[tokio::test]
async fn the_page_shows_what_was_learned_and_undoes_it() {
    let world = learned().await;
    let screen = Screen::doing([
        Does::Act(page::UNDO, "memory:staging-port"),
        Does::Act(page::UNDO, "session:one"),
        Does::Act("nothing", ""),
        Does::Back,
    ]);
    runs(&on(&world), "", &screen, &world).await;
    assert!(
        screen
            .page()
            .starts_with("Memory it changed\n- staging-port: new")
    );
    assert_eq!(*world.notes.undone.lock().unwrap(), ["staging-port"]);
    assert_eq!(
        screen.told(),
        ["Undid it. Reflection does not change staging-port that way again"]
    );
}

#[tokio::test]
async fn the_session_behind_a_memory_can_be_opened() {
    let world = learned().await;
    let screen = Screen::doing([
        Does::Act(page::OPEN, "nothing"),
        Does::Act(page::OPEN, "memory:staging-port"),
    ]);
    runs(&on(&world), "", &screen, &world).await;
    let went = screen.went.lock().unwrap().join("");
    assert!(went.contains("one"), "{went}");
}

#[tokio::test]
async fn setup_opens_from_the_page_and_by_its_name() {
    let world = World::new();
    let screen = Screen::doing([Does::Act(page::SETUP, ""), Does::Back, Does::Back]);
    runs(&on(&world), "", &screen, &world).await;
    let pages = screen.shown.pages.lock().unwrap().len();
    assert_eq!(pages, 2);
    let screen = Screen::doing([Does::Back]);
    runs(&on(&world), " setup ", &screen, &world).await;
    assert!(screen.page().starts_with("- Reflection: On"));
}

#[tokio::test]
async fn what_it_cannot_show_is_said() {
    let world = World::new();
    let says = async |slash: &ReflectSlash, args: &str, plain: bool| {
        let screen = Screen {
            plain,
            ..Screen::default()
        };
        runs(slash, args, &screen, &world).await;
        screen.said.into_inner().unwrap().join("\n")
    };
    assert!(
        says(&on(&world), "now", false)
            .await
            .contains("/reflect setup")
    );
    assert!(
        says(&ReflectSlash::Refused, "", false)
            .await
            .contains("trust")
    );
    assert_eq!(
        says(&on(&world), "", true).await,
        "Reflection has read no session yet"
    );
    world.notes.broken.store(true, Ordering::SeqCst);
    assert!(
        says(&on(&world), "", false)
            .await
            .contains("no such folder")
    );

    let without = Reflection {
        kept: world.reflection.kept.clone(),
        project: String::new(),
        settings: world.reflection.settings.clone(),
        memories: MemoryHandle::default(),
        hub: Arc::default(),
    };
    let without = ReflectSlash::On(Arc::new(without));
    assert!(says(&without, "", false).await.contains("memory is off"));
}

#[test]
fn help_says_what_it_is() {
    let slash = ReflectSlash::Refused;
    assert_eq!(
        (slash.name(), slash.usage(), slash.opens()),
        ("reflect", "[setup]", true)
    );
    assert!(slash.details().contains("/reflect setup"));
    assert_eq!(slash.activity(), CommandActivity::new("Opening reflection"));
}

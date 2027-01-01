use serde_json::{Value, json};
use servo_agent_plugin_sdk::PastPart;

use super::*;
use crate::settings::Change;
use crate::slash::ReflectSlash;
use crate::testing::{Screen, World, settings, typed};

const RULE: &str = "staging is on port 8443";

fn said(n: u64) -> Value {
    json!({ "lessons": [{
        "kind": "said", "quotes": [{ "n": n, "text": RULE }],
        "failed": null, "passed": null, "memory": null,
    }] })
}

fn note() -> Value {
    json!({ "notes": [{
        "id": 0, "keep": true, "name": "staging-port", "about": "Staging is on 8443",
        "details": "", "all_said": true, "changes": "new",
    }] })
}

fn work() -> Vec<PastPart> {
    vec![typed(1, RULE)]
}

/// Type `/reflect here`, and wait until nothing is read any more. Gives what it said at once,
/// and what the conversation said later.
async fn asks(world: &World, reflection: &Arc<Reflection>) -> (Vec<String>, Vec<String>) {
    let screen = Screen::doing([]);
    let slash = ReflectSlash::On(Arc::clone(reflection));
    let done =
        servo_agent_plugin_sdk::SlashCommand::run(&slash, "here", &screen, world.handle()).await;
    done.unwrap();
    while !reflection.hub.lock().asked.is_empty() {
        sleep(Duration::from_millis(1)).await;
    }
    tokio::task::yield_now().await;
    (screen.said.into_inner().unwrap(), world.noticed())
}

#[tokio::test]
async fn it_reads_the_open_session_at_once_and_while_it_is_off() {
    let world = World::new();
    let mut off = settings();
    off.auto = false;
    let off = world.set(off);
    world.had("other", 5 * 60 * 60, vec![typed(1, "something else")]);
    world.has(work());
    world.says(&said(1));
    world.says(&note());
    let (first, later) = asks(&world, &off).await;
    assert_eq!(first, [READS]);
    assert_eq!(
        later,
        ["This session was read: 1 memory. Look through it with /reflect"]
    );
    assert_eq!(*world.session.past.read.lock().unwrap(), ["ses_now"]);
    assert_eq!(world.edits().len(), 1);

    // Nothing is paid for twice, and what comes later is read.
    let (_, later) = asks(&world, &off).await;
    assert_eq!(later, [NOTHING_NEW]);
    assert_eq!(world.asked().len(), 2);
    world.has(vec![typed(1, RULE), typed(2, "go on")]);
    world.says(&json!({ "lessons": [] }));
    let (_, later) = asks(&world, &off).await;
    assert_eq!(later, [NO_LESSON]);
}

#[tokio::test]
async fn what_it_suggests_is_not_told_of_once_more() {
    let mut all = settings();
    all.changes = vec![Change::Memory, Change::Permissions];
    let world = World::with(all);
    world.has(vec![typed(1, "never run kubectl apply")]);
    let mut seen = said(1);
    seen["lessons"][0]["quotes"][0]["text"] = json!("never run kubectl apply");
    world.says(&seen);
    let mut denied = note();
    denied["notes"][0]["stops"] = json!("deny");
    denied["notes"][0]["command"] = json!("kubectl apply");
    world.says(&denied);
    let (_, later) = asks(&world, &world.reflection).await;
    assert_eq!(
        later,
        ["This session was read: 1 suggestion. Look through it with /reflect"]
    );
    let there = world.reflection.suggestions();
    assert!(there.len() == 1 && there[0].told);
}

#[tokio::test]
async fn it_says_why_a_session_is_not_read() {
    let world = World::new();
    let (first, later) = asks(&world, &world.reflection).await;
    assert_eq!((first, later), (vec![NOT_ONE.to_owned()], Vec::new()));

    world.has(work());
    for past in world.session.past.list.lock().unwrap().iter_mut() {
        past.purpose = Some(review::PURPOSE.to_owned());
    }
    let (first, _) = asks(&world, &world.reflection).await;
    assert_eq!(first, [OF_OURS]);

    world.has(Vec::new());
    let (_, later) = asks(&world, &world.reflection).await;
    assert_eq!(later, [NOTHING]);

    world.has(work());
    world.says(&json!({ "nothing": 1 }));
    let (_, later) = asks(&world, &world.reflection).await;
    assert_eq!(
        later,
        ["This session was not read: the model gave no clear answer"]
    );
    *world.session.reader.price.lock().unwrap() = None;
    let (_, later) = asks(&world, &world.reflection).await;
    assert!(later[0].contains("price of anthropic/small") && later[0].contains("/reflect setup"));
    *world.session.reader.price.lock().unwrap() = Some(1_000);
    world.reflection.kept.spend(1_000_000, 0).unwrap();
    let (_, later) = asks(&world, &world.reflection).await;
    assert!(later[0].contains("daily limit") && later[0].contains("changes the limit"));
    assert_eq!(world.asked().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn it_waits_for_its_turn_and_is_asked_for_once() {
    let world = World::new();
    world.has(work());
    world.says(&json!({ "lessons": [] }));
    let held = world.reflection.kept.lock().unwrap();
    let slash = ReflectSlash::On(Arc::clone(&world.reflection));
    let screen = Screen::doing([]);
    for _ in 0..2 {
        let done =
            servo_agent_plugin_sdk::SlashCommand::run(&slash, "here", &screen, world.handle());
        done.await.unwrap();
    }
    assert_eq!(*screen.said.lock().unwrap(), [READS, READS_ALREADY]);
    sleep(AGAIN * 5).await;
    assert!(world.asked().is_empty() && world.noticed().is_empty());
    drop(held);
    sleep(AGAIN * 2).await;
    assert_eq!(world.noticed(), [NO_LESSON]);

    // One that is left while it waits is not read.
    world.has(vec![typed(1, RULE), typed(2, "go on")]);
    let held = world.reflection.kept.lock().unwrap();
    let done = servo_agent_plugin_sdk::SlashCommand::run(&slash, "here", &screen, world.handle());
    done.await.unwrap();
    world.leaves();
    sleep(AGAIN * 2).await;
    drop(held);
    assert!(world.reflection.hub.lock().asked.is_empty());
    assert_eq!(world.asked().len(), 1);
}

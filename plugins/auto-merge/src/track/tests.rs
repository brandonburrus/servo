use super::*;
use crate::settings::Settings;
use crate::testing::World;

#[tokio::test]
async fn what_is_followed_is_there_after_a_new_start() {
    let world = World::new();
    world.opened(312, "retry");
    let track = world.follow(312, Settings::default()).await;
    let file = track.home().expect("a folder").join(FILE);
    let kept = read(&file).expect("read").expect("written");
    assert_eq!(kept, track.state().kept);
    assert!(kept.followed[&312].paused.is_none());
    world.hub.forget();
    let again = world.hub.track(&world.ctx(), &world.around);
    assert_eq!(
        again.state().kept.followed[&312].paused.as_deref(),
        Some(RESTARTED)
    );
    // One that cannot be read is moved aside, and the owner hears of it.
    world.hub.forget();
    std::fs::write(&file, "{").expect("written");
    world.heard.take();
    let again = world.hub.track(&world.ctx(), &world.around);
    assert!(again.state().kept.followed.is_empty());
    let said = world.heard.take();
    assert!(
        said.contains("What Auto-Merge follows couldn't be read"),
        "{said}"
    );
    assert!(said.contains("state.json.broken"), "{said}");
    again.update(|state| state.kept.named += 1);
    let aside = file.with_file_name("state.json.broken");
    assert_eq!(std::fs::read_to_string(aside).expect("there"), "{");
    assert!(read(&file).expect("read").is_some());
}

#[test]
fn what_an_older_build_wrote_down_is_still_followed() {
    let kept: Kept = serde_json::from_value(serde_json::json!({
        "branches": ["retry"], "numbers": [312], "looked": true,
        "followed": { "312": {
            "number": 312, "branch": "retry", "settings": Settings::default(), "since_ms": 1,
            "yes": { "head": "abc", "base": "main", "asked_ms": 1 },
            "merges": {
                "yes": { "head": "abc", "base": "main", "asked_ms": null },
                "method": "squash", "name": null,
            },
        } },
    }))
    .expect("read");
    let merges = kept.followed[&312].merges.clone().expect("asked for");
    assert!(matches!(merges.step, MergeStep::Sent { .. }));
    assert_eq!(kept.repository, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_last_of_many_changes_is_what_stays() {
    let world = World::new();
    let track = world.track().await;
    let writers = (0..4_u64).map(|writer| {
        let track = Arc::clone(&track);
        tokio::task::spawn_blocking(move || {
            for number in 0..25 {
                track.update(|state| state.kept.numbers.insert(writer * 100 + number));
            }
        })
    });
    for writer in writers.collect::<Vec<_>>() {
        writer.await.expect("done");
    }
    let file = track.home().expect("a folder").join(FILE);
    let kept = read(&file).expect("read").expect("written");
    assert_eq!(kept.numbers.len(), 100);
    assert!(!world.heard.all().contains("couldn't write down"));
}

#[tokio::test]
async fn it_waits_when_the_project_has_another_repository() {
    let world = World::new();
    world.opened(312, "retry");
    let track = world.follow(312, Settings::default()).await;
    world.step().await;
    let ours = "github.com/you/shop".to_owned();
    assert_eq!(track.state().kept.repository, Some(ours));
    track.update(|state| state.kept.repository = Some("github.com/them/shop".to_owned()));
    world.heard.take();
    world.step().await;
    let said = world.heard.take();
    assert!(
        said.contains(
            "Auto-Merge is paused for #312: it is on for pull requests of github.com/them/shop"
        ),
        "{said}"
    );
    assert!(track.go_on(312).await.is_err());
    // Once nothing is followed, it goes by the one that is there.
    track.stop(312).await;
    world.rest(&track);
    track.able().await.expect("it works here");
    assert!(track.state().kept.numbers.is_empty());
}

#[tokio::test]
async fn one_that_github_no_longer_has_holds_up_no_other() {
    let world = World::new();
    world.opened(313, "other");
    world.opened(312, "retry");
    let track = world.follow(312, Settings::default()).await;
    let gone = |number| {
        world
            .hall
            .pulls
            .lock()
            .unwrap()
            .retain(|one| one.number != number)
    };
    track.update(|state| state.kept.numbers.insert(313));
    track.look().await.expect("GitHub answers");
    assert!(track.state().pulls.contains_key(&313));
    gone(313);
    track.look().await.expect("GitHub answers");
    assert!(!track.state().kept.numbers.contains(&313));
    assert!(track.both(312).expect("followed").0.paused.is_none());
    gone(312);
    track.look().await.expect("GitHub answers");
    let paused = track.state().kept.followed[&312].paused.clone();
    assert_eq!(paused.as_deref(), Some("GitHub no longer has it"));
}

#[tokio::test]
async fn a_folder_that_cannot_be_written_is_told() {
    let world = World::new();
    let track = world.track().await;
    let home = track.home().expect("a folder");
    let _ = std::fs::remove_file(home.join(FILE));
    std::fs::create_dir(home.join(FILE)).expect("a folder in the way");
    track.update(|state| state.kept.numbers.insert(9));
    let said = world.heard.all();
    assert!(
        said.contains("couldn't write down what it follows"),
        "{said}"
    );
}

#[test]
fn a_poisoned_lock_is_still_a_lock() {
    let mutex = Mutex::new(1);
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _held = mutex.lock();
        panic!("held");
    }));
    assert_eq!(*lock(&mutex), 1);
}

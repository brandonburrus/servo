use super::*;
use crate::settings::Settings;
use crate::testing::World;

#[tokio::test]
async fn what_is_followed_is_there_after_a_new_start() {
    let world = World::new();
    world.opened(312, "retry");
    let track = world.follow(312, Settings::default()).await;
    let file = track.home().expect("a folder").join(FILE);
    let kept = read(&file).expect("written");
    assert_eq!(kept, track.state().kept);
    assert!(kept.followed[&312].paused.is_none());
    world.hub.forget();
    let again = world.hub.track(&world.ctx(), &world.around);
    assert_eq!(
        again.state().kept.followed[&312].paused.as_deref(),
        Some(RESTARTED)
    );
    // A file that cannot be read is no file.
    world.hub.forget();
    std::fs::write(&file, "{").expect("written");
    let again = world.hub.track(&world.ctx(), &world.around);
    assert!(again.state().kept.followed.is_empty());
}

#[tokio::test]
async fn a_folder_that_cannot_be_written_is_told() {
    let world = World::new();
    let track = world.track().await;
    let home = track.home().expect("a folder");
    std::fs::create_dir(home.join(format!("{FILE}.tmp"))).expect("a folder in the way");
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

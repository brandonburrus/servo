use super::*;

fn second(cut_off: &CutOff, now: Instant) -> String {
    let [_, next] = cut_off.says(now);
    next
}

#[test]
fn each_try_waits_twice_as_long_as_the_last() {
    let mut now = Instant::now();
    let mut lost = CutOff::new("mini".to_owned(), now);
    let [what, next] = lost.says(now);
    assert_eq!(
        what,
        "Lost the connection to mini. The session goes on there."
    );
    assert_eq!(
        next,
        "Trying again in 1s. Enter to try now, or /detach to leave"
    );
    for wait in [1, 2, 4, 8, 16, 30, 30] {
        assert!(!lost.begins(now), "it waits {wait}");
        now += Duration::from_secs(wait);
        assert!(lost.begins(now), "it waited {wait}");
        assert!(!lost.begins(now), "one at a time");
        assert_eq!(second(&lost, now), "Trying again now. /detach to leave");
        lost.waits(now);
    }
}

#[test]
fn the_person_can_hurry_it_and_is_asked_what_ssh_wants_to_know() {
    let now = Instant::now();
    let mut lost = CutOff::new("mini".to_owned(), now);
    assert!(!lost.hurries(now));
    assert!(lost.begins(now));
    assert!(!lost.hurries(now), "it is at it");
    lost.asks();
    assert!(!lost.begins(now + MOST), "nothing is tried without them");
    assert_eq!(
        second(&lost, now),
        "SSH needs your passphrase. Enter to give it, or /detach to leave"
    );
    assert!(lost.hurries(now));
}

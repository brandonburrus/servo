use super::*;

#[test]
fn it_says_what_is_under_way_and_stops_when_that_is_over() {
    let activity = Activity::new();
    assert_eq!(activity.label(), None);
    let removing = activity.removing();
    assert_eq!(activity.label(), Some("Removing worktree"));
    let adding = activity.adding();
    assert_eq!(activity.label(), Some("Creating new worktree"));
    drop(adding);
    assert_eq!(activity.label(), Some("Removing worktree"));
    drop(removing);
    assert_eq!(activity.label(), None);
}

/// Two sessions can be creating at once, and one finishing does not silence the
/// other.
#[test]
fn work_that_overlaps_is_said_until_the_last_of_it_ends() {
    let activity = Activity::new();
    let first = activity.adding();
    let second = activity.adding();
    drop(first);
    assert_eq!(activity.label(), Some("Creating new worktree"));
    drop(second);
    assert_eq!(activity.label(), None);
}

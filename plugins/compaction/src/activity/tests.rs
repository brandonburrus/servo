use super::*;

#[test]
fn the_status_shows_while_any_compaction_runs_and_clears_with_the_last() {
    let activity = Activity::default();
    let shown = activity.clone();
    assert_eq!(shown.status(), None);

    let first = activity.begin();
    let second = activity.begin();
    assert_eq!(shown.status().as_deref(), Some("Compacting"));
    drop(first);
    assert_eq!(shown.status().as_deref(), Some("Compacting"));
    drop(second);
    assert_eq!(shown.status(), None);
}

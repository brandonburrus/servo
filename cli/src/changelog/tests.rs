use super::*;

#[test]
fn this_build_embeds_a_snapshot_for_its_own_version() {
    let snapshot = installed().expect("the current release ships its changelog");
    let heading = format!("## [{}]", crate::version::VERSION);
    assert!(snapshot.starts_with(&heading), "{snapshot:?}");
    assert!(!snapshot.trim().is_empty(), "{snapshot:?}");
}

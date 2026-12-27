use super::*;

/// Every release is there, from this build's own to the first, and nothing before it.
#[test]
fn this_build_embeds_every_release() {
    let installed = installed();
    let heading = format!("## [{}]", crate::version::VERSION);
    let start: String = installed.chars().take(60).collect();
    assert!(start.starts_with(&heading), "{start:?}");
    assert!(installed.contains("\n## [0.1.0] - "));
    assert!(!installed.contains("## [Unreleased]"));
}

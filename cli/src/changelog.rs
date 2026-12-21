//! The changelog snapshot this build was compiled with.
//!
//! A release ships its notes inside the binary so `/changelog` answers offline.
//! The snapshot is produced at release time from the root `CHANGELOG.md`; a
//! missing or malformed snapshot is not a build error, and reads as absent.

include!(concat!(env!("OUT_DIR"), "/changelog.rs"));

/// The embedded release notes for this build's version, when one shipped.
pub(crate) fn installed() -> Option<&'static str> {
    CHANGELOG
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_build_embeds_a_snapshot_for_its_own_version() {
        let snapshot = installed().expect("the current release ships its changelog");
        let heading = format!("## [{}]", crate::version::VERSION);
        assert!(snapshot.starts_with(&heading), "{snapshot:?}");
        assert!(!snapshot.trim().is_empty(), "{snapshot:?}");
    }
}

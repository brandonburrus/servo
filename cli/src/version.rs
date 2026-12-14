//! The one version string every surface reports.
//!
//! `servo --version` prints it, and the commands that will quote it — `/changelog`
//! and `servo doctor` — format it here rather than each inventing its own, so a
//! bug report that carries the line is enough to find the build.

/// The crate version, from the manifest.
pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The commit this build was made from, or `unknown`. Set by `build.rs`.
const COMMIT: &str = env!("SERVO_COMMIT");

/// The triple this build was compiled for. Set by `build.rs`.
const TARGET: &str = env!("SERVO_TARGET");

/// `servo 0.1.0 (abc1234, aarch64-apple-darwin)`, on one line: a script that
/// probes an install reads the first word, the rest is for the person reading
/// the bug report.
pub(crate) fn line() -> String {
    format!("servo {VERSION} ({COMMIT}, {TARGET})")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_names_the_version_the_commit_and_the_target() {
        let line = line();
        assert!(line.starts_with("servo "), "{line}");
        assert!(line.contains(VERSION), "{line}");
        assert!(line.ends_with(&format!("({COMMIT}, {TARGET})")), "{line}");
        assert!(!line.contains('\n'), "{line}");
    }

    #[test]
    fn the_commit_is_the_short_hash_of_this_build_or_it_says_it_does_not_know() {
        assert!(
            COMMIT == "unknown"
                || (COMMIT.len() == 7 && COMMIT.chars().all(|c| c.is_ascii_hexdigit())),
            "{COMMIT}"
        );
    }

    #[test]
    fn the_target_is_a_triple_rather_than_empty() {
        // A build script that failed to read `TARGET` would leave this empty and
        // the line would read `servo 0.1.0 (abc1234, )`, which says nothing about
        // what was compiled.
        assert!(TARGET.contains('-'), "{TARGET:?}");
    }
}

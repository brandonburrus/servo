//! The one version string every surface reports.
//!
//! `servo --version` prints it, and the commands that will quote it — `/changelog`
//! and `servo doctor` — format it here rather than each inventing their own, so a
//! bug report that carries the line is enough to find the build.

/// The crate version, from the manifest.
pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The triple this build was compiled for. Set by `build.rs`.
const TARGET: &str = env!("SERVO_TARGET");

/// The target triple this build was compiled for.
pub(crate) fn target() -> &'static str {
    TARGET
}

/// `0.1.0 (aarch64-apple-darwin)`: the version a script compares against, and
/// the target that tells a bug report what was compiled.
pub(crate) fn line() -> String {
    format!("{VERSION} ({TARGET})")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_is_the_version_and_the_target_on_one_line() {
        assert_eq!(line(), format!("{VERSION} ({TARGET})"));
        assert!(!line().contains('\n'), "{}", line());
    }

    #[test]
    fn the_line_is_what_a_script_can_compare_against() {
        // The first word of the line is the version, with no program name in
        // front of it, so `servo --version | cut -d' ' -f1` is the version.
        let line = line();
        let first = line.split(' ').next().unwrap_or_default();
        assert_eq!(first, VERSION, "{line}");
        assert!(!line.starts_with("servo"), "{line}");
    }

    #[test]
    fn the_target_is_a_triple_rather_than_empty() {
        // A build script that failed to read `TARGET` would leave this empty and
        // the line would read `0.1.0 ()`, which says nothing about what was
        // compiled.
        assert!(TARGET.contains('-'), "{TARGET:?}");
    }
}

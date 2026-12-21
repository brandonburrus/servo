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
mod tests;

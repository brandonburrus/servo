//! The one line for a person whose commands are reviewed because of an update: nobody chose
//! the mode of their session.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use servo_agent_core::connection::RemoteSession;
use servo_agent_plugin_sdk::{
    PermissionMode, PermissionModeSource, PermissionReport, SessionDriver as _,
};

use crate::update::daily;

/// Written in the cache once the line was shown.
pub(crate) const TOLD_FILE: &str = "auto-mode-told";

fn told(home: &Path) -> PathBuf {
    home.join("cache").join(TOLD_FILE)
}

#[derive(Default)]
pub(super) struct NewMode {
    /// Nothing is left to find out.
    settled: AtomicBool,
}

impl NewMode {
    /// The line for whoever looks at `session`, the first time that there is one.
    pub(super) async fn line(
        &self,
        home: &Path,
        session: Option<Arc<RemoteSession>>,
    ) -> Option<String> {
        if self.settled.load(Ordering::Relaxed) {
            return None;
        }
        let report = session?.permissions().await.ok()?;
        self.settled.store(true, Ordering::Relaxed);
        once(home, &report)
    }
}

fn once(home: &Path, report: &PermissionReport) -> Option<String> {
    let line = line_for(report)?;
    if told(home).exists() {
        return None;
    }
    // One that cannot be kept would be said at every start.
    daily::write(&told(home), b"").ok()?;
    Some(line)
}

fn line_for(report: &PermissionReport) -> Option<String> {
    let by_default = report.mode_source == PermissionModeSource::Default;
    let reviewer = report.reviewer.as_ref()?;
    if report.mode != PermissionMode::Auto || !by_default || reviewer.problem.is_some() {
        return None;
    }
    let (_, model) = reviewer.model.split_once('/')?;
    Some(format!(
        "New: {model} now checks commands before they run. /permissions changes that"
    ))
}

#[cfg(test)]
mod tests {
    use servo_agent_plugin_sdk::ReviewerReport;

    use super::*;

    fn report(mode: PermissionMode, source: PermissionModeSource) -> PermissionReport {
        let mut reviewer = ReviewerReport::default();
        reviewer.model = "anthropic/claude-haiku-5-5".to_owned();
        let mut report = PermissionReport::default();
        report.mode = mode;
        report.mode_source = source;
        report.reviewer = Some(reviewer);
        report
    }

    #[test]
    fn it_is_said_once_for_each_home() {
        let home = tempfile::tempdir().expect("a home");
        let news = report(PermissionMode::Auto, PermissionModeSource::Default);
        assert!(once(home.path(), &news).is_some());
        assert_eq!(once(home.path(), &news), None);
    }

    #[test]
    fn only_a_mode_that_nobody_chose_is_news() {
        let auto = PermissionMode::Auto;
        assert_eq!(
            line_for(&report(auto, PermissionModeSource::Default)).as_deref(),
            Some(
                "New: claude-haiku-5-5 now checks commands before they run. /permissions \
                 changes that"
            )
        );
        for quiet in [
            report(auto, PermissionModeSource::Session),
            report(PermissionMode::All, PermissionModeSource::Default),
            report(PermissionMode::Manual, PermissionModeSource::Default),
        ] {
            assert_eq!(line_for(&quiet), None);
        }
        let mut stuck = report(auto, PermissionModeSource::Default);
        stuck.reviewer.as_mut().expect("one").problem = Some("no key".to_owned());
        assert_eq!(line_for(&stuck), None);
    }
}

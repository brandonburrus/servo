//! `logout`: whether sessions that run here end when the owner logs out.

use serde_json::json;

use super::super::report::{CheckResult, Status, check};
use crate::login::Ends;

/// A row only where there is something to warn about.
pub(crate) fn logout_check(ends: Option<Ends>) -> Option<CheckResult> {
    let (summary, hint, data) = match ends? {
        Ends::WithTheLogin => (
            "logging out ends running sessions, because KillUserProcesses is on in logind.conf",
            "to keep them running, set KillUserProcesses=no in /etc/systemd/logind.conf and restart the computer",
            json!({ "kill_user_processes": true }),
        ),
        Ends::WithTheLast => (
            "logging out everywhere ends running sessions, because lingering is off",
            "to keep them running, run loginctl enable-linger",
            json!({ "linger": false }),
        ),
    };
    Some(check("logout", Status::Warn, summary, Some(hint), data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_is_a_row_only_for_a_warning() {
        assert!(logout_check(None).is_none());
        for (ends, why, what) in [
            (
                Ends::WithTheLogin,
                "KillUserProcesses is on",
                "KillUserProcesses=no in /etc/systemd/logind.conf",
            ),
            (
                Ends::WithTheLast,
                "lingering is off",
                "loginctl enable-linger",
            ),
        ] {
            let row = logout_check(Some(ends)).expect("a row");
            assert_eq!((row.id.as_str(), row.status), ("logout", Status::Warn));
            assert!(row.summary.contains(why), "{}", row.summary);
            assert!(row.hint.expect("a hint").contains(what));
        }
    }
}

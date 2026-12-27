use std::cell::Cell;

use super::*;

const LOGIN: &str = "0::/user.slice/user-1000.slice/session-3.scope\n";

/// Whether a program in `cgroups` ends, where `loginctl` says `logind` of itself and knows
/// the user as `me`.
fn ends(cgroups: &str, logind: &str) -> Option<bool> {
    ends_at_logout(cgroups, |args| match args {
        ["show-user", "1000", "--property=Name"] => Some("Name=me\n".to_owned()),
        ["show-user", property, ..] if property.starts_with("--") => Some(logind.to_owned()),
        _ => panic!("asked for {args:?}"),
    })
}

#[test]
fn a_login_goes_by_kill_user_processes_and_by_whom_it_names() {
    for (logind, ended) in [
        ("KillUserProcesses=no\n", false),
        ("KillUserProcesses=yes\n", true),
        ("KillUserProcesses=yes\nKillExcludeUsers=root\n", true),
        ("KillUserProcesses=yes\nKillExcludeUsers=root me\n", false),
        ("KillUserProcesses=yes\nKillOnlyUsers=you\n", false),
        ("KillUserProcesses=yes\nKillOnlyUsers=you me\n", true),
        (
            "KillUserProcesses=yes\nKillOnlyUsers=me\nKillExcludeUsers=me\n",
            false,
        ),
    ] {
        assert_eq!(ends(LOGIN, logind), Some(ended), "{logind}");
    }
}

/// The first version of control groups has a line for each controller.
#[test]
fn the_line_of_systemd_is_found_among_the_others() {
    let cgroups = format!("12:cpu,cpuacct:/user.slice\n1:name=systemd{}", &LOGIN[2..]);
    assert_eq!(ends(&cgroups, "KillUserProcesses=yes\n"), Some(true));
}

#[test]
fn nothing_is_asked_outside_of_the_scope_of_a_login() {
    for cgroups in [
        "",
        "0::/\n",
        "0::/system.slice/actions.service\n",
        "0::/user.slice/user-1000.slice\n",
        "0::/user.slice/user-1000.slice/user@1000.service/app.slice/vte-spawn-1.scope\n",
        "1:name=elogind:/3\n",
    ] {
        let asked = ends_at_logout(cgroups, |args| panic!("asked for {args:?}"));
        assert_eq!(asked, Some(false), "{cgroups}");
    }
}

#[test]
fn a_login_manager_that_does_not_say_is_asked_no_more() {
    let asked = Cell::new(0);
    let silent = |_: &[&str]| {
        asked.set(asked.get() + 1);
        None
    };
    assert_eq!(ends_at_logout(LOGIN, silent), None);
    assert_eq!(asked.get(), 1);
    assert_eq!(ends(LOGIN, ""), None);
}

#[test]
fn there_is_a_row_only_for_a_warning() {
    assert!(logout_check(false).is_none());
    let row = logout_check(true).expect("a row");
    assert_eq!((row.id.as_str(), row.status), ("logout", Status::Warn));
    assert!(row.summary.contains("logging out ends running sessions"));
    let hint = row.hint.expect("a hint");
    assert!(hint.contains("KillUserProcesses=no in /etc/systemd/logind.conf"));
}

use std::cell::RefCell;

use super::*;

const LOGIN: &str = "0::/user.slice/user-1000.slice/session-3.scope\n";
const DESKTOP: &str =
    "0::/user.slice/user-1000.slice/user@1000.service/app.slice/vte-spawn-1.scope\n";

/// What ends a program in `cgroups`, where `loginctl` knows `logind` and `user`.
fn ends(cgroups: &str, logind: &str, user: &str) -> Option<EndsBy> {
    ends_by(cgroups, |args| match args {
        ["show-user", "1000", ..] => Some(user.to_owned()),
        ["show-user", property, ..] if property.starts_with("--") => Some(logind.to_owned()),
        _ => panic!("asked for {args:?}"),
    })
}

#[test]
fn lingering_keeps_what_a_desktop_started_and_nothing_else_does() {
    let off = "KillUserProcesses=no\n";
    assert_eq!(ends(DESKTOP, off, "Linger=no\n"), Some(EndsBy::Linger));
    assert_eq!(ends(DESKTOP, off, "Linger=yes\n"), None);
}

#[test]
fn a_login_goes_by_kill_user_processes_and_by_whom_it_names() {
    let user = "Name=me\n";
    for (logind, ended) in [
        ("KillUserProcesses=no\n", false),
        ("KillUserProcesses=yes\n", true),
        ("KillUserProcesses=yes\nKillExcludeUsers=root\n", true),
        ("KillUserProcesses=yes\nKillExcludeUsers=root me\n", false),
        ("KillUserProcesses=yes\nKillOnlyUsers=you\n", false),
        ("KillUserProcesses=yes\nKillOnlyUsers=you me\n", true),
    ] {
        let expected = ended.then_some(EndsBy::KillUserProcesses);
        assert_eq!(ends(LOGIN, logind, user), expected, "{logind}");
    }
}

/// The first version of control groups has a line for each controller.
#[test]
fn the_line_of_systemd_is_found_among_the_others() {
    let cgroups =
        "12:cpu,cpuacct:/user.slice\n1:name=systemd:/user.slice/user-1000.slice/session-3.scope\n";
    let ended = ends(cgroups, "KillUserProcesses=yes\n", "Name=me\n");
    assert_eq!(ended, Some(EndsBy::KillUserProcesses));
}

#[test]
fn nothing_is_asked_outside_of_a_login() {
    for cgroups in [
        "",
        "0::/\n",
        "0::/system.slice/actions.service\n",
        "0::/user.slice/user-1000.slice\n",
        "1:name=elogind:/3\n",
    ] {
        assert_eq!(ends_by(cgroups, |args| panic!("asked for {args:?}")), None);
    }
}

#[test]
fn a_login_manager_that_does_not_answer_is_no_warning_and_asked_once() {
    for cgroups in [LOGIN, DESKTOP] {
        let asked = RefCell::new(0);
        let silent = |_: &[&str]| {
            *asked.borrow_mut() += 1;
            None
        };
        assert_eq!(ends_by(cgroups, silent), None);
        assert_eq!(*asked.borrow(), 1);
        assert_eq!(ends(cgroups, "", ""), None);
    }
}

#[test]
fn the_warning_names_the_setting_and_no_ending_has_no_row() {
    assert!(logout_check(None).is_none());
    for (ends_by, setting, fix) in [
        (EndsBy::Linger, "Linger", "loginctl enable-linger"),
        (
            EndsBy::KillUserProcesses,
            "KillUserProcesses",
            "KillUserProcesses=no",
        ),
    ] {
        let row = logout_check(Some(ends_by)).expect("a row");
        assert_eq!(row.status, Status::Warn);
        assert_eq!(row.data["setting"], setting);
        assert!(row.hint.expect("a hint").contains(fix));
    }
}

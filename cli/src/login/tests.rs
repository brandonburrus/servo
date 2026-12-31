use std::cell::RefCell;

use super::*;

const LOGIN: &str = "0::/user.slice/user-1000.slice/session-3.scope\n";
const DESKTOP: &str =
    "0::/user.slice/user-1000.slice/user@1000.service/app.slice/vte-spawn-1.scope\n";
const KILLS: &str = "KillUserProcesses=yes\n";

/// A systemd that knows the user 1000 as `me`, and what it was asked to start.
struct Systemd {
    logind: &'static str,
    linger: &'static str,
    /// Whether the owner's service manager can be reached, and since when it knows `OOMPolicy`.
    manager: bool,
    knows_oom: bool,
    started: RefCell<Vec<String>>,
}

impl Systemd {
    fn new(logind: &'static str) -> Self {
        Self {
            logind,
            linger: "Linger=no\n",
            manager: true,
            knows_oom: true,
            started: RefCell::default(),
        }
    }

    fn answer(&self, program: &str, args: &[&str]) -> Option<String> {
        match (program, args) {
            ("loginctl", ["show-user", "1000", "--property=Name"]) => Some("Name=me\n".to_owned()),
            ("loginctl", ["show-user", "1000", "--property=Linger"]) => {
                Some(self.linger.to_owned())
            }
            ("loginctl", ["show-user", property, ..]) if property.starts_with("--") => {
                Some(self.logind.to_owned())
            }
            ("busctl", ["--user", "get-property", ..]) => self.manager.then(String::new),
            ("busctl", ["--user", "call", _, _, _, call @ ..]) => {
                let call = call.join(" ");
                let fits = self.knows_oom || !call.contains("OOMPolicy");
                self.started.borrow_mut().push(call);
                (self.manager && fits).then(String::new)
            }
            _ => panic!("asked {program} for {args:?}"),
        }
    }

    fn ends(&self, cgroups: &str) -> Option<Ends> {
        ends_at_logout(cgroups, "1000", |program, args| self.answer(program, args))
    }

    fn moves(&self, cgroups: &str, me: &str) -> bool {
        move_out(cgroups, me, 42, "servo-session.scope", |program, args| {
            self.answer(program, args)
        })
    }
}

#[test]
fn a_login_goes_by_kill_user_processes_and_by_whom_it_names() {
    for (logind, ended) in [
        ("KillUserProcesses=no\n", Some(false)),
        ("KillUserProcesses=yes\n", Some(true)),
        ("KillUserProcesses=yes\nKillExcludeUsers=root\n", Some(true)),
        (
            "KillUserProcesses=yes\nKillExcludeUsers=root me\n",
            Some(false),
        ),
        ("KillUserProcesses=yes\nKillOnlyUsers=you\n", Some(false)),
        ("KillUserProcesses=yes\nKillOnlyUsers=you me\n", Some(true)),
        (
            "KillUserProcesses=yes\nKillOnlyUsers=me\nKillExcludeUsers=me\n",
            Some(false),
        ),
        ("", None),
    ] {
        let systemd = Systemd::new(logind);
        let said = kills("1000", &|program: &str, args: &[&str]| {
            systemd.answer(program, args)
        });
        assert_eq!(said, ended, "{logind}");
        assert_eq!(systemd.moves(LOGIN, "1000"), ended == Some(true));
    }
}

/// The first version of control groups has a line for each controller.
#[test]
fn the_line_of_systemd_is_found_among_the_others() {
    let cgroups = format!("12:cpu,cpuacct:/user.slice\n1:name=systemd{}", &LOGIN[2..]);
    assert_eq!(place(&cgroups), Some(Place::Login("1000")));
    assert_eq!(place(DESKTOP), Some(Place::Manager("1000")));
}

#[test]
fn nothing_is_asked_where_no_login_matters() {
    let nobody = |program: &str, args: &[&str]| panic!("asked {program} for {args:?}");
    for cgroups in [
        "",
        "0::/\n",
        "0::/system.slice/actions.service\n",
        "0::/user.slice/user-1000.slice\n",
        "1:name=elogind:/3\n",
    ] {
        assert_eq!(ends_at_logout(cgroups, "1000", nobody), None, "{cgroups}");
        assert!(!move_out(cgroups, "1000", 42, "a.scope", nobody));
    }
    // It is where it should be already, and the login of somebody else is not to be left.
    assert!(!move_out(DESKTOP, "1000", 42, "a.scope", nobody));
    assert!(!move_out(LOGIN, "0", 42, "a.scope", nobody));
}

#[test]
fn a_host_moves_with_all_that_it_is_and_outlives_what_runs_out_of_memory() {
    let systemd = Systemd::new(KILLS);
    assert!(systemd.moves(LOGIN, "1000"));
    let asked = "StartTransientUnit ssa(sv)a(sa(sv)) servo-session.scope fail 4 \
                 Description s Servo session PIDs au 1 42 \
                 CollectMode s inactive-or-failed OOMPolicy s continue 0";
    assert_eq!(*systemd.started.borrow(), [asked]);
}

#[test]
fn an_older_systemd_is_asked_for_what_it_knows() {
    let systemd = Systemd {
        knows_oom: false,
        ..Systemd::new(KILLS)
    };
    assert!(systemd.moves(LOGIN, "1000"));
    let started = systemd.started.borrow();
    assert_eq!(started.len(), 2);
    assert!(started[1].contains(" fail 3 ") && !started[1].contains("OOMPolicy"));
}

#[test]
fn a_host_without_a_manager_stays_and_ends_with_its_login() {
    let systemd = Systemd {
        manager: false,
        linger: "Linger=yes\n",
        ..Systemd::new(KILLS)
    };
    assert!(!systemd.moves(LOGIN, "1000"));
    assert_eq!(systemd.ends(LOGIN), Some(Ends::WithTheLogin));
}

/// After `su`, the manager is of the one who logged in.
#[test]
fn a_host_in_the_login_of_somebody_else_ends_with_it() {
    let systemd = Systemd::new(KILLS);
    let ends = ends_at_logout(LOGIN, "0", |program, args| systemd.answer(program, args));
    assert_eq!(ends, Some(Ends::WithTheLogin));
}

#[test]
fn what_is_in_the_manager_goes_by_lingering() {
    for (linger, ends) in [
        ("Linger=no\n", Some(Ends::WithTheLast)),
        ("Linger=yes\n", None),
        ("", None),
    ] {
        let systemd = Systemd {
            linger,
            ..Systemd::new(KILLS)
        };
        assert_eq!(systemd.ends(LOGIN), ends, "{linger}");
        assert_eq!(systemd.ends(DESKTOP), ends, "{linger}");
    }
}

#[test]
fn what_a_login_leaves_behind_goes_on_without_lingering() {
    let systemd = Systemd::new("KillUserProcesses=no\n");
    assert_eq!(systemd.ends(LOGIN), None);
}

/// A bare name would be looked up on `PATH` when it is started, folders of the project
/// included.
#[test]
fn a_program_of_systemd_is_looked_up_before_it_is_run() {
    for name in ["loginctl", "busctl"] {
        let program = asking(name, &[]).map(|command| command.get_program().to_owned());
        assert!(program.is_none_or(|program| std::path::Path::new(&program).is_absolute()));
    }
}

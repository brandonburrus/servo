//! `servo --on`: a session of another machine, which another home of this one stands in for.

use std::os::unix::fs::{PermissionsExt, symlink};

use super::terminal::Terminal;
use super::*;

/// Runs what `ssh` is told to on the other machine, whose home is `$FAR`, and keeps the number of
/// its process there. No other `servo` than its own is found there.
const SSH: &str = "#!/bin/sh\n\
                   for last; do :; done\n\
                   echo $$ > \"$FAR/.connected\"\n\
                   HOME=$FAR SHELL=/bin/sh PATH=/usr/bin:/bin exec /bin/sh -c \"$last\"\n";

/// This machine, and the one that it calls `mini`.
struct Both {
    here: Home,
    mini: Home,
}

impl Both {
    fn new() -> Self {
        let (here, mini) = (Home::new(), Home::new());
        let ssh = here.path().join("bin/ssh");
        std::fs::create_dir_all(here.path().join("bin")).expect("a folder");
        std::fs::write(&ssh, SSH).expect("a program");
        std::fs::set_permissions(&ssh, PermissionsExt::from_mode(0o755)).expect("it runs");
        let bin = mini.path().join(".local/bin");
        std::fs::create_dir_all(&bin).expect("a folder");
        symlink(harness::binary("servo-fixture"), bin.join("servo")).expect("a link");
        std::fs::write(mini.path().join(".profile"), "echo Welcome to mini\n").expect("a profile");
        std::fs::create_dir(mini.path().join("app")).expect("a folder");
        Self { here, mini }
    }

    fn open(&self, mock: &Mock, args: &[&str]) -> Terminal {
        let program = harness::binary("servo-fixture");
        let args = [&["--on", "mini"], args].concat();
        Terminal::of(&program, self.here.path(), mock, &args, |command| {
            let path = command.get_env("PATH").unwrap_or_default().to_owned();
            let mut first = self.here.path().join("bin").into_os_string();
            first.push(":");
            first.push(path);
            command.env("PATH", first);
            command.env("FAR", self.mini.path());
        })
    }

    /// End the connection as a network that is gone does.
    fn cut(&self) {
        let pid = std::fs::read_to_string(self.mini.path().join(".connected"));
        let pid = pid.expect("it was connected").trim().parse();
        signal(pid.expect("a number"), "KILL");
    }
}

#[test]
fn a_session_there_is_shown_here_and_goes_on_without_it() {
    let both = Both::new();
    let mock = Mock::start(vec![
        calls("pwd; touch made-there"),
        says("All done there."),
    ]);
    let mut terminal = both.open(&mock, &["--cwd", "app"]);
    terminal.wait_until_ready();
    terminal.wait_for("mini:~/app");
    terminal.type_at("make it\r");
    terminal.wait_for("All done there.");
    assert!(both.mini.path().join("app/made-there").exists());
    let host = both.mini.host();
    assert!(both.here.never_had_a_host());

    terminal.type_at("/provider\r");
    terminal.wait_for("/provider cannot reach mini, so it did nothing");
    terminal.type_at("/detach\r");
    assert_eq!(terminal.wait_for_exit(), 0);
    let back = format!("servo --on mini -r {}", host.session);
    assert!(
        terminal.last_words().contains(&back),
        "{}",
        terminal.last_words()
    );

    let mut terminal = both.open(&mock, &["-r"]);
    terminal.wait_for("All done there.");
    terminal.wait_until_ready();
    both.cut();
    assert_ne!(terminal.wait_for_exit(), 0);
    let said = terminal.last_words();
    assert!(
        said.contains("Lost the connection to mini. The session goes on there."),
        "{said}"
    );
    assert!(said.contains(&back), "{said}");
    assert_eq!(both.mini.host().pid, host.pid);
    both.mini.stop_all();
}

#[test]
fn a_machine_that_cannot_be_used_says_why_before_anything_is_drawn() {
    let both = Both::new();
    let mock = Mock::start(Vec::new());
    std::fs::remove_file(both.mini.path().join(".local/bin/servo")).expect("it was there");
    let mut terminal = both.open(&mock, &["-r"]);
    assert_eq!(terminal.wait_for_exit(), 1);
    terminal.wait_for("Servo was not found on mini");

    let mut terminal = both.open(&mock, &[]);
    assert_eq!(terminal.wait_for_exit(), 2);
    terminal.wait_for("--on mini needs a session or a folder");
}

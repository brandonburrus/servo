//! `servo --on`: a session of another machine, which another home of this one stands in for.

use std::ffi::{OsStr, OsString};
use std::os::unix::fs::{PermissionsExt, symlink};

use super::terminal::Terminal;
use super::*;

/// Runs what `ssh` is told to on the other machine, whose home is `$FAR`, and keeps the number of
/// its process there. No other `servo` than its own is found there. While there is a `.says`, that
/// is all that comes of it.
const SSH: &str = "#!/bin/sh\n\
                   if [ -e \"$FAR/.says\" ]; then cat \"$FAR/.says\" >&2; exit 255; fi\n\
                   for last; do :; done\n\
                   echo $$ > \"$FAR/.connected\"\n\
                   HOME=$FAR SHELL=/bin/sh PATH=/usr/bin:/bin exec /bin/sh -c \"$last\"\n";

/// This machine, and the one that it calls `mini`.
struct Both {
    here: Home,
    mini: Home,
    /// Where the owner's programs are, which no session writes in.
    bin: tempfile::TempDir,
}

impl Both {
    fn new() -> Self {
        let (here, mini) = (Home::new(), Home::new());
        let programs = tempfile::tempdir().expect("a folder");
        let ssh = programs.path().join("ssh");
        std::fs::write(&ssh, SSH).expect("a program");
        std::fs::set_permissions(&ssh, PermissionsExt::from_mode(0o755)).expect("it runs");
        let bin = mini.path().join(".local/bin");
        std::fs::create_dir_all(&bin).expect("a folder");
        symlink(harness::binary("servo-fixture"), bin.join("servo")).expect("a link");
        std::fs::write(mini.path().join(".profile"), "echo Welcome to mini\n").expect("a profile");
        std::fs::create_dir(mini.path().join("app")).expect("a folder");
        Self {
            here,
            mini,
            bin: programs,
        }
    }

    fn open(&self, mock: &Mock, args: &[&str]) -> Terminal {
        let program = harness::binary("servo-fixture");
        let args = [&["--on", "mini"], args].concat();
        Terminal::of(&program, self.here.path(), mock, &args, |command| {
            let path = self.path_with_ssh(command.get_env("PATH"));
            command.env("PATH", path);
            command.env("FAR", self.mini.path());
        })
    }

    /// `path` with this `ssh` before any other.
    fn path_with_ssh(&self, path: Option<&OsStr>) -> OsString {
        let mut first = self.bin.path().as_os_str().to_owned();
        first.push(":");
        first.push(path.unwrap_or_default());
        first
    }

    /// What `servo` prints here when it is called with `args`.
    fn prints(&self, mock: &Mock, args: &[&str]) -> String {
        let program = "servo-fixture";
        let mut command = harness::command_for(program, self.here.path(), &mock.base_url());
        let path = std::env::var_os("PATH");
        command.env("PATH", self.path_with_ssh(path.as_deref()));
        let output = command.env("FAR", self.mini.path()).args(args).output();
        let output = output.expect("it runs");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).expect("text")
    }

    fn says(&self) -> std::path::PathBuf {
        self.mini.path().join(".says")
    }

    fn connects_again(&self) {
        std::fs::remove_file(self.says()).expect("it was there");
    }

    /// End the connection as a network that is gone does, after which `ssh` only `says`.
    fn cut(&self, says: &str) {
        std::fs::write(self.says(), says).expect("written");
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
    assert_eq!(both.mini.host().pid, host.pid);
    terminal.type_at("/detach\r");
    assert_eq!(terminal.wait_for_exit(), 0);
    both.mini.stop_all();
}

#[test]
fn a_connection_that_is_lost_is_made_again() {
    let both = Both::new();
    let mock = Mock::start(vec![says("First answer."), says("Second answer.")]);
    let mut terminal = both.open(&mock, &["--cwd", "app"]);
    terminal.wait_until_ready();
    terminal.type_at("one\r");
    terminal.wait_for("First answer.");
    terminal.wait_until_idle();
    let host = both.mini.host();
    let lost = "Lost the connection to mini. The session goes on there.";
    let back = |text: &str| !text.contains("Lost the connection");

    both.cut("ssh: connect to host mini port 22: Operation timed out\n");
    terminal.wait_for(lost);
    // What is typed stays, and `Enter` only hurries the next try.
    terminal.type_at("two");
    terminal.wait_for("two");
    terminal.type_at("\r");
    terminal.wait_for("Trying again in");
    assert!(terminal.text().contains("two"), "{}", terminal.text());
    both.connects_again();
    terminal.until("came back", back);
    assert!(
        terminal.text().contains("First answer."),
        "{}",
        terminal.text()
    );
    terminal.type_at("\r");
    terminal.wait_for("Second answer.");
    terminal.wait_until_idle();
    assert_eq!(both.mini.host().pid, host.pid);

    // What `ssh` would ask is asked once the person is there for it.
    both.cut("me@mini: Permission denied (publickey,password).\n");
    terminal.wait_for("SSH needs your passphrase. Enter to give it, or /detach to leave");
    both.connects_again();
    terminal.type_at("\r");
    terminal.until("came back", back);

    both.cut("ssh: connect to host mini port 22: No route to host\n");
    terminal.wait_for(lost);
    terminal.type_at("/detach\r");
    assert_eq!(terminal.wait_for_exit(), 0);
    let said = terminal.last_words();
    let again = format!("servo --on mini -r {}", host.session);
    assert!(
        said.contains("Detached. Come back with:") && said.contains(&again),
        "{said}"
    );
    both.mini.stop_all();
}

/// Nothing keeps a session that nobody wrote in, so another one takes its place unnoticed.
#[test]
fn a_connection_that_is_lost_before_the_first_message_keeps_what_was_typed() {
    let both = Both::new();
    let mock = Mock::start(vec![says("First answer.")]);
    let mut terminal = both.open(&mock, &["--cwd", "app"]);
    terminal.wait_until_ready();
    terminal.type_at("half a thought");
    terminal.wait_for("half a thought");
    both.cut("ssh: connect to host mini port 22: Operation timed out\n");
    terminal.wait_for("Lost the connection to mini.");
    both.connects_again();
    terminal.until("came back", |text| !text.contains("Lost the connection"));
    terminal.wait_for("half a thought");
    terminal.type_at("\r");
    terminal.wait_for("First answer.");
    terminal.type_at("/detach\r");
    assert_eq!(terminal.wait_for_exit(), 0);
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
}

#[test]
fn the_sessions_there_are_listed_opened_and_printed_here() {
    let both = Both::new();
    let mock = Mock::start(vec![says("Tidied."), says("Swept.")]);
    let mut terminal = both.open(&mock, &["--cwd", "app"]);
    terminal.wait_until_ready();
    terminal.type_at("tidy the shed\r");
    terminal.wait_for("Tidied.");
    terminal.wait_until_idle();
    let id = both.mini.host().session;
    terminal.type_at("/detach\r");
    assert_eq!(terminal.wait_for_exit(), 0);

    let mut list = both.open(&mock, &[]);
    list.wait_for("Sessions on mini");
    list.wait_for("tidy the shed");
    list.wait_for("mini:~/app");
    // It connects again by itself with no session on screen either.
    both.cut("ssh: connect to host mini port 22: Operation timed out\n");
    list.wait_for("Lost the connection to mini. Trying again");
    both.connects_again();
    list.until("came back", |text| !text.contains("Lost the connection"));
    list.type_at("\r");
    list.wait_for("Tidied.");
    list.wait_until_ready();
    list.type_at("/sessions\r");
    list.wait_for("Sessions on mini");
    list.wait_for("Open in this terminal");
    list.type_at("\u{e}");
    list.wait_for("What should it do?");
    list.type_at("sweep it\r");
    list.wait_for("Started sweep it");
    list.type_at("\u{1b}");
    list.wait_until_ready();
    list.type_at("/detach\r");
    assert_eq!(list.wait_for_exit(), 0);
    assert!(both.here.never_had_a_host());
    assert_eq!(both.mini.hosts().len(), 2);

    let printed = both.prints(&mock, &["session", "ls", "--json", "--on", "mini"]);
    assert!(
        printed.contains(id.as_str()) && printed.contains("sweep it"),
        "{printed}"
    );
    both.mini.stop_all();
}

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::Instant;

use super::*;

/// A folder with a stand-in for each program, which does `script`. Only what is in it is
/// ever found, so that no test shows anything to whoever runs it.
fn stand_ins(script: &str) -> tempfile::TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    for name in ["osascript", "notify-send"] {
        let program = folder.path().join(name);
        fs::write(&program, format!("#!/bin/sh\n{script}\n")).expect("written");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).expect("runnable");
    }
    folder
}

/// Have `program` of `folder` notify, and give what it was called with, one word a line.
async fn called(folder: &Path, program: Program, title: &str) -> Vec<String> {
    let said = folder.join("said");
    let command = program.command(title, "Needs you: permission");
    let mut command = command.expect("found by name");
    command.env("PATH", folder).env("SAID", &said);
    run(command, PATIENCE).await;
    let said = fs::read_to_string(said).expect("it was called");
    said.lines().map(str::to_owned).collect()
}

/// A title is a session's, and so what a model or a file may have said.
#[tokio::test]
async fn the_text_is_an_argument_of_its_own_and_never_a_script_or_an_option() {
    let folder = stand_ins(r#"printf '%s\n' "$@" > "$SAID""#);
    for title in ["Billing export", "-e", "\" & (do shell script \"id\") & \""] {
        let mac = called(folder.path(), Program::Osascript, title).await;
        assert_eq!(
            mac,
            [
                "-e",
                "on run argv",
                "-e",
                "display notification (item 2 of argv) with title (item 1 of argv)",
                "-e",
                "end run",
                "--",
                title,
                "Needs you: permission",
            ]
        );
        let linux = called(folder.path(), Program::NotifySend, title).await;
        assert_eq!(
            linux,
            ["--app-name=Servo", "--", title, "Needs you: permission"]
        );
    }
}

/// A folder that commands of the agent write to can come first on `PATH`.
#[test]
fn the_program_of_a_mac_is_run_from_where_the_system_has_it() {
    let command = Program::Osascript.named(false, "title", "line");
    let command = command.expect("its one place");
    assert_eq!(command.as_std().get_program(), "/usr/bin/osascript");
}

/// A bare name would be looked up on `PATH` when it is started, folders of the project
/// included.
#[test]
fn what_shows_a_notification_elsewhere_is_looked_up_before_it_is_run() {
    let command = Program::NotifySend.named(false, "title", "line");
    let program = command.map(|command| command.as_std().get_program().to_owned());
    assert!(program.is_none_or(|program| Path::new(&program).is_absolute()));
}

#[tokio::test]
async fn a_program_that_is_missing_fails_or_hangs_holds_nobody_up() {
    let nothing = tempfile::tempdir().expect("a folder");
    let failing = stand_ins("exit 1");
    let hanging = stand_ins("while :; do :; done");
    let patience = Duration::from_millis(300);
    let began = Instant::now();
    for folder in [&nothing, &failing, &hanging] {
        let command = Program::HERE.command("title", "line");
        let mut command = command.expect("found by name");
        command.env("PATH", folder.path());
        run(command, patience).await;
    }
    assert!(began.elapsed() < PATIENCE, "{:?}", began.elapsed());
}

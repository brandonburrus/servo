use std::fs;
use std::os::unix::fs::PermissionsExt as _;

use super::*;

/// The program `name` in `folder`, which does `script`.
fn program(folder: &Path, name: &str, script: &str) -> PathBuf {
    let program = folder.join(name);
    fs::write(&program, format!("#!/bin/sh\n{script}\n")).expect("written");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).expect("runnable");
    program
}

/// A `servo` that prints what it has as the real one does.
const SERVO: &str = r#"test "$SERVO_AUTOMATIONS_PART" = environment || exit 1
test "$*" = 'automation serve' || exit 1
printf '\0servo-environment\0'
printf 'KEY=%s\0SHLVL=3\0SERVO_AUTOMATIONS_PART=environment\0' "$KEY"
printf '\0servo-environment\0'"#;

fn pairs(environment: &Environment) -> Vec<(&str, &str)> {
    let text = |text: &'_ OsString| -> &'static str {
        Box::leak(text.to_str().expect("text").to_owned().into_boxed_str())
    };
    environment
        .iter()
        .map(|(name, value)| (text(name), text(value)))
        .collect()
}

#[test]
fn the_variables_are_what_stands_between_the_edges() {
    let said = b"Welcome\n\0servo-environment\0A=1\0B=x=y\nz\0EMPTY=\0PWD=/tmp\0noise\0\
                 \0servo-environment\0bye";
    let found = parse(said).expect("both edges are there");
    assert_eq!(pairs(&found), [("A", "1"), ("B", "x=y\nz"), ("EMPTY", "")]);
    assert_eq!(parse(b"\0servo-environment\0A=1\0"), None);
    assert_eq!(parse(b"nothing"), None);
}

#[test]
fn a_shell_tells_what_its_profile_exports_whatever_else_that_does() {
    let folder = tempfile::tempdir().expect("a folder");
    let servo = program(folder.path(), "servo it", SERVO);
    // What the profile leaves behind keeps the pipe open.
    let shell = program(
        folder.path(),
        "shell",
        "test \"$1 $2 $3\" = '-l -i -c' || exit 1\necho hello\nexport KEY='a b'\n\
         sleep 3 &\neval \"$4\"\nsleep 3",
    );
    let began = Instant::now();
    let found = of_shell(&shell, &servo, PATIENCE).expect("it says it");
    assert_eq!(pairs(&found), [("KEY", "a b")]);
    assert!(began.elapsed() < Duration::from_secs(3));
}

#[test]
fn a_shell_that_says_nothing_is_given_up_on() {
    let folder = tempfile::tempdir().expect("a folder");
    let servo = program(folder.path(), "servo", SERVO);
    let patience = Duration::from_millis(200);
    let slow = program(folder.path(), "slow", "exec sleep 30");
    let began = Instant::now();
    let why = of_shell(&slow, &servo, patience).unwrap_err();
    assert!(why.contains("took longer"), "{why}");
    assert!(began.elapsed() < Duration::from_secs(10));
    let failing = program(folder.path(), "failing", "exit 1");
    let why = of_shell(&failing, &servo, PATIENCE).unwrap_err();
    assert!(why.contains("without saying it"), "{why}");
    let why = of_shell(Path::new("/nothing"), &servo, PATIENCE).unwrap_err();
    assert!(why.contains("/nothing could not be started"), "{why}");
    // It could end the quotes that it is put in.
    let why = of_shell(&slow, Path::new("/it's/servo"), PATIENCE).unwrap_err();
    assert!(why.contains("a quote"), "{why}");
}

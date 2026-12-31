use std::os::unix::fs::PermissionsExt as _;

use super::*;

#[test]
fn a_temporary_home_is_private_and_goes() {
    let home = Home::temporary().expect("a home");
    let path = home.path.clone();
    let mode = std::fs::metadata(&path)
        .expect("it is there")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
    std::fs::write(path.join("file"), "text").expect("written");
    drop(home);
    assert!(!path.exists());
}

#[test]
fn a_home_that_is_kept_stays() {
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("a/b");
    drop(Home::kept(&path).expect("a home"));
    assert!(path.is_dir());
}

#[test]
fn what_a_killed_program_left_is_removed_and_nothing_else() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut gone = std::process::Command::new("true")
        .spawn()
        .expect("it starts");
    let old = gone.id();
    gone.wait().expect("it ends");
    let of = |name: String| {
        let path = folder.path().join(name);
        std::fs::create_dir(&path).expect("made");
        path
    };
    let left = of(format!("{PREFIX}{old}-0-ab"));
    let others = [
        of(format!("{PREFIX}{}-0-ab", std::process::id())),
        of(format!("{PREFIX}x-0-ab")),
        of(format!("{PREFIX}0-0-ab")),
        of("other".to_owned()),
    ];
    remove_left(folder.path());
    assert!(!left.exists());
    assert!(others.iter().all(|path| path.exists()));
}

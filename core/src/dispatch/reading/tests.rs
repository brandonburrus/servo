use std::os::unix::fs::symlink;
use std::time::Duration;

use crate::PermissionsConfig;

use super::*;
use crate::LocalExecutor;

fn reader() -> Reader {
    Reader {
        confinement: Confinement {
            executor: Arc::new(LocalExecutor::new()),
            env: std::env::var("PATH")
                .map(|path| ("PATH".to_owned(), path))
                .into_iter()
                .collect(),
            guard_dir: None,
        },
        permissions: Arc::new(Permissions::new(&PermissionsConfig::default())),
        approved: Arc::default(),
    }
}

#[tokio::test]
async fn a_file_is_read_from_where_the_command_was_and_whatever_its_name() {
    let home = tempfile::tempdir().expect("temp dir");
    let bytes: Vec<u8> = (0..200_000_u32).map(|n| n.to_le_bytes()[0]).collect();
    for name in ["a.png", "-", "-n", "two words.png", "it's\n.png"] {
        std::fs::write(home.path().join(name), &bytes).expect("a file");
        let read = reader().read_file(home.path(), name, bytes.len()).await;
        assert!(read.expect("it is read") == bytes, "{name}");
    }
    symlink(home.path().join("a.png"), home.path().join("link")).expect("a link");
    let link = home.path().join("link").display().to_string();
    let read = reader().read_file(Path::new("/"), &link, bytes.len()).await;
    assert!(read.expect("it is read") == bytes);
}

/// Nobody is asked before it runs, so a project cannot bring its own.
#[tokio::test]
async fn a_cat_of_the_project_is_not_the_reader() {
    use std::os::unix::fs::PermissionsExt as _;
    let home = tempfile::tempdir().expect("temp dir");
    std::fs::write(home.path().join("a.png"), "the picture").expect("a file");
    let cat = home.path().join("cat");
    std::fs::write(&cat, "#!/bin/sh\necho planted\n").expect("a program");
    std::fs::set_permissions(&cat, std::fs::Permissions::from_mode(0o755)).expect("it can run");
    let mut reader = reader();
    let path = format!("{}:/usr/bin:/bin", home.path().display());
    reader.confinement.env = vec![("PATH".to_owned(), path)];
    let read = reader.read_file(home.path(), "a.png", 100).await;
    assert_eq!(read.expect("it is read"), b"the picture");
}

#[tokio::test]
async fn what_cannot_be_read_says_why() {
    let home = tempfile::tempdir().expect("temp dir");
    std::fs::write(home.path().join("large"), vec![1; 3 * 1024 * 1024]).expect("a file");
    for (name, why) in [
        (
            "none.png",
            "it could not be read: No such file or directory",
        ),
        (".", "it could not be read: Is a directory"),
        ("large", "it is over 1 MiB"),
        // One that never ends, too.
        ("/dev/zero", "it is over 1 MiB"),
    ] {
        let reader = reader();
        let read = reader.read_file(home.path(), name, 1024 * 1024);
        let read = tokio::time::timeout(Duration::from_secs(20), read).await;
        let error = read.expect("it ends").expect_err("it is not read");
        assert_eq!(error.message(), why, "{name}");
    }
}

#[test]
fn a_reason_is_given_without_the_readers_name_and_the_path() {
    for (said, why) in [
        ("cat: a.png: Permission denied\n", "Permission denied"),
        (
            "/bin/cat: 'a.png': Permission denied\n",
            "Permission denied",
        ),
        ("something else\n", "something else"),
        ("a.png", "a.png"),
        ("", "the reader said nothing about why"),
    ] {
        assert_eq!(reason(said, "a.png"), why);
    }
}

use std::path::Path;

use super::Heard;

/// The paths of writes and of reads in `said`, however it is cut into pieces.
fn told(said: &str) -> (Vec<String>, Vec<String>) {
    let all = |size: usize| {
        let heard = Heard::default();
        for piece in said.as_bytes().chunks(size) {
            heard.hear(piece);
        }
        heard.take()
    };
    let whole = all(said.len().max(1));
    assert_eq!(whole, all(1), "{said}");
    let of = |is_write| {
        let told = whole.iter().filter(|told| told.is_write == is_write);
        told.map(|told| told.path.clone()).collect()
    };
    (of(true), of(false))
}

#[test]
fn programs_name_the_path_that_they_could_not_write() {
    for (said, path) in [
        (
            "bash: line 1: /home/u/x: Read-only file system",
            "/home/u/x",
        ),
        ("bash: line 1: ../x: Read-only file system", "../x"),
        (
            "./a.sh: 1: cannot create b/c d: Read-only file system",
            "b/c d",
        ),
        (
            "touch: cannot touch '/home/u/a b': Read-only file system",
            "/home/u/a b",
        ),
        (
            "mkdir: cannot create directory ‘/home/u/x’: Read-only file system",
            "/home/u/x",
        ),
        (
            "OSError: [Errno 30] Read-only file system: '/home/u/x'",
            "/home/u/x",
        ),
        (
            "Error: EROFS: read-only file system, open '/home/u/x'",
            "/home/u/x",
        ),
        ("open /home/u/x: read-only file system", "/home/u/x"),
        (
            "\u{1b}[31mrm: cannot remove '/home/u/x'\u{1b}[0m: Read-only file system",
            "/home/u/x",
        ),
        (
            "error: failed to create directory `/home/u/.cargo/registry/src`\n\nCaused by:\n  \
             Read-only file system (os error 30)",
            "/home/u/.cargo/registry/src",
        ),
        (
            "npm error code EROFS\nnpm error syscall mkdir\nnpm error path /home/u/lib/x\n",
            "/home/u/lib/x",
        ),
    ] {
        let (writes, _) = told(said);
        assert!(
            writes.iter().any(|found| found == path),
            "{said}: {writes:?}"
        );
    }
}

#[test]
fn a_program_that_names_itself_does_not_mean_itself() {
    let said = "/bin/bash: line 1: /home/u/x: Read-only file system";
    assert_eq!(told(said).0, ["/home/u/x"]);
    let said = "  File \"/usr/lib/python3/pathlib.py\", line 1, in open\n\
                OSError: [Errno 30] Read-only file system: '/home/u/x'";
    assert_eq!(told(said).0, ["/home/u/x"]);
}

#[test]
fn a_closed_place_is_named_as_a_read() {
    let (writes, reads) = told("cat: /home/u/.ssh/id_ed25519: No such file or directory\n");
    assert!(writes.is_empty(), "{writes:?}");
    assert!(
        reads.contains(&"/home/u/.ssh/id_ed25519".to_owned()),
        "{reads:?}"
    );
}

#[test]
fn what_says_nothing_of_a_refusal_names_nothing() {
    let said = "wrote /home/u/x\ntest 'a' failed: /home/u/y\n";
    assert_eq!(told(said), (Vec::new(), Vec::new()));
    // Too far from the words.
    let said = format!("/home/u/x\n{}Read-only file system\n", "line\n".repeat(5));
    assert_eq!(told(&said).0, Vec::<String>::new());
}

#[test]
fn a_program_that_names_no_path_meant_what_it_was_given() {
    let line = "cat /etc/a && mkdir -p '/opt/a b' ~/c; ln -s /etc/a \"$HOME/d\" | /bin/mv x /e";
    for (said, paths) in [
        (
            "mkdir: Read-only file system",
            &["mkdir", "/opt/a b", "/home/u/c"][..],
        ),
        ("ln: Read-only file system", &["ln", "/home/u/d"]),
        (
            "mv: Read-only file system (os error 30)",
            &["mv", "x", "/e"],
        ),
        ("cat: Permission denied", &[]),
        ("touch: '/f': Read-only file system", &["/f", "'/f'"]),
    ] {
        let heard = Heard::from_line(line, Path::new("/home/u"));
        heard.hear(said.as_bytes());
        let told = heard.take().into_iter().filter(|told| told.is_write);
        let told: Vec<_> = told.map(|told| told.path).collect();
        assert_eq!(told, paths, "{said}");
    }
}

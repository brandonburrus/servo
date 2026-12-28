use std::fs;
use std::os::unix::fs::symlink;

use tempfile::TempDir;

use super::super::testing::write;
use super::*;

fn folders() -> (TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let (from, to) = (dir.path().join("from"), dir.path().join("private/to"));
    fs::create_dir(&from).unwrap();
    (dir, from, to)
}

#[test]
fn a_folder_is_copied_without_its_repository() {
    let (_dir, from, to) = folders();
    write(
        &from,
        &[
            ("a.txt", "a"),
            ("bin/run*", "#!"),
            (".git/config", "x"),
            (".hidden", "h"),
        ],
    );
    symlink("a.txt", from.join("link")).unwrap();
    symlink("..", from.join("bin/up")).unwrap();
    assert_eq!(copy_folder(&from, &to).unwrap(), Findings::default());

    assert_eq!(fs::read_to_string(to.join("link")).unwrap(), "a");
    assert_eq!(fs::read_to_string(to.join(".hidden")).unwrap(), "h");
    assert!(!to.join(".git").exists());
    let mode = |path: &str| fs::metadata(to.join(path)).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        (mode("a.txt"), mode("bin/run"), mode("bin")),
        (0o600, 0o700, 0o700)
    );
}

#[test]
fn a_link_that_leads_out_is_refused() {
    for target in [
        "../secret",
        "/etc/passwd",
        "nothing",
        "loop",
        "sub/../../secret",
    ] {
        let (dir, from, to) = folders();
        fs::write(dir.path().join("secret"), "s").unwrap();
        fs::write(dir.path().join("private-secret"), "s").unwrap();
        fs::create_dir(from.join("sub")).unwrap();
        symlink(target, from.join("loop")).unwrap();
        let error = copy_folder(&from, &to).unwrap_err();
        assert!(error.problem().contains("not in the package"), "{error}");
    }
}

#[test]
fn a_file_is_never_written_through_a_link() {
    let (dir, _, to) = folders();
    let outside = dir.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let mut writer = Writer::new(&to).unwrap();
    writer.link("sub", outside.to_str().unwrap()).unwrap();
    // The folder is written first, so the link has no place left.
    writer.file("sub/x", false, &mut &b"x"[..], None).unwrap();
    assert!(writer.finish().is_err());
    assert!(!outside.join("x").exists());
}

#[test]
fn a_pipe_is_refused_and_not_waited_for() {
    let (_dir, from, to) = folders();
    nix::unistd::mkfifo(&from.join("pipe"), nix::sys::stat::Mode::S_IRWXU).unwrap();
    let error = copy_folder(&from, &to).unwrap_err();
    assert!(error.problem().contains("a pipe"), "{error}");
}

#[test]
fn names_that_meet_on_another_file_system_are_refused() {
    let (dir, ..) = folders();
    for (at, (one, other)) in [
        ("A.md", "a.md"),
        ("Skills/x", "skills/y"),
        ("caf\u{e9}", "cafe\u{301}"),
        ("STRASSE", "stra\u{df}e"),
        ("\u{212a}", "k"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut writer = Writer::new(&dir.path().join(format!("w{at}"))).unwrap();
        writer.file(one, false, &mut &b""[..], None).unwrap();
        let error = writer.file(other, false, &mut &b""[..], None).unwrap_err();
        assert!(
            error.problem().contains("one name"),
            "{one} {other}: {error}"
        );
    }
}

#[test]
fn names_that_mean_something_else_are_refused() {
    let (_dir, _, to) = folders();
    let mut writer = Writer::new(&to).unwrap();
    let long = "a".repeat(256);
    let deep = "a/".repeat(MAX_DEPTH) + "a";
    for path in [
        "",
        "..",
        "a/../b",
        "./a",
        "a//b",
        "/etc/x",
        ".git/hooks/x",
        "a/.GIT",
        "a\nb",
        "a\\b",
        "a\u{1b}[2J",
        &long,
        &deep,
    ] {
        assert!(
            writer.file(path, false, &mut &b""[..], None).is_err(),
            "{path:?}"
        );
        assert!(writer.link(path, "x").is_err(), "{path:?}");
    }
}

#[test]
fn a_file_that_ends_early_and_one_that_lfs_keeps_are_noticed() {
    let (_dir, _, to) = folders();
    let mut writer = Writer::new(&to).unwrap();
    assert!(
        writer
            .file("short", false, &mut &b"ab"[..], Some(3))
            .is_err()
    );
    let pointer = [LFS_POINTER, b"\noid sha256:0\n"].concat();
    writer
        .file("model.bin", false, &mut &pointer[..], None)
        .unwrap();
    assert_eq!(writer.finish().unwrap().lfs_files, ["model.bin"]);
}

#[test]
fn a_fingerprint_covers_everything_about_the_files() {
    let (dir, from, _) = folders();
    let files = [
        ("a", "1"),
        ("b*", "2"),
        ("d/node_modules/m.js", "m"),
        ("e/f", ""),
    ];
    let copy = |name: &str, change: &dyn Fn(&Path)| {
        let to = dir.path().join(name);
        write(&to, &files);
        symlink("a", to.join("l")).unwrap();
        change(&to);
        fingerprint(&to, None).unwrap()
    };
    write(&from, &files);
    let same = copy("same", &|_| {});
    assert_eq!(same, copy("again", &|_| {}));
    assert_eq!(same.brought, BTreeSet::from(["d/node_modules".to_owned()]));

    type Change<'a> = (&'a str, &'a dyn Fn(&Path));
    let changes: [Change<'_>; 7] = [
        ("content", &|to| fs::write(to.join("a"), "x").unwrap()),
        ("bit", &|to| {
            fs::set_permissions(to.join("a"), fs::Permissions::from_mode(0o755)).unwrap()
        }),
        ("added", &|to| fs::write(to.join("new"), "").unwrap()),
        ("removed", &|to| fs::remove_file(to.join("a")).unwrap()),
        ("moved", &|to| {
            fs::rename(to.join("a"), to.join("z")).unwrap()
        }),
        ("folder", &|to| fs::create_dir(to.join("empty")).unwrap()),
        ("link", &|to| {
            fs::remove_file(to.join("l")).unwrap();
            symlink("b", to.join("l")).unwrap();
        }),
    ];
    for (name, change) in changes {
        assert_ne!(same.sha256, copy(name, change).sha256, "{name}");
    }
}

#[test]
fn what_programs_leave_behind_is_not_counted() {
    let (_dir, from, _) = folders();
    write(&from, &[("a", "1"), ("d/node_modules/m.js", "m")]);
    let before = fingerprint(&from, None).unwrap();
    write(&from, &[("node_modules/x", ""), ("d/__pycache__/y", "")]);
    assert_eq!(fingerprint(&from, Some(&before.brought)).unwrap(), before);
    write(&from, &[("d/node_modules/m.js", "changed")]);
    assert_ne!(fingerprint(&from, Some(&before.brought)).unwrap(), before);
}

#[test]
fn a_path_in_a_manifest_stays_in_the_package() {
    for (written, path) in [(".", ""), ("./", ""), ("./a/b/", "a/b"), ("./a/./b", "a/b")] {
        assert_eq!(path_within(written).as_deref(), Ok(path), "{written}");
    }
    for written in [
        "",
        "a",
        "/a",
        "../a",
        "./../a",
        "./a/../../b",
        "~/a",
        "./a\\b",
    ] {
        assert!(path_within(written).is_err(), "{written}");
    }
}

#[test]
fn only_a_text_of_a_normal_size_is_read() {
    let (_dir, from, _) = folders();
    write(
        &from,
        &[("ok", "text"), ("big", &"a".repeat(1024 * 1024 + 1))],
    );
    fs::write(from.join("bytes"), [0xff, 0xfe]).unwrap();
    assert_eq!(read_text(&from, "ok").unwrap().as_deref(), Some("text"));
    assert_eq!(read_text(&from, "missing").unwrap(), None);
    assert!(read_text(&from, "big").unwrap_err().contains("larger"));
    assert!(read_text(&from, "bytes").unwrap_err().contains("UTF-8"));
    assert!(read_text(&from, ".").unwrap_err().contains("not a file"));
}

#[test]
fn a_folder_that_is_none_is_refused() {
    let (dir, from, to) = folders();
    write(&from, &[("a", "")]);
    assert!(copy_folder(&dir.path().join("missing"), &to).is_err());
    assert!(copy_folder(&from.join("a"), &to).is_err());
}

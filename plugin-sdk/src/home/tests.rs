use std::path::Path;

use super::{said, shown_path, tilde};

#[test]
fn only_the_home_folder_becomes_a_tilde() {
    for (text, short) in [
        ("cd /home/me", "cd ~"),
        ("/home/me/a and \"/home/me/b\".", "~/a and \"~/b\"."),
        ("It is in /home/me.", "It is in ~."),
        (
            "/home/me.old /home/meg /home/me-2",
            "/home/me.old /home/meg /home/me-2",
        ),
        ("/mnt/home/me x/home/me", "/mnt/home/me x/home/me"),
    ] {
        assert_eq!(tilde(text, "/home/me/"), short);
    }
    assert_eq!(tilde("/a", "/"), "/a");
}

#[test]
fn a_path_a_shell_would_not_expand_stays_whole_in_what_is_said() {
    for (text, short) in [
        (
            "could not read /home/me/a: gone",
            "could not read ~/a: gone",
        ),
        (
            "run `git worktree unlock /home/me/a`",
            "run `git worktree unlock ~/a`",
        ),
        ("cd '/home/me/my folder'", "cd '/home/me/my folder'"),
        ("cd \"/home/me/my folder\"", "cd \"/home/me/my folder\""),
        (
            "--cwd=/home/me/a host:/home/me/a",
            "--cwd=/home/me/a host:/home/me/a",
        ),
    ] {
        assert_eq!(said(text, "/home/me"), short);
    }
}

#[test]
fn a_path_is_shown_from_the_home_folder_it_is_in() {
    let home = Some(Path::new("/home/me"));
    assert_eq!(shown_path(Path::new("/home/me"), home), "~");
    assert_eq!(shown_path(Path::new("/home/me/a/b"), home), "~/a/b");
    assert_eq!(shown_path(Path::new("/home/meg/a"), home), "/home/meg/a");
    assert_eq!(shown_path(Path::new("/home/me/a"), None), "/home/me/a");
    assert_eq!(shown_path(Path::new("/srv"), Some(Path::new("/"))), "/srv");
}

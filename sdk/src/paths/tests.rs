use std::path::{Path, PathBuf};

use super::*;

/// A folder of the test's own with links in it, given as `(name, target)`.
fn linked(links: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let tree = tempfile::tempdir().expect("temp dir");
    let root = std::fs::canonicalize(tree.path()).expect("canonical");
    std::fs::create_dir_all(root.join("real/inner")).expect("dir");
    for (name, target) in links {
        std::os::unix::fs::symlink(
            target.replace("<root>", root.to_str().expect("utf-8")),
            root.join(name),
        )
        .expect("link");
    }
    (tree, root)
}

#[test]
fn every_link_on_the_way_is_named_where_it_is() {
    for (links, path, leads_to, on_the_way) in [
        // None, also where nothing exists yet.
        (vec![], "real/inner/key", "real/inner/key", vec![]),
        (vec![], "missing/key", "missing/key", vec![]),
        // At the end, in the middle, and one after another.
        (vec![("a", "real")], "a", "real", vec!["a"]),
        (vec![("a", "./real")], "a/inner", "real/inner", vec!["a"]),
        (
            vec![
                ("a", "<root>/b"),
                ("b", "real"),
                ("real/c", "../real/inner"),
            ],
            "a/c/key",
            "real/inner/key",
            vec!["a", "b", "real/c"],
        ),
        // Leading to nothing yet.
        (vec![("a", "later/on")], "a/key", "later/on/key", vec!["a"]),
    ] {
        let (_tree, root) = linked(&links);
        let on_the_way: Vec<PathBuf> = on_the_way.iter().map(|link| root.join(link)).collect();
        assert_eq!(
            follow_links(&root.join(path)),
            (root.join(leads_to), on_the_way),
            "{links:?} {path}"
        );
    }
}

#[test]
fn links_that_lead_to_each_other_are_followed_only_so_far() {
    let (_tree, root) = linked(&[("a", "b"), ("b", "a")]);

    let (_, links) = follow_links(&root.join("a"));

    assert_eq!(links.len(), 32);
    assert!(links.contains(&root.join("a")) && links.contains(&root.join("b")));
}

#[test]
fn a_path_through_a_link_that_leads_nowhere_yet_is_the_path_it_will_have() {
    let (_tree, root) = linked(&[(".env", "store/env"), ("b", "a"), ("a", "b")]);

    assert_eq!(resolve_links(&root.join(".env")), root.join("store/env"));
    assert_eq!(resolve_links(&root.join("real")), root.join("real"));
    // Nothing is ever there, so it stays what it was called.
    assert_eq!(resolve_links(&root.join("a/key")), root.join("a/key"));
}

#[test]
fn a_lock_file_is_beside_what_it_is_for_and_keeps_its_whole_name() {
    for (path, lock) in [
        ("/home/.servo/config.json", "/home/.servo/config.json.lock"),
        ("dotfiles/servo", "dotfiles/servo.lock"),
        ("config.json", "config.json.lock"),
    ] {
        assert_eq!(lock_beside(Path::new(path)), Path::new(lock));
    }
}

/// It can say what Servo starts outside the sandbox, so it is refused like the user's own.
#[test]
fn the_config_that_tools_share_is_never_attached() {
    let home = Path::new("/home/me");
    let denied = attachment_read_denied(Some(home), Some(Path::new("/state")), None, &[]);
    assert!(denied.contains(&home.join(".agents/servo.json")));
    let nowhere = attachment_read_denied(None, None, None, &[]);
    assert!(nowhere.is_empty(), "{nowhere:?}");
}

#[test]
fn a_program_that_was_replaced_is_found_where_the_next_one_is() {
    let program = std::path::PathBuf::from("/usr/local/bin/servo");
    let replaced = std::path::PathBuf::from("/usr/local/bin/servo (deleted)");
    assert_eq!(super::without_mark(replaced), program);
    assert_eq!(super::without_mark(program.clone()), program);
}

use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;

#[cfg(unix)]
use super::{MAX_LINKS, followed};
use super::{normalized, project_config_files, project_roots};

include!("../../../../testing/project-walk/cases.rs");

#[test]
fn the_project_file_walk_matches_the_cases_shared_with_core() {
    for case in WALK_CASES {
        let tree = tempfile::tempdir().expect("temp dir");
        let (cwd, applies) = lay_out(tree.path(), case);

        // Nearest first here, and the order of deny rules does not matter.
        let mut denied = project_config_files(&cwd);
        denied.reverse();

        assert_eq!(denied, applies, "{}", case.name);
    }
}

fn write(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
    std::fs::write(path, contents).expect("write");
}

#[test]
fn a_projects_roots_are_its_checkout_and_what_it_shares_with_the_others() {
    let tree = tempfile::tempdir().expect("temp dir");
    let root = normalized(tree.path());
    write(&root, "plain/sub/file", "");
    write(&root, "main/.git/HEAD", "");
    write(&root, "main/sub/file", "");
    write(&root, "wt/.git", "gitdir: ../main/.git/worktrees/wt\n");
    write(&root, "main/.git/worktrees/wt/commondir", "../..\n");
    write(&root, "main/inside/.git", "gitdir: ../.git/worktrees/in\n");
    write(&root, "main/.git/worktrees/in/commondir", "../..\n");
    write(&root, "main/dep/.git", "gitdir: ../.git/modules/dep\n");
    write(&root, "main/.git/modules/dep/HEAD", "");
    write(&root, "bare.git/worktrees/b/commondir", "../..\n");
    write(&root, "b/.git", "gitdir: ../bare.git/worktrees/b\n");
    write(&root, "broken/.git", "not a pointer\n");

    for (workspace, expected) in [
        ("plain/sub", vec!["plain/sub"]),
        ("main", vec!["main"]),
        ("main/sub", vec!["main"]),
        ("wt", vec!["wt", "main"]),
        ("main/inside", vec!["main/inside", "main"]),
        ("main/dep", vec!["main/dep", "main/.git/modules/dep"]),
        ("b", vec!["b", "bare.git"]),
        ("broken", vec!["broken"]),
        ("missing", vec!["missing"]),
    ] {
        let expected: Vec<_> = expected.iter().map(|path| root.join(path)).collect();
        assert_eq!(
            project_roots(&root.join(workspace)),
            expected,
            "{workspace}"
        );
    }
}

/// A folder of the test's own with links in it, given as `(name, target)`.
#[cfg(unix)]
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

#[cfg(unix)]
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
            followed(&root.join(path)),
            (root.join(leads_to), on_the_way),
            "{links:?} {path}"
        );
    }
}

#[cfg(unix)]
#[test]
fn links_that_lead_to_each_other_are_followed_only_so_far() {
    let (_tree, root) = linked(&[("a", "b"), ("b", "a")]);

    let (_, links) = followed(&root.join("a"));

    assert_eq!(links.len(), MAX_LINKS);
    assert!(links.contains(&root.join("a")) && links.contains(&root.join("b")));
}

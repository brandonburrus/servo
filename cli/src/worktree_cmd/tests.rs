use std::path::PathBuf;

use super::*;

fn entry(path: &str, main: bool) -> git::Entry {
    git::Entry {
        path: PathBuf::from(path),
        branch: None,
        head: None,
        main,
        bare: false,
        locked: None,
    }
}

fn entries() -> Vec<git::Entry> {
    vec![
        entry("/nowhere/repo", true),
        entry("/nowhere/trees/agents/quiet-otter", false),
        entry("/nowhere/elsewhere/quiet-otter", false),
        entry("/nowhere/elsewhere/twin", false),
        entry("/nowhere/other/twin", false),
    ]
}

fn under_trees(entry: &git::Entry) -> bool {
    entry.path.starts_with("/nowhere/trees")
}

fn picked(asked: &str) -> Result<PathBuf, String> {
    chosen(&entries(), Path::new("/nowhere"), asked, under_trees)
        .map(|entry| entry.path.clone())
        .map_err(|fail| fail.message())
}

#[test]
fn a_worktree_is_named_by_its_path_or_the_end_of_it() {
    let drawn = Ok(PathBuf::from("/nowhere/trees/agents/quiet-otter"));
    assert_eq!(picked("agents/quiet-otter"), drawn);
    assert_eq!(picked("/nowhere/trees/agents/quiet-otter"), drawn);
    // Servo's own wins over another checkout with the same folder name.
    assert_eq!(picked("quiet-otter"), drawn);
    assert_eq!(picked("repo"), Ok(PathBuf::from("/nowhere/repo")));
}

#[test]
fn a_name_that_fits_none_or_several_is_refused() {
    let none = picked("otter").expect_err("half a folder name is no name");
    assert!(none.contains("no worktree named otter"), "{none}");
    let several = picked("twin").expect_err("two fit");
    assert!(several.contains("more than one"), "{several}");
    assert!(several.contains("/nowhere/other/twin"), "{several}");
}

use std::path::Path;

use servo_agent_sdk::PROJECT_FILES;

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
        let count = denied.len();
        // The other files of a project stand beside the one core walks for.
        denied.retain(|path| path.ends_with(servo_agent_sdk::PROJECT_FILE));

        assert_eq!(count, denied.len() * PROJECT_FILES.len(), "each has all");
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

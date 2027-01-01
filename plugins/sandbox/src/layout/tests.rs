use std::path::Path;

use servo_agent_plugin_sdk::{
    ExecutorContext, PROJECT_FILES, default_read_deny, resolve_read_deny,
};

use super::{Layout, normalized, project_config_files, project_roots};
use crate::ahead::Followed;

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
        denied.retain(|path| path.ends_with(servo_agent_plugin_sdk::PROJECT_FILE));

        assert_eq!(count, denied.len() * PROJECT_FILES.len(), "each has all");
        assert_eq!(denied, applies, "{}", case.name);
    }
}

fn write(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
    std::fs::write(path, contents).expect("write");
}

/// The home is made to lead elsewhere after its paths were followed, so one that the layout
/// followed itself would name the new place.
#[test]
fn a_layout_takes_every_path_of_the_home_from_what_was_followed_ahead() {
    let tree = tempfile::tempdir().expect("temp dir");
    let root = normalized(tree.path());
    for place in ["before", "after"] {
        write(&root, &format!("{place}/.servo/config.json"), "{}");
        write(&root, &format!("{place}/kept/config.jsonc"), "{}");
        write(&root, &format!("{place}/.ssh/config"), "");
    }
    write(&root, "work/file", "");
    let home = root.join("home");
    let lead_to = |place: &str| {
        let _ = std::fs::remove_file(&home);
        std::os::unix::fs::symlink(root.join(place), &home).expect("a link");
    };
    let (servo_home, config) = (home.join(".servo"), home.join("kept/config.jsonc"));
    let context = ExecutorContext::new(
        root.join("work"),
        Some(home.clone()),
        Some(servo_home.clone()),
        Some(config.clone()),
        root.join("tmp"),
    )
    .with_read_deny(resolve_read_deny(Some(&home), &default_read_deny()));
    let of_the_home = |layout: Layout| {
        let Layout {
            protected,
            readable,
            readable_locks,
            ssh,
            read_deny,
            locks,
            ..
        } = layout;
        format!("{protected:?} {readable:?} {readable_locks:?} {ssh:?} {read_deny:?} {locks:?}")
    };

    lead_to("before");
    let ahead = Followed::of(Some(&home), Some(&servo_home), Some(config));
    let own = of_the_home(Layout::after(&context, &Followed::default()));
    let all = format!("{:?}", Layout::after(&context, &Followed::default()));
    assert_eq!(format!("{:?}", Layout::after(&context, &ahead)), all);
    lead_to("after");

    assert_eq!(of_the_home(Layout::after(&context, &ahead)), own);
    assert_ne!(
        of_the_home(Layout::after(&context, &Followed::default())),
        own
    );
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

#[test]
fn what_the_permission_check_counts_as_closed_is_closed() {
    let patterns = super::git_write_patterns(Path::new("/work"));
    let patterns = regex::RegexSet::new(patterns).expect("patterns");
    let folders = [
        "",
        ".git",
        ".git/sub",
        "a/.git",
        "a/x.git",
        "a/x.git/sub",
        ".git/modules",
        ".git/modules/a/b",
        ".git/worktrees",
        ".git/worktrees/one",
        ".git/worktrees/one/sub",
    ];
    let mut closed = 0;
    for folder in folders {
        for name in servo_agent_plugin_sdk::GIT_STEERS
            .into_iter()
            .chain(["HEAD"])
        {
            for path in [
                Path::new(folder).join(name),
                Path::new(folder).join(name).join("a"),
            ] {
                if servo_agent_plugin_sdk::steers_git(&path) {
                    closed += 1;
                    let path = Path::new("/work").join(path);
                    assert!(patterns.is_match(path.to_str().expect("text")), "{path:?}");
                }
            }
        }
    }
    assert_eq!(closed, 6 * 4 * 2);
}

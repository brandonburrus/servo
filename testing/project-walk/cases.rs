// The cases core's `project_files` and the sandbox plugin's copy of its walk are
// both held to. The plugin cannot depend on core, so this file is what keeps the
// two from drifting: a rule changed on one side fails here until the other
// follows. Both crates' tests `include!` it.

struct WalkCase {
    name: &'static str,
    /// The `.git` entries: a path ending in `HEAD` makes a repository, a bare
    /// `.git` is the file a linked worktree has.
    git: &'static [&'static str],
    /// The session's working directory.
    cwd: &'static str,
    /// The directories a project file is read from, root first.
    reads: &'static [&'static str],
}

const WALK_CASES: &[WalkCase] = &[
    WalkCase {
        name: "from the repository root down to a nested directory",
        git: &["repo/.git/HEAD"],
        cwd: "repo/a/b",
        reads: &["repo", "repo/a", "repo/a/b"],
    },
    WalkCase {
        name: "a session at the repository root",
        git: &["repo/.git/HEAD"],
        cwd: "repo",
        reads: &["repo"],
    },
    WalkCase {
        name: "a linked worktree, whose `.git` is a file",
        git: &["repo/.git"],
        cwd: "repo/a",
        reads: &["repo", "repo/a"],
    },
    WalkCase {
        name: "the nearest of two nested repositories",
        git: &["repo/.git/HEAD", "repo/a/inner/.git/HEAD"],
        cwd: "repo/a/inner/c",
        reads: &["repo/a/inner", "repo/a/inner/c"],
    },
    WalkCase {
        name: "no repository, so the working directory alone",
        git: &[],
        cwd: "repo/a",
        reads: &["repo/a"],
    },
];

/// Build `case` under `tree`, with a project file in every directory down to the
/// working directory so that one read from too high shows. Returns the working
/// directory and the project files that apply to it, root first.
fn lay_out(
    tree: &std::path::Path,
    case: &WalkCase,
) -> (std::path::PathBuf, Vec<std::path::PathBuf>) {
    let cwd = tree.join(case.cwd);
    std::fs::create_dir_all(&cwd).expect("working directory");
    for entry in case.git {
        let path = tree.join(entry);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("git parent");
        std::fs::write(path, "").expect("git entry");
    }
    for dir in cwd.ancestors().take_while(|dir| dir.starts_with(tree)) {
        std::fs::write(dir.join(".servo.json"), "{}").expect("project file");
    }
    let applies = case
        .reads
        .iter()
        .map(|dir| tree.join(dir).join(".servo.json"))
        .collect();
    (cwd, applies)
}

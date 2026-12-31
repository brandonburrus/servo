use super::*;

#[test]
fn git_directories_and_project_files_are_found_below_a_workspace() {
    let dir = tempfile::tempdir().expect("folder");
    let root = dir.path();
    for file in [
        ".git/HEAD",
        ".servo.json",
        "a/b/.git",
        "a/.mcp.json",
        "a/x.servo.json",
        "bare.git/HEAD",
        "c/.zed/settings.json",
        "c/settings.json",
        "d/.cursor/mcp.json",
        "d/.cursor/rules/mcp.json",
        "node_modules/x/.servo.json",
    ] {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        std::fs::write(path, "").expect("file");
    }
    let mut below = Below::of(root);
    below.git.sort();
    below.project_files.sort();
    let at =
        |names: &[&str]| -> Vec<PathBuf> { names.iter().map(|name| root.join(name)).collect() };
    assert_eq!(below.git, at(&[".git", "a/b/.git", "bare.git"]));
    let files = [
        ".servo.json",
        "a/.mcp.json",
        "c/.zed/settings.json",
        "d/.cursor/mcp.json",
    ];
    assert_eq!(below.project_files, at(&files));
}

use std::os::unix::fs::symlink;
use std::path::PathBuf;

use super::*;

struct Tree {
    dir: tempfile::TempDir,
    root: PathBuf,
}

impl Tree {
    fn new(files: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap().join("project");
        fs::create_dir(&root).unwrap();
        let tree = Self { dir, root };
        for path in files {
            tree.write(path, "text");
        }
        tree
    }

    fn in_git(files: &[&str], ignored: &str) -> Self {
        let tree = Self::new(files);
        tree.write(".gitignore", ignored);
        tree.git(&["init", "-q"]);
        tree
    }

    fn write(&self, path: &str, text: &str) {
        let file = self.root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    fn link(&self, to: &str, path: &str) {
        let link = self.root.join(path);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(to, link).unwrap();
    }

    fn git(&self, args: &[&str]) {
        let mut git = std::process::Command::new("git");
        let done = git.args(args).current_dir(&self.root).output().unwrap();
        assert!(done.status.success(), "{done:?}");
    }

    /// Which of `paths` may be shown, by the names they have.
    fn own(&self, paths: &[&str]) -> Vec<String> {
        let paths = paths.iter().map(|path| self.root.join(path)).collect();
        self.names(Gate::new(&self.root, None).own(paths))
    }

    fn nested(&self, paths: &[&str]) -> Vec<String> {
        let paths = paths.iter().map(|path| self.root.join(path)).collect();
        self.names(Gate::new(&self.root, None).nested(paths))
    }

    fn names(&self, targets: Vec<Target>) -> Vec<String> {
        let name = |path: &Path| path.strip_prefix(&self.root).unwrap().display().to_string();
        targets.iter().map(|target| name(&target.path)).collect()
    }
}

#[test]
fn a_file_loads_by_its_name_and_a_link_to_where_an_import_could() {
    let tree = Tree::in_git(
        &[
            "AGENTS.md",
            "CLAUDE.local.md",
            "keys.txt",
            "docs/style.md",
            ".cursor/a.mdc",
        ],
        "CLAUDE.local.md\nkeys.txt\n",
    );
    tree.link("docs/style.md", "CONTEXT.md");
    tree.link("keys.txt", "GEMINI.md");
    tree.link(".git/config", "CLAUDE.md");
    tree.link("../outside.md", "OUT.md");
    tree.link(".cursor/a.mdc", ".claude/rules/a.md");
    fs::write(tree.dir.path().join("outside.md"), "x").unwrap();
    let all = [
        "AGENTS.md",
        "CLAUDE.local.md",
        "CONTEXT.md",
        "GEMINI.md",
        "CLAUDE.md",
        "OUT.md",
        "gone.md",
    ];
    assert_eq!(
        tree.own(&all),
        ["AGENTS.md", "CLAUDE.local.md", "CONTEXT.md"]
    );
    // A link to a link leads where the last one does.
    tree.link("CONTEXT.md", "TWO.md");
    tree.link("GEMINI.md", "THREE.md");
    assert_eq!(tree.own(&["TWO.md", "THREE.md"]), ["TWO.md"]);
}

#[test]
fn a_file_below_a_linked_folder_is_behind_a_link_too() {
    let tree = Tree::in_git(&["secret/AGENTS.md", "docs/AGENTS.md"], "secret/\n");
    tree.link("secret", "a");
    tree.link("docs", "b");
    let both = ["a/AGENTS.md", "b/AGENTS.md"];
    assert_eq!(tree.own(&both), ["b/AGENTS.md"]);
    assert_eq!(tree.nested(&both), ["b/AGENTS.md"]);
}

#[test]
fn a_closed_file_is_not_shown_by_any_name() {
    let tree = Tree::new(&["AGENTS.md", "keys.md"]);
    tree.link("keys.md", "CLAUDE.md");
    let closed = ClosedFiles::new(|path| path.ends_with("keys.md"));
    let gate = Gate::new(&tree.root, Some(&closed));
    let paths = ["AGENTS.md", "CLAUDE.md", "keys.md"];
    let paths: Vec<PathBuf> = paths.iter().map(|path| tree.root.join(path)).collect();
    assert_eq!(tree.names(gate.own(paths.clone())), ["AGENTS.md"]);
    assert_eq!(tree.names(gate.nested(paths)), ["AGENTS.md"]);
}

#[test]
fn outside_git_a_link_leads_to_no_hidden_file_but_the_markdown_of_a_tool() {
    let tree = Tree::new(&[".env", ".config/key", ".cursor/rules/a.mdc", ".github/b.md"]);
    tree.link(".env", "A.md");
    tree.link(".config/key", "B.md");
    tree.link(".cursor/rules/a.mdc", "C.md");
    tree.link("../../.github/b.md", ".claude/rules/b.md");
    let all = ["A.md", "B.md", "C.md", ".claude/rules/b.md"];
    assert_eq!(tree.own(&all), ["C.md", ".claude/rules/b.md"]);
}

#[test]
fn a_nested_file_is_the_projects_own() {
    let files = [
        "a/AGENTS.md",
        "a/CLAUDE.local.md",
        "node_modules/x/AGENTS.md",
        "env/x/AGENTS.md",
        "env/kept/AGENTS.md",
    ];
    let tree = Tree::in_git(&files, "CLAUDE.local.md\nenv/\n");
    tree.git(&["add", "-f", "env/kept/AGENTS.md"]);
    assert_eq!(
        tree.nested(&files),
        ["a/AGENTS.md", "a/CLAUDE.local.md", "env/kept/AGENTS.md"]
    );

    let tree = Tree::new(&files);
    let all = [files[0], files[1], files[3], files[4]];
    assert_eq!(tree.nested(&files), all, "nothing says what is ignored");
}

#[test]
fn below_an_ignored_root_nothing_more_is_left_out() {
    let tree = Tree::in_git(&["tmp/work/a/AGENTS.md"], "tmp/\n");
    let root = tree.root.join("tmp/work");
    let gate = Gate::new(&root, None);
    assert_eq!(gate.nested(vec![root.join("a/AGENTS.md")]).len(), 1);
}

#[test]
fn what_was_looked_at_is_what_is_opened() {
    let tree = Tree::new(&["sub/AGENTS.md", "other/AGENTS.md"]);
    let gate = Gate::new(&tree.root, None);
    let target = gate
        .own(vec![tree.root.join("sub/AGENTS.md")])
        .pop()
        .unwrap();
    assert!(gate.open(&target).is_some());
    fs::rename(tree.root.join("sub"), tree.root.join("old")).unwrap();
    tree.link("other", "sub");
    assert!(gate.open(&target).is_none());
}

#[test]
fn one_path_that_git_refuses_does_not_decide_for_the_others() {
    let tree = Tree::in_git(&["a.md", "b.md", "c.md", "d.md"], "b.md\n");
    let paths = ["a.md", "b.md", "../out.md", "c.md", "d.md"];
    let paths: Vec<PathBuf> = paths.iter().map(|path| tree.root.join(path)).collect();
    let answers = ask_git(&tree.root, paths.clone());
    let answers: Vec<Option<bool>> = paths.iter().map(|path| answers[path]).collect();
    let no = Some(false);
    assert_eq!(answers, [no, Some(true), None, no, no]);
}

use std::os::unix::fs::symlink;
use std::process::Command;

use tempfile::TempDir;

use super::*;

struct Tree {
    dir: TempDir,
    root: PathBuf,
    limits: Limits,
    closed: Option<ClosedFiles>,
}

impl Tree {
    fn new(files: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        fs::create_dir(&root).unwrap();
        let tree = Self {
            dir,
            root,
            limits: Limits::default(),
            closed: None,
        };
        for (path, text) in files {
            tree.write(path, text);
        }
        tree
    }

    fn in_git(files: &[(&str, &str)]) -> Self {
        let tree = Self::new(files);
        tree.git(&["init", "-q"]);
        tree
    }

    fn write(&self, path: &str, text: &str) {
        let file = self.root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    fn git(&self, args: &[&str]) {
        let mut git = Command::new("git");
        let done = git.args(args).current_dir(&self.root).output().unwrap();
        assert!(done.status.success(), "{done:?}");
    }

    fn read(&self, names: &[&str]) -> Vec<Shown> {
        let home = self.dir.path().join("home");
        let importer = Importer::new(&self.root, Some(&home), self.closed.as_ref(), self.limits);
        let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
        let mut seen = Seen::default();
        crate::files::root_files(&self.root, &names, &importer, self.limits, &mut seen)
    }

    fn labels(&self, names: &[&str]) -> Vec<String> {
        self.read(names)
            .into_iter()
            .map(|file| file.label)
            .collect()
    }

    /// Why `CLAUDE.md` did not get its imports, by the end of each note.
    fn reasons(&self) -> Vec<String> {
        let notes = self.read(&["CLAUDE.md"]).remove(0).notes.into_iter();
        let start = "[CLAUDE.md names @";
        let words = notes.map(|note| note.strip_prefix(start).unwrap().to_owned());
        words
            .map(|it| it.trim_end_matches(']').to_owned())
            .collect()
    }
}

#[test]
fn an_at_in_code_or_in_a_word_is_text() {
    let text = "See @docs/style.md for naming, or (@b.md).\n\
                Mail me@example.com or `@not.md`, ``@nor.md``.\n\n\
                ```\n@code.md\n```\n\n    @indented.md\n\n\
                - @c\\ d/e.md\n- \"@quoted.md\" @docs/style.md";
    assert_eq!(named(text), ["docs/style.md", "b.md).", "c d/e.md"]);
    assert!(named("no import").is_empty());
}

#[test]
fn an_import_follows_the_file_that_names_it_and_keeps_its_name_in_the_text() {
    let tree = Tree::new(&[
        (
            "CLAUDE.md",
            "See @docs/style.md. Ask @brandon, use @types/node.",
        ),
        ("docs/style.md", "Tabs. More in @more.md#naming"),
        ("docs/more.md", "Short names."),
        ("GEMINI.md", "Other."),
    ]);
    let files = tree.read(&["CLAUDE.md", "GEMINI.md"]);
    let labels: Vec<&str> = files.iter().map(|file| file.label.as_str()).collect();
    assert_eq!(
        labels,
        ["CLAUDE.md", "docs/style.md", "docs/more.md", "GEMINI.md"]
    );
    assert!(files[0].render().starts_with("See @docs/style.md."));
    assert!(files.iter().all(|file| file.notes.is_empty()), "{files:?}");
}

#[test]
fn a_file_is_shown_once_and_a_circle_ends() {
    let tree = Tree::new(&[
        ("AGENTS.md", "Rules. @CLAUDE.md"),
        ("CLAUDE.md", "@AGENTS.md @a.md @a.md @same.md"),
        ("a.md", "Back to @CLAUDE.md"),
        ("same.md", "Back to @CLAUDE.md"),
    ]);
    let names = ["AGENTS.md", "CLAUDE.md"];
    assert_eq!(tree.labels(&names), ["AGENTS.md", "CLAUDE.md", "a.md"]);
}

#[test]
fn imports_go_four_files_deep() {
    let tree = Tree::new(&[
        ("CLAUDE.md", "@1.md"),
        ("1.md", "@2.md"),
        ("2.md", "@3.md"),
        ("3.md", "@4.md"),
        ("4.md", "@5.md"),
        ("5.md", "Too deep."),
    ]);
    let files = tree.read(&["CLAUDE.md"]);
    assert_eq!(files.len(), 5);
    let note = "[4.md names @5.md, which is too many files deep, read it with cat]";
    assert_eq!(files[4].notes, [note]);
}

#[test]
fn only_the_files_of_claude_code_and_agents_md_import() {
    let tree = Tree::new(&[("GEMINI.md", "@a.md"), ("a.md", "A.")]);
    assert_eq!(tree.labels(&["GEMINI.md"]), ["GEMINI.md"]);
}

#[test]
fn what_leaves_the_project_or_is_not_there_is_named() {
    let tree = Tree::new(&[(
        "CLAUDE.md",
        "@../out.md @~/style.md @/etc/passwd @link.md @gone.md @src @src/gone @~other/x.md @nul.md",
    )]);
    fs::write(tree.dir.path().join("out.md"), "secret").unwrap();
    symlink("../out.md", tree.root.join("link.md")).unwrap();
    fs::create_dir(tree.root.join("src")).unwrap();
    fs::write(tree.root.join("nul.md"), [0, 1, 2]).unwrap();
    assert_eq!(
        tree.reasons(),
        [
            "../out.md, which is outside this project and was not read",
            "~/style.md, which is outside this project and was not read",
            "/etc/passwd, which is outside this project and was not read",
            "link.md, which is outside this project and was not read",
            "gone.md, which does not exist",
            "nul.md, which is not text and was not read",
        ]
    );
    assert_eq!(tree.read(&["CLAUDE.md"]).len(), 1);
}

#[test]
fn what_git_ignores_or_keeps_is_not_read_by_any_name() {
    let tree = Tree::in_git(&[
        (
            "CLAUDE.md",
            "@.env @env.md @linked/key.md @.git/config @.github/ok.md @bare/config",
        ),
        (".gitignore", ".env\nsecret/\nCLAUDE.local.md\n"),
        (".env", "KEY=1"),
        ("secret/key.md", "KEY=2"),
        (".github/ok.md", "Fine."),
        ("CLAUDE.local.md", "Mine."),
        ("bare/HEAD", "ref: refs/heads/main"),
        ("bare/config", "[remote]"),
    ]);
    fs::create_dir(tree.root.join("bare/objects")).unwrap();
    symlink(".env", tree.root.join("env.md")).unwrap();
    symlink("secret", tree.root.join("linked")).unwrap();
    assert_eq!(
        tree.reasons(),
        [
            ".env, which git ignores and was not read",
            "env.md, which git ignores and was not read",
            "linked/key.md, which git ignores and was not read",
            ".git/config, which belongs to git and was not read",
            "bare/config, which belongs to git and was not read",
        ]
    );
    let names = ["CLAUDE.md", "CLAUDE.local.md"];
    let all = ["CLAUDE.md", ".github/ok.md", "CLAUDE.local.md"];
    assert_eq!(tree.labels(&names), all);
}

#[test]
fn a_repository_that_git_cannot_read_gives_no_import() {
    let tree = Tree::new(&[
        ("CLAUDE.md", "@a.md"),
        ("a.md", "A."),
        (".git", "gitdir: gone"),
    ]);
    let reason = "a.md, which git could not check and was not read";
    assert_eq!(tree.reasons(), [reason]);
}

#[test]
fn outside_git_nothing_hidden_is_imported() {
    let tree = Tree::new(&[
        ("CLAUDE.md", "@.env @.config/a.md @b.md"),
        (".env", "KEY=1"),
        (".config/a.md", "A."),
        ("b.md", "B."),
    ]);
    let hidden = |name: &str| format!("{name}, which is hidden and was not read");
    assert_eq!(tree.reasons(), [hidden(".env"), hidden(".config/a.md")]);
    assert_eq!(tree.labels(&["CLAUDE.md"]), ["CLAUDE.md", "b.md"]);
}

#[test]
fn a_closed_file_is_not_read() {
    let mut tree = Tree::new(&[
        ("CLAUDE.md", "@keys.md @b.md"),
        ("keys.md", "K"),
        ("b.md", "B"),
    ]);
    tree.closed = Some(ClosedFiles::new(|path| path.ends_with("keys.md")));
    let reason = "keys.md, which the user closed to you and was not read";
    assert_eq!(tree.reasons(), [reason]);
}

#[test]
fn imports_have_the_limit_of_a_file_each_and_four_together() {
    let mut tree = Tree::new(&[("CLAUDE.md", "@1.md @2.md @3.md @4.md @5.md")]);
    tree.limits = Limits::new(10, 200);
    for name in 1..=5 {
        let line = format!("{name}{}\n", "x".repeat(35));
        tree.write(&format!("{name}.md"), &line.repeat(3));
    }
    let files = tree.read(&["CLAUDE.md"]);
    assert_eq!(files.len(), 5);
    assert!(files[1].render().contains("[truncated: shown 1 of 3 lines"));
    let note = "[CLAUDE.md names @5.md, which is over the limit for imports, read it with cat]";
    assert_eq!(files[0].notes, [note]);
}

#[test]
fn an_override_takes_the_place_of_agents_md_everywhere() {
    let tree = Tree::new(&[
        ("AGENTS.md", "Old."),
        ("AGENTS.override.md", "New."),
        ("CLAUDE.md", "@AGENTS.md @sub/AGENTS.md"),
        ("sub/AGENTS.md", "Sub old."),
        ("sub/AGENTS.override.md", "Sub new."),
    ]);
    let names = ["AGENTS.md", "CLAUDE.md"];
    let all = ["AGENTS.override.md", "CLAUDE.md", "sub/AGENTS.override.md"];
    assert_eq!(tree.labels(&names), all);

    let alone = Tree::new(&[("AGENTS.override.md", "New.")]);
    assert_eq!(alone.labels(&["AGENTS.md"]), ["AGENTS.override.md"]);
    let empty = Tree::new(&[("AGENTS.md", "Old."), ("AGENTS.override.md", "")]);
    assert_eq!(empty.labels(&["AGENTS.md"]), ["AGENTS.md"]);
}

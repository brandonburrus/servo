use super::*;
use std::fs;

/// A scratch workspace with a few real files, and the paths a command touched
/// there as workspace-relative strings.
struct Workspace {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        for file in [
            "README.md",
            "src/lib.rs",
            "src/main.rs",
            "src/deep/mod.rs",
            "crates/x/lib.rs",
            "crates/y/lib.rs",
            "my dir/a b.txt",
        ] {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }
        Self { _dir: dir, root }
    }

    fn touched(&self, command: &str) -> Vec<String> {
        self.touched_in(command, None)
    }

    fn touched_in(&self, command: &str, dir: Option<&str>) -> Vec<String> {
        touched(command, dir, &self.root, None)
            .iter()
            .map(|path| {
                path.strip_prefix(&self.root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    }
}

#[test]
fn plain_arguments_that_exist_are_paths_and_flags_are_not() {
    let ws = Workspace::new();
    assert_eq!(
        ws.touched("cat src/lib.rs README.md"),
        ["src/lib.rs", "README.md"]
    );
    assert!(ws.touched("ls -la").is_empty());
    assert!(ws.touched("cargo test -p core").is_empty());
    assert_eq!(ws.touched("./src/main.rs --flag"), ["src/main.rs"]);
}

#[test]
fn a_new_file_counts_only_when_its_parent_exists() {
    let ws = Workspace::new();
    assert_eq!(ws.touched("touch src/new.rs"), ["src/new.rs"]);
    assert_eq!(ws.touched("echo hi > src/out.txt"), ["src/out.txt"]);
    assert!(
        ws.touched("cat nowhere/at/all.rs").is_empty(),
        "no such parent"
    );
    assert!(ws.touched("echo 1.5 v2 example").is_empty());
}

#[test]
fn quotes_escapes_and_whitespace_in_names() {
    let ws = Workspace::new();
    assert_eq!(ws.touched("cat \"my dir/a b.txt\""), ["my dir/a b.txt"]);
    assert_eq!(ws.touched("cat my\\ dir/a\\ b.txt"), ["my dir/a b.txt"]);
    assert!(
        ws.touched("git commit -m \"fix src/new thing.rs\"")
            .is_empty()
    );
}

#[test]
fn redirections_equals_forms_and_descriptors() {
    let ws = Workspace::new();
    assert_eq!(ws.touched("echo hi>src/out.txt"), ["src/out.txt"]);
    assert_eq!(ws.touched("cargo run 2>src/err.log 1>&2"), ["src/err.log"]);
    assert_eq!(
        ws.touched("rustc --out-dir=src/deep src/main.rs"),
        ["src/deep", "src/main.rs"]
    );
    assert_eq!(ws.touched("cat < src/lib.rs"), ["src/lib.rs"]);
    assert_eq!(
        ws.touched("RUST_LOG=debug cargo run --manifest-path=crates/x/lib.rs"),
        ["crates/x/lib.rs"]
    );
}

#[test]
fn separators_pipes_and_background_jobs_split_commands() {
    let ws = Workspace::new();
    assert_eq!(
        ws.touched("cat README.md; cat src/lib.rs&&cat src/main.rs|wc -l||true &"),
        ["README.md", "src/lib.rs", "src/main.rs"]
    );
}

#[test]
fn cd_moves_what_the_following_words_mean() {
    let ws = Workspace::new();
    assert_eq!(
        ws.touched("cd crates/x && cat lib.rs"),
        ["crates/x", "crates/x/lib.rs"]
    );
    assert_eq!(
        ws.touched("cd src; cd deep; cat mod.rs"),
        ["src", "src/deep", "src/deep/mod.rs"]
    );
    assert_eq!(
        ws.touched("cd src && cd .. && cat README.md"),
        ["src", "README.md"]
    );
}

#[test]
fn a_subshell_keeps_its_cd_to_itself() {
    let ws = Workspace::new();
    assert_eq!(
        ws.touched("(cd crates/x && cat lib.rs) && cat README.md"),
        ["crates/x", "crates/x/lib.rs", "README.md"]
    );
}

#[test]
fn directory_flags_set_the_base_for_that_command() {
    let ws = Workspace::new();
    assert_eq!(
        ws.touched("git -C crates/y diff lib.rs"),
        ["crates/y", "crates/y/lib.rs"]
    );
    assert_eq!(
        ws.touched("make --directory=crates/x lib.rs"),
        ["crates/x", "crates/x/lib.rs"]
    );
    assert_eq!(
        ws.touched("tar -C crates/x -xf a.tar"),
        ["crates/x", "crates/x/a.tar"]
    );
    // The next command is back where it started.
    assert_eq!(
        ws.touched("git -C crates/y status && cat README.md"),
        ["crates/y", "README.md"]
    );
}

#[test]
fn the_calls_directory_is_where_the_command_starts() {
    let ws = Workspace::new();
    assert_eq!(
        ws.touched_in("cat lib.rs", Some("crates/x")),
        ["crates/x", "crates/x/lib.rs"]
    );
    assert_eq!(
        ws.touched_in("cat ../y/lib.rs", Some("crates/x")),
        ["crates/x", "crates/y/lib.rs"]
    );
    assert!(ws.touched_in("cat lib.rs", Some("../elsewhere")).is_empty());
}

#[test]
fn globs_expand_against_the_filesystem() {
    let ws = Workspace::new();
    let mut shallow = ws.touched("cat src/*.rs");
    shallow.sort();
    assert_eq!(shallow, ["src", "src/lib.rs", "src/main.rs"]);
    let deep = ws.touched("ls src/**/*.rs");
    assert!(deep.contains(&"src/deep/mod.rs".to_owned()), "{deep:?}");
    assert!(
        ws.touched("ls crates/*/lib.rs")
            .contains(&"crates/y/lib.rs".to_owned())
    );
    assert_eq!(ws.touched("ls nothing/*.rs"), Vec::<String>::new());
}

#[test]
fn quoting_part_of_a_word_does_not_stop_the_rest_expanding() {
    let ws = Workspace::new();
    let mut found = ws.touched("cat \"my dir\"/*.txt");
    found.sort();
    assert_eq!(found, ["my dir", "my dir/a b.txt"]);
    let mut found = ws.touched("cat src/\"*\".rs");
    found.sort();
    assert_eq!(
        found,
        Vec::<String>::new(),
        "a quoted star is a literal star"
    );
}

#[test]
fn the_starting_directory_is_touched_even_when_the_command_names_nothing() {
    let ws = Workspace::new();
    assert_eq!(ws.touched_in("ls -la", Some("crates/x")), ["crates/x"]);
    assert!(ws.touched_in("ls -la", None).is_empty());
}

#[test]
fn a_tilde_directory_means_the_home_the_shell_has() {
    let ws = Workspace::new();
    let relative = |command: &str, dir: Option<&str>, home: Option<PathBuf>| -> Vec<String> {
        touched_with_home(command, dir, &ws.root, home)
            .iter()
            .map(|path| {
                path.strip_prefix(&ws.root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    };
    let home = Some(ws.root.clone());
    assert_eq!(
        relative("ls", Some("~/crates/x"), home.clone()),
        ["crates/x"]
    );
    assert_eq!(
        relative("cat ~/src/lib.rs", None, home.clone()),
        ["src/lib.rs"]
    );
    let found: Vec<String> = touched("cat ~/src/lib.rs", None, &ws.root, Some(&ws.root))
        .iter()
        .map(|path| {
            path.strip_prefix(&ws.root)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(found, ["src/lib.rs"]);
    assert!(
        relative("cat ~/src/lib.rs", None, None).is_empty(),
        "no home, no guess"
    );
}

#[test]
fn a_quoted_pattern_is_not_expanded() {
    let ws = Workspace::new();
    assert_eq!(ws.touched("find src -name '*.rs'"), ["src"]);
    assert_eq!(ws.touched("grep -r \"fn *\" src"), ["src"]);
}

#[test]
fn heredoc_bodies_and_here_strings_are_text() {
    let ws = Workspace::new();
    assert_eq!(
        ws.touched("cat > src/new.rs <<'EOF'\nsee src/lib.rs and README.md\nEOF\ncat src/main.rs"),
        ["src/new.rs", "src/main.rs"]
    );
    assert_eq!(
        ws.touched("cat <<-END\n\tsrc/lib.rs\n\tEND\n"),
        Vec::<String>::new()
    );
    assert_eq!(ws.touched("grep x <<< src/lib.rs"), Vec::<String>::new());
}

#[test]
fn pwd_is_the_one_variable_that_is_known() {
    let ws = Workspace::new();
    assert_eq!(ws.touched("cat $PWD/src/lib.rs"), ["src/lib.rs"]);
    assert_eq!(ws.touched("cat ${PWD}/src/lib.rs"), ["src/lib.rs"]);
    assert!(
        ws.touched("cat $HOME/src/lib.rs $(pwd)/src/lib.rs ~/src/lib.rs")
            .is_empty()
    );
}

#[test]
fn urls_remotes_and_paths_outside_the_workspace_are_dropped() {
    let ws = Workspace::new();
    assert!(ws.touched("curl https://example.com/a.json").is_empty());
    assert!(
        ws.touched("git clone git@github.com:org/repo.git")
            .is_empty()
    );
    assert!(ws.touched("cat ../../etc/passwd /etc/hosts").is_empty());
}

#[test]
fn an_absolute_path_inside_the_workspace_counts_once() {
    let ws = Workspace::new();
    let abs = ws.root.join("src/lib.rs");
    assert_eq!(
        ws.touched(&format!("cat {} src/lib.rs ./src/lib.rs", abs.display())),
        ["src/lib.rs"]
    );
}

#[test]
fn a_workspace_reached_through_a_symlinked_root_still_matches() {
    let ws = Workspace::new();
    let holder = tempfile::tempdir().unwrap();
    let link = holder.path().join("ctx-link");
    std::os::unix::fs::symlink(&ws.root, &link).unwrap();
    let found = touched(
        &format!("cat {}/src/lib.rs", ws.root.display()),
        None,
        &link,
        None,
    );
    assert_eq!(found, [link.join("src/lib.rs")]);
}

#[test]
fn an_unbalanced_quote_still_yields_what_was_before_it() {
    let ws = Workspace::new();
    assert_eq!(ws.touched("cat src/lib.rs 'oops README.md"), ["src/lib.rs"]);
}

#[test]
fn everyday_commands_name_the_paths_a_person_would_point_at() {
    let ws = Workspace::new();
    assert!(
        ws.touched("cargo test -p servo-agent-core --lib prompt::tests -- --nocapture")
            .is_empty()
    );
    assert_eq!(ws.touched("grep -rn \"TODO\" src | head -20"), ["src"]);
    assert_eq!(ws.touched("git diff HEAD~1 -- src/lib.rs"), ["src/lib.rs"]);
    assert_eq!(ws.touched("sed -i '' 's/a/b/' src/lib.rs"), ["src/lib.rs"]);
    let mut looped = ws.touched("for f in src/*.rs; do wc -l $f; done");
    looped.sort();
    assert_eq!(looped, ["src", "src/lib.rs", "src/main.rs"]);
}

#[test]
fn comments_quotes_and_compound_keywords_keep_commands_apart() {
    let ws = Workspace::new();
    assert_eq!(
        ws.touched("echo hi # don't'\ncat src/lib.rs"),
        ["src/lib.rs"]
    );
    assert_eq!(ws.touched("cat src/lib.rs # it's fine\n"), ["src/lib.rs"]);
    assert_eq!(ws.touched("echo 'a # b' src/lib.rs"), ["src/lib.rs"]);
    assert_eq!(ws.touched("cat src/#not-a-comment"), ["src/#not-a-comment"]);
    assert_eq!(
        ws.touched("if true; then cd crates/x && cat lib.rs; fi"),
        ["crates/x", "crates/x/lib.rs"]
    );
    assert_eq!(
        ws.touched("for f in README.md; do cd src && cat lib.rs; done"),
        ["README.md", "src", "src/lib.rs"]
    );
    assert_eq!(
        ws.touched("{ cd src && cat lib.rs; }"),
        ["src", "src/lib.rs"]
    );
}

#[test]
fn unresolvable_cd_forgets_the_directory_and_popd_restores_it() {
    let ws = Workspace::new();
    let relative = |command: &str, home: Option<PathBuf>| -> Vec<String> {
        touched_with_home(command, None, &ws.root, home)
            .iter()
            .map(|path| {
                path.strip_prefix(&ws.root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    };
    assert!(relative("cd \"$VAR\" && cat lib.rs", None).is_empty());
    assert!(relative("cd && cat lib.rs", None).is_empty());
    assert!(relative("cd - && cat lib.rs", None).is_empty());
    assert_eq!(
        relative("cd && cat lib.rs", Some(ws.root.join("crates/x"))),
        ["crates/x", "crates/x/lib.rs"]
    );
    assert_eq!(
        ws.touched("pushd src && pushd deep && popd && cat lib.rs"),
        ["src", "src/deep", "src/lib.rs"]
    );
    assert_eq!(
        ws.touched("pushd crates/x && cat lib.rs && popd && cat crates/x/lib.rs"),
        ["crates/x", "crates/x/lib.rs"]
    );
}

#[test]
fn one_directory_walk_budget_covers_every_glob_in_the_command() {
    let ws = Workspace::new();
    let many = ws.root.join("many");
    fs::create_dir_all(&many).unwrap();
    for n in 0..(GLOB_WALK_LIMIT + 1) {
        fs::write(many.join(format!("{n:04}.txt")), "x").unwrap();
    }
    assert!(
        ws.touched("ls many/*.nope many/*.txt")
            .iter()
            .all(|path| path == "many"),
        "the second glob must not walk past the command's shared budget"
    );
}

#[test]
fn a_generated_list_is_bounded() {
    let ws = Workspace::new();
    let command = (0..200)
        .map(|n| format!("src/f{n}.txt"))
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(ws.touched(&command).len(), MAX_PATHS);
}

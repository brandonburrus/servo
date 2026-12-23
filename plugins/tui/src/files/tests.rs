use super::*;

fn index() -> Index {
    Index::new(
        [
            ("README.md", false),
            ("src", true),
            ("src/main.rs", false),
            ("src/tui", true),
            ("src/tui/main.rs", false),
            ("src/tui/menu.rs", false),
            ("docs/Main Guide.md", false),
            ("target/debug/main", false),
        ]
        .map(|(path, dir)| (path.to_owned(), dir)),
    )
}

fn paths(rows: Vec<&Entry>) -> Vec<&str> {
    rows.into_iter().map(|entry| entry.path.as_str()).collect()
}

/// With nothing typed, the top of the workspace comes first and the rest in
/// path order: what `@` alone is for is finding where to start.
#[test]
fn an_empty_query_offers_the_shallowest_paths_first() {
    let index = index();
    assert_eq!(
        paths(index.matching("")),
        vec![
            "README.md",
            "src/",
            "docs/Main Guide.md",
            "src/main.rs",
            "src/tui/",
            "src/tui/main.rs",
            "src/tui/menu.rs",
            "target/debug/main",
        ]
    );
}

/// A directory is a path too, and typed with its slash it offers what is in it.
#[test]
fn a_directory_is_walked_into_by_typing_its_slash() {
    let index = index();
    assert_eq!(
        paths(index.matching("src/")),
        vec![
            "src/main.rs",
            "src/tui/",
            "src/tui/main.rs",
            "src/tui/menu.rs"
        ],
        "its children, nearest first, and not itself"
    );
    assert_eq!(
        paths(index.matching("src/t")),
        vec!["src/tui/", "src/tui/main.rs", "src/tui/menu.rs"]
    );
}

/// A name begins the match before it is merely in the path, and case is not
/// something to get wrong.
#[test]
fn a_name_that_begins_with_the_query_comes_before_one_that_holds_it() {
    let index = index();
    assert_eq!(
        paths(index.matching("MAIN")),
        vec![
            "docs/Main Guide.md",
            "src/main.rs",
            "src/tui/main.rs",
            "target/debug/main",
        ]
    );
    assert_eq!(
        paths(index.matching("ui/m")),
        vec!["src/tui/main.rs", "src/tui/menu.rs"]
    );
    assert_eq!(paths(index.matching("zzz")), Vec::<&str>::new());
}

#[test]
fn a_path_spelled_in_full_leaves_nothing_to_choose() {
    let index = index();
    assert!(index.names_file("src/main.rs"));
    assert!(
        !index.names_file("src/"),
        "a directory is still walked into"
    );
    assert!(!index.names_file("src/mai"));
}

/// A path typed in another case is not a path on a filesystem that tells the two
/// apart: it is still offered, spelled as it is, so that taking the row mends it.
#[test]
fn a_path_in_the_wrong_case_is_offered_in_the_right_one() {
    let index = Index::new([("README.md".to_owned(), false)]);
    assert!(!index.names_file("readme.md"));
    assert_eq!(paths(index.matching("readme.md")), vec!["README.md"]);
    assert!(index.names_file("README.md"));
    assert!(
        index.matching("README.md").is_empty(),
        "spelled exactly, nothing is left to choose"
    );
    assert_eq!(
        paths(index.matching("readme.md")),
        vec!["README.md"],
        "a query kept from the exact spelling is not the answer for this one"
    );
}

/// A path a line could not carry back is not offered, and a directory is
/// always spelled with its slash.
#[test]
fn a_path_that_cannot_be_written_as_a_mention_is_left_out() {
    let index = Index::new(
        [
            ("odd\"name", false),
            ("two\nlines", false),
            ("angle<name", false),
            ("angle>name", false),
            ("dir", true),
            ("dir", true),
        ]
        .map(|(path, dir)| (path.to_owned(), dir)),
    );
    assert_eq!(paths(index.matching("")), vec!["dir/"]);
    assert!(Index::default().is_empty());
    assert!(index.matching("x").is_empty());
}

/// The answer to the same query is the same answer, from the second time on.
#[test]
fn the_last_query_is_answered_from_what_was_kept() {
    let index = index();
    let first = paths(index.matching("men"));
    assert_eq!(first, vec!["src/tui/menu.rs"]);
    assert_eq!(paths(index.matching("men")), first);
    assert_eq!(
        paths(index.matching("Men")),
        first,
        "case changes nothing about what matches"
    );
    assert_eq!(
        paths(index.matching("main")).len(),
        4,
        "another query is its own"
    );
}

/// A query answers with at most as many rows as the box can sensibly be walked
/// through.
#[test]
fn a_query_is_answered_with_a_bounded_number_of_rows() {
    let index = Index::new((0..500).map(|n| (format!("file{n:03}.txt"), false)));
    assert_eq!(index.matching("").len(), ROWS);
    assert_eq!(index.matching("file4").len(), ROWS);
    assert_eq!(index.matching("file499.txt").len(), 0, "spelled in full");
}

fn write(root: &Path, path: &str, text: &str) {
    let at = root.join(path);
    std::fs::create_dir_all(at.parent().expect("a parent")).expect("the directory");
    std::fs::write(at, text).expect("the file");
}

/// A scan offers what a person would reach for: the files and directories of
/// the workspace, relative to it, with what its `.gitignore` rules out, what is
/// hidden, and what is only a link left out.
#[test]
fn a_scan_offers_the_workspace_and_leaves_out_what_is_not_worth_offering() {
    let root = tempfile::tempdir().expect("a workspace");
    write(root.path(), "README.md", "");
    write(root.path(), "src/main.rs", "");
    write(root.path(), "src/deep/mod.rs", "");
    write(root.path(), "target/debug/servo", "");
    write(root.path(), ".gitignore", "target/\n*.log\n");
    write(root.path(), "build.log", "");
    write(root.path(), ".env", "");
    write(root.path(), ".git/config", "");
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc/hosts", root.path().join("hosts")).expect("a link");

    let index = scan(root.path());
    assert_eq!(
        paths(index.matching("")),
        vec![
            "README.md",
            "src/",
            "src/deep/",
            "src/main.rs",
            "src/deep/mod.rs"
        ]
    );
    assert!(!index.pending());
}

/// A workspace that is not there is an empty list and not a failure.
#[test]
fn a_scan_of_nothing_is_an_empty_index() {
    let root = tempfile::tempdir().expect("a workspace");
    assert!(scan(&root.path().join("gone")).is_empty());
    assert!(scan(root.path()).is_empty());
    assert!(Index::scanning().pending());
    assert!(Index::scanning().is_empty());
}

/// The answer of a scan on its own thread arrives in the slot it was given.
#[test]
fn a_background_scan_leaves_its_answer_in_the_slot() {
    let root = tempfile::tempdir().expect("a workspace");
    write(root.path(), "a.txt", "");
    let slot = scan_in_background(root.path().to_path_buf());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let index = loop {
        if let Some(index) = slot.lock().expect("the slot").take() {
            break index;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the scan never answered"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    assert_eq!(paths(index.matching("")), vec!["a.txt"]);
}

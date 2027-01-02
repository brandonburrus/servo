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

/// With nothing typed, the top of the workspace comes first and the rest in
/// path order: what `@` alone is for is finding where to start.
#[test]
fn an_empty_query_offers_the_shallowest_paths_first() {
    assert_eq!(
        index().matching(""),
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
        index.matching("src/"),
        vec![
            "src/main.rs",
            "src/tui/",
            "src/tui/main.rs",
            "src/tui/menu.rs"
        ],
        "its children, nearest first, and not itself"
    );
    assert_eq!(
        index.matching("src/t"),
        vec!["src/tui/", "src/tui/main.rs", "src/tui/menu.rs"]
    );
}

/// A name begins the match before it is merely in the path, and case is not
/// something to get wrong.
#[test]
fn a_name_that_begins_with_the_query_comes_before_one_that_holds_it() {
    let index = index();
    assert_eq!(
        index.matching("MAIN"),
        vec![
            "docs/Main Guide.md",
            "src/main.rs",
            "src/tui/main.rs",
            "target/debug/main",
        ]
    );
    assert_eq!(
        index.matching("ui/m"),
        vec!["src/tui/main.rs", "src/tui/menu.rs"]
    );
    assert_eq!(index.matching("zzz"), Vec::<&str>::new());
}

/// Whoever asks can tell from the first row that nothing is left to choose.
#[test]
fn a_file_spelled_in_full_comes_first() {
    let index = Index::new(["a/main.rs", "main.rs", "main.rs.orig"].map(|p| (p.to_owned(), false)));
    assert_eq!(
        index.matching("main.rs"),
        vec!["main.rs", "main.rs.orig", "a/main.rs"]
    );
    assert_eq!(index.matching("a/main.rs"), vec!["a/main.rs"]);
}

/// A path typed in another case is not a path on a filesystem that tells the two
/// apart: it is still offered, spelled as it is, so that taking the row mends it.
#[test]
fn a_path_in_the_wrong_case_is_offered_in_the_right_one() {
    let index = Index::new([("README.md".to_owned(), false)]);
    assert_eq!(index.matching("readme.md"), vec!["README.md"]);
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
    assert_eq!(index.matching(""), vec!["dir/"]);
    assert_eq!(Index::default().matching("x"), Vec::<&str>::new());
}

/// A query answers with at most as many rows as the box can sensibly be walked
/// through.
#[test]
fn a_query_is_answered_with_a_bounded_number_of_rows() {
    let index = Index::new((0..500).map(|n| (format!("file{n:03}.txt"), false)));
    assert_eq!(index.matching("").len(), ROWS);
    assert_eq!(index.matching("file4").len(), ROWS);
    assert_eq!(index.matching("file499.txt").len(), 1, "spelled in full");
}

fn write(root: &Path, path: &str, text: &str) {
    let at = root.join(path);
    std::fs::create_dir_all(at.parent().expect("a parent")).expect("the directory");
    std::fs::write(at, text).expect("the file");
}

fn folder(root: &Path, protected: &[&str]) -> Folder {
    Folder {
        root: root.to_path_buf(),
        protected: protected.iter().map(|path| root.join(path)).collect(),
    }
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

    assert_eq!(
        scan(&folder(root.path(), &[])).matching(""),
        vec![
            "README.md",
            "src/",
            "src/deep/",
            "src/main.rs",
            "src/deep/mod.rs"
        ]
    );
}

/// A workspace that is not there is an empty list and not a failure.
#[test]
fn a_scan_of_nothing_is_an_empty_index() {
    let root = tempfile::tempdir().expect("a workspace");
    for gone in [root.path().join("gone"), root.path().to_path_buf()] {
        assert_eq!(scan(&folder(&gone, &[])).matching(""), Vec::<&str>::new());
    }
}

/// The names of what the sandbox protects say something about it too, also when it is
/// protected by a path with a link in it.
#[test]
fn a_scan_leaves_out_what_the_sandbox_protects() {
    let root = tempfile::tempdir().expect("a workspace");
    write(root.path(), "keys/prod.pem", "");
    write(root.path(), "keys.md", "");
    write(root.path(), "secret.txt", "");
    write(root.path(), "vault/a.txt", "");
    #[cfg(unix)]
    std::os::unix::fs::symlink("vault", root.path().join("link")).expect("a link");
    let protected = ["keys", "secret.txt", "link", "gone.txt"];
    let index = scan(&folder(root.path(), &protected));
    let left: &[&str] = match cfg!(unix) {
        true => &["keys.md"],
        false => &["keys.md", "vault/", "vault/a.txt"],
    };
    assert_eq!(index.matching(""), left);
}

fn values(found: &Completions) -> Vec<&str> {
    found.rows.iter().map(|row| row.value.as_str()).collect()
}

/// What `workspace` answers once it has read `folder`.
async fn read(workspace: &Workspace, folder: &Folder, typed: &str) -> Completions {
    let reads = async {
        loop {
            let found = workspace.complete(folder, typed);
            if !found.reading {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let read = tokio::time::timeout(Duration::from_secs(10), reads).await;
    read.expect("the workspace is read")
}

/// The one who asks types on meanwhile, so nothing is ever waited for.
#[tokio::test]
async fn a_workspace_is_read_once_somebody_asks() {
    let root = tempfile::tempdir().expect("a workspace");
    write(root.path(), "src/main.rs", "");
    let (workspace, folder) = (Workspace::default(), folder(root.path(), &[]));
    let first = workspace.complete(&folder, "src");
    assert_eq!((values(&first), first.reading), (Vec::new(), true));
    let found = read(&workspace, &folder, "src").await;
    assert_eq!(values(&found), ["src/", "src/main.rs"]);
}

/// A burst of keys, or of clients, does not walk the workspace once for each.
#[tokio::test]
async fn a_workspace_that_was_just_read_is_not_read_again() {
    let root = tempfile::tempdir().expect("a workspace");
    let (workspace, folder) = (Workspace::default(), folder(root.path(), &[]));
    read(&workspace, &folder, "").await;
    write(root.path(), "new.txt", "");
    let again = workspace.complete(&folder, "");
    assert_eq!((values(&again), again.reading), (Vec::new(), false));
}

#[tokio::test]
async fn an_old_reading_is_offered_while_a_new_one_is_made() {
    let root = tempfile::tempdir().expect("a workspace");
    write(root.path(), "a.txt", "");
    let (workspace, folder) = (Workspace::default(), folder(root.path(), &[]));
    read(&workspace, &folder, "").await;
    write(root.path(), "b.txt", "");
    workspace.held().read = Instant::now().checked_sub(FRESH);
    let old = workspace.complete(&folder, "");
    assert_eq!((values(&old), old.reading), (vec!["a.txt"], true));
    let new = read(&workspace, &folder, "").await;
    assert_eq!(values(&new), ["a.txt", "b.txt"]);
}

/// A reload can protect a file whose name was offered until then.
#[tokio::test]
async fn nothing_read_under_other_protection_is_offered() {
    let root = tempfile::tempdir().expect("a workspace");
    write(root.path(), "a.txt", "");
    write(root.path(), "secret.txt", "");
    let (open, guarded) = (
        folder(root.path(), &[]),
        folder(root.path(), &["secret.txt"]),
    );
    let workspace = Workspace::default();
    assert_eq!(read(&workspace, &open, "").await.rows.len(), 2);
    let first = workspace.complete(&guarded, "");
    assert_eq!((values(&first), first.reading), (Vec::new(), true));
    assert_eq!(
        values(&read(&workspace, &guarded, "").await),
        ["a.txt"],
        "and the reading that was under way does not bring it back"
    );
}

/// The answer goes over a connection, whatever the files are called.
#[test]
fn rows_past_the_size_of_an_answer_are_left_out() {
    let long = |n: usize| Completion::new(format!("{n}{}", "x".repeat(BYTES / 4)), "");
    assert_eq!(bounded((0..ROWS).map(long)).len(), 3);
    assert_eq!(
        bounded((0..3 * ROWS).map(|n| Completion::new(n.to_string(), ""))).len(),
        ROWS
    );
    let detailed = Completion::new("a", "y".repeat(BYTES));
    assert!(bounded([detailed]).is_empty());
}

/// Somebody who remembers a name roughly still finds it, after all that holds what they typed.
#[test]
fn words_in_any_order_and_letters_with_others_between_them_come_last() {
    let index = Index::new(
        [
            "src/session_row.ts",
            "src/row/session.ts",
            "src/sesrow.ts",
            "docs/closes.row",
        ]
        .map(|path| (path.to_owned(), false)),
    );
    let sesrow = ["src/sesrow.ts", "src/session_row.ts"];
    assert_eq!(index.matching("sesrow"), sesrow);
    assert_eq!(index.named("sesrow"), sesrow);
    let words = ["src/row/session.ts", "src/session_row.ts"];
    assert_eq!(index.named("row session"), words);
    assert_eq!(
        index.matching("SRC/sero"),
        ["src/sesrow.ts", "src/session_row.ts"]
    );
    // Two letters are in most names, and a name begins with the first letter of a word.
    assert_eq!(index.matching("sw"), [""; 0]);
    assert_eq!(index.named("esrow"), ["src/sesrow.ts"]);
}

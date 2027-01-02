use std::collections::VecDeque;

use super::*;

const OLD: &str = "1111111111111111111111111111111111111111";
const NEW: &str = "2222222222222222222222222222222222222222";

/// A git that prints `answers`, one for each time it is run, and keeps what it was asked.
struct Scripted {
    answers: VecDeque<Vec<u8>>,
    asked: Vec<(Vec<String>, String)>,
}

impl Scripted {
    fn new(answers: &[&str]) -> Self {
        Self {
            answers: answers
                .iter()
                .map(|answer| answer.as_bytes().to_vec())
                .collect(),
            asked: Vec::new(),
        }
    }

    fn run(&mut self, args: &[&str], stdin: &[u8]) -> Result<Vec<u8>, String> {
        let args = args.iter().map(|&arg| arg.to_owned()).collect();
        self.asked
            .push((args, String::from_utf8_lossy(stdin).into_owned()));
        self.answers.pop_front().ok_or("git is gone".to_owned())
    }
}

fn changed(before: Option<&str>, after: Option<&str>) -> ChangedFile {
    let mut file = ChangedFile::new("a", ChangeStatus::Modified);
    file.content = (before.map(str::to_owned), after.map(str::to_owned));
    file
}

fn hunks_of(patch: &str) -> Result<FileDiff, Problem<String>> {
    let mut git = Scripted::new(&[patch]);
    hunks(
        |args, stdin| git.run(args, stdin),
        &changed(Some(OLD), Some(NEW)),
        3,
    )
}

fn unreadable<T: std::fmt::Debug>(answer: Result<T, Problem<String>>) -> &'static str {
    match answer {
        Err(Problem::Unreadable(why)) => why,
        other => panic!("{other:?}"),
    }
}

#[test]
fn each_file_has_its_status_lines_and_sizes_in_the_order_of_the_paths() {
    let none = "0000000000000000000000000000000000000000";
    let listed = format!(
        ":100644 100644 {OLD} {NEW} M\0z.txt\0\
         :000000 100644 {none} {NEW} A\0a b\n.txt\0\
         :100644 000000 {OLD} {none} D\0gone\0\
         :100644 100755 {OLD} {NEW} R090\0was\0is\0\
         :100644 100644 {OLD} {NEW} M\0picture\0\
         :160000 160000 {OLD} {NEW} M\0nested\0\
         1\t2\tz.txt\0\
         3\t0\ta b\n.txt\0\
         0\t4\tgone\0\
         5\t6\t\0was\0is\0\
         -\t-\tpicture\0\
         1\t1\tnested\0"
    );
    let mut git = Scripted::new(&[&listed, &format!("{OLD} 10\n{NEW} missing\n")]);
    let files = files(|args, stdin| git.run(args, stdin), "from", "to").expect("lists");

    let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(
        paths,
        ["a b\n.txt", "gone", "is", "nested", "picture", "z.txt"]
    );
    let of = |path: &str| {
        files
            .iter()
            .find(|file| file.path == path)
            .expect("the file")
    };
    assert_eq!(of("a b\n.txt").status, ChangeStatus::Added);
    assert_eq!(of("a b\n.txt").content, (None, Some(NEW.to_owned())));
    assert_eq!(of("gone").status, ChangeStatus::Deleted);
    assert_eq!(of("gone").counts, Some(LineCounts::new(0, 4)));
    assert_eq!(of("is").status, ChangeStatus::Renamed);
    assert_eq!(of("is").renamed_from.as_deref(), Some("was"));
    assert_eq!(of("is").counts, Some(LineCounts::new(5, 6)));
    assert_eq!(of("picture").counts, None);
    assert_eq!(of("z.txt").counts, Some(LineCounts::new(1, 2)));
    assert_eq!(
        of("z.txt").sizes,
        (Some(10), None),
        "one that is gone has no size"
    );
    assert_eq!(of("nested").sizes, (None, None));
    let (args, asked) = &git.asked[1];
    assert_eq!(args[0], "cat-file");
    assert_eq!(asked.lines().count(), 8, "a nested commit is no blob");
}

#[test]
fn no_difference_asks_for_no_sizes() {
    let mut git = Scripted::new(&[""]);
    let files = files(|args, stdin| git.run(args, stdin), "from", "to");
    assert_eq!(files, Ok(Vec::new()));
    assert_eq!(git.asked.len(), 1);
}

#[test]
fn what_git_says_in_another_form_is_refused_and_its_own_failure_is_passed_on() {
    for (printed, why) in [
        (":100644 M\0a\0", "git listed a file in another form"),
        (":1 2 3 4 \0a\0", "git listed a file without a status"),
        (":1 2 3 4 R\0a", "git ended in the middle of a file"),
        ("1\0", "git counted a file in another form"),
        ("1\t2\t\0was", "git ended in the middle of a file"),
    ] {
        let mut git = Scripted::new(&[printed]);
        let answer = files(|args, stdin| git.run(args, stdin), "from", "to");
        assert_eq!(unreadable(answer), why, "{printed:?}");
    }
    let mut git = Scripted::new(&[]);
    assert_eq!(
        files(|args, stdin| git.run(args, stdin), "from", "to"),
        Err(Problem::Git("git is gone".to_owned()))
    );
}

/// A line of the file can look like a line of git's, so the counts say which it is.
#[test]
fn a_change_ends_where_its_counts_say() {
    let patch = "diff --git a/1 b/2\nindex 1..2 100644\n--- a/1\n+++ b/2\n\
                 @@ -3,3 +3,4 @@ fn total()\n one\n-@@ -1 +1 @@\n+-- a\n+++ b\n\n\
                 @@ -20 +21 @@\n-last\n\\ No newline at end of file\n\
                 +end\n\\ No newline at end of file\n";
    let FileDiff::Hunks { hunks } = hunks_of(patch).expect("reads") else {
        panic!("no hunks");
    };
    let line = DiffLine::new;
    assert_eq!(hunks.len(), 2);
    assert_eq!((hunks[0].before, hunks[0].after), (3, 3));
    assert_eq!(hunks[0].under, "fn total()");
    assert_eq!(
        hunks[0].lines,
        [
            line(LineSide::Both, "one"),
            line(LineSide::Before, "@@ -1 +1 @@"),
            line(LineSide::After, "-- a"),
            line(LineSide::After, "++ b"),
            line(LineSide::Both, ""),
        ]
    );
    assert_eq!((hunks[1].before, hunks[1].after), (20, 21));
    assert!(hunks[1].lines.iter().all(|line| line.unended));
}

#[test]
fn a_binary_file_and_a_patch_that_cannot_be_read_say_so() {
    let binary = "diff --git a/1 b/2\nBinary files a/1 and b/2 differ\n";
    assert_eq!(hunks_of(binary), Ok(FileDiff::Binary));
    for (patch, why) in [
        ("@@ -1 +1\n", "git began a change oddly"),
        ("@@ -1 @@\n", "git began a change oddly"),
        ("@@ -x +1 @@\n", "git numbered a change oddly"),
        ("@@ -1 +1,y @@\n", "git numbered a change oddly"),
        (
            "@@ -1,2 +1,2 @@\n one\n",
            "git ended in the middle of a change",
        ),
        ("@@ -1 +1 @@\nodd\n", "git ended in the middle of a change"),
    ] {
        assert_eq!(unreadable(hunks_of(patch)), why, "{patch:?}");
    }
}

#[test]
fn what_is_not_read_for_its_lines_runs_no_git() {
    let none = |file: &ChangedFile| {
        hunks(
            |_, _| -> Result<Vec<u8>, String> { panic!("git ran") },
            file,
            3,
        )
    };
    let mut filtered = changed(Some(OLD), Some(NEW));
    filtered.filtered = true;
    assert_eq!(none(&filtered), Ok(FileDiff::Filtered));

    let long = changed(Some(OLD), Some(NEW)).with_sizes(Some(1), Some(MOST_BYTES + 1));
    assert_eq!(none(&long), Ok(FileDiff::TooLarge));
    let many = changed(Some(OLD), Some(NEW)).with_counts(MOST_LINES, 1);
    assert_eq!(none(&many), Ok(FileDiff::TooLarge));

    // Only its mode changed, or its name.
    let same = changed(Some(OLD), Some(OLD));
    assert_eq!(none(&same), Ok(FileDiff::Hunks { hunks: Vec::new() }));

    let nested = changed(
        Some(&format!("{COMMIT}{OLD}")),
        Some(&format!("{COMMIT}{NEW}")),
    );
    let Ok(FileDiff::Hunks { hunks }) = none(&nested) else {
        panic!("no hunks");
    };
    let said: Vec<&str> = hunks[0]
        .lines
        .iter()
        .map(|line| line.text.as_str())
        .collect();
    assert_eq!(
        said,
        [
            format!("Commit {OLD} of a nested repository"),
            format!("Commit {NEW} of a nested repository")
        ]
    );
}

/// A set comes back from a surface, so an id in it can be anything.
#[test]
fn an_id_that_git_did_not_give_never_reaches_it() {
    for id in [
        "--output=/tmp/x",
        "HEAD",
        "",
        "commit:HEAD",
        &"g".repeat(40),
    ] {
        let answer = hunks(
            |_, _| -> Result<Vec<u8>, String> { panic!("git ran") },
            &changed(Some(OLD), Some(id)),
            3,
        );
        assert_eq!(unreadable(answer), "the file names no content", "{id:?}");
    }
}

#[test]
fn a_new_file_is_compared_with_an_empty_one() {
    let mut git = Scripted::new(&["e69de29\n", "@@ -0,0 +1 @@\n+one\n"]);
    let diff = hunks(
        |args, stdin| git.run(args, stdin),
        &changed(None, Some(NEW)),
        3,
    );
    let expected = Hunk::new(0, 1, "", vec![DiffLine::new(LineSide::After, "one")]);
    assert_eq!(
        diff,
        Ok(FileDiff::Hunks {
            hunks: vec![expected]
        })
    );
    assert_eq!(git.asked[0].0[0], "hash-object");
    assert!(
        git.asked[1]
            .0
            .ends_with(&["e69de29".to_owned(), NEW.to_owned()])
    );
}

/// The app folds the unchanged lines itself, so it asks for all of them.
#[test]
fn as_many_unchanged_lines_come_as_are_asked_for() {
    for (around, option) in [(3, "--unified=3"), (u32::MAX, "--unified=1048576")] {
        let mut git = Scripted::new(&["@@ -1 +1 @@\n-one\n+two\n"]);
        let file = changed(Some(OLD), Some(NEW));
        hunks(|args, stdin| git.run(args, stdin), &file, around).expect("reads");
        assert!(git.asked[0].0.contains(&option.to_owned()));
    }
}

#[test]
fn many_comparisons_take_two_runs_and_keep_their_files_apart() {
    let other = "3333333333333333333333333333333333333333";
    let (one, two, three) = ("a".repeat(40), "b".repeat(40), "c".repeat(40));
    // The second changed nothing.
    let listed = format!(
        "{one}\0:100644 100644 {OLD} {NEW} M\0z\0:100644 100644 {OLD} {NEW} M\0a\0\
         1\t2\tz\x003\t4\ta\0{two}\0{three}\0:100644 100644 {NEW} {other} M\0z\0-\t-\tz\0"
    );
    let sizes = format!("{OLD} 1\n{NEW} 2\n{other} 3\n");
    let mut git = Scripted::new(&[&listed, &sizes]);
    let pairs = [
        ("x", one.as_str()),
        ("y", two.as_str()),
        ("z", three.as_str()),
    ];
    let all = files_of_each(|args, stdin| git.run(args, stdin), &pairs).expect("the files");
    let seen: Vec<Vec<_>> = all
        .iter()
        .map(|files| {
            let seen = |file: &ChangedFile| (file.path.clone(), file.counts, file.sizes.1);
            files.iter().map(seen).collect()
        })
        .collect();
    let counts = |added, removed| Some(LineCounts::new(added, removed));
    assert_eq!(
        seen,
        [
            vec![
                ("a".to_owned(), counts(3, 4), Some(2)),
                ("z".to_owned(), counts(1, 2), Some(2)),
            ],
            vec![],
            vec![("z".to_owned(), None, Some(3))],
        ]
    );
    assert_eq!(git.asked.len(), 2);
    assert_eq!(git.asked[0].1, format!("{one} x\n{two} y\n{three} z\n"));

    let mut cut = Scripted::new(&[&format!("{one}\0")]);
    let why = unreadable(files_of_each(|args, stdin| cut.run(args, stdin), &pairs));
    assert_eq!(why, CUT);
    let none = files_of_each(|_, _| Err("git ran"), &[]);
    assert!(none.expect("nothing to compare").is_empty());
}

#[test]
fn a_side_of_a_file_is_read_by_its_id_and_never_when_it_is_too_large() {
    let file = changed(Some(OLD), Some(NEW));
    let read = |file: &ChangedFile, side, answers: &[&str]| {
        let mut git = Scripted::new(answers);
        let read = content(|args, stdin| git.run(args, stdin), file, side);
        (
            read,
            git.asked
                .into_iter()
                .map(|(args, _)| args)
                .collect::<Vec<_>>(),
        )
    };
    let (bytes, asked) = read(&file, ChangeSide::Before, &["5\n", "a\0b\nc"]);
    assert_eq!(bytes.unwrap(), b"a\0b\nc");
    assert_eq!(asked, [["cat-file", "-s", OLD], ["cat-file", "blob", OLD]]);
    let (_, asked) = read(&file, ChangeSide::After, &["1\n", "a"]);
    assert_eq!(asked[1][2], NEW);

    let most = crate::changes::MOST_CONTENT;
    let large = format!("{}\n", most + 1);
    let (refused, asked) = read(&file, ChangeSide::After, &[&large, "a"]);
    assert_eq!(unreadable(refused), "this file is too large to show");
    assert_eq!(asked.len(), 1, "nothing of it is read");

    let (none, asked) = read(&changed(None, Some(NEW)), ChangeSide::Before, &[]);
    assert_eq!((none.unwrap(), asked.len()), (Vec::new(), 0));
    for id in ["--batch", "commit:1111111111111111111111111111111111111111"] {
        let (refused, asked) = read(&changed(Some(id), None), ChangeSide::Before, &["1", "a"]);
        assert_eq!(unreadable(refused), "the file names no content");
        assert!(asked.is_empty());
    }
    let mut filtered = file;
    filtered.filtered = true;
    let (refused, _) = read(&filtered, ChangeSide::Before, &["1", "a"]);
    assert_eq!(unreadable(refused), "a git filter stands before this file");
}

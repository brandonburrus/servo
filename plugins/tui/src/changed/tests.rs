use servo_agent_plugin_sdk::DiffLine;

use super::*;

fn lines(path: &str, hunks: &[Hunk]) -> Lines {
    Lines::of(path, hunks)
}

fn hunk(before: u64, after: u64, lines: &[(LineSide, &str)]) -> Hunk {
    let lines = lines.iter().map(|(side, text)| DiffLine::new(*side, *text));
    Hunk::new(before, after, "", lines.collect())
}

fn line(lines: &Lines, row: usize) -> &Line {
    match &lines.rows[row] {
        Row::Line(line) => line,
        Row::Gap(_) => panic!("row {row} is a gap"),
    }
}

/// The parts of a line that are marked.
fn marked(line: &Line) -> Vec<&str> {
    line.runs
        .iter()
        .filter(|run| run.marked)
        .map(|run| run.text.as_str())
        .collect()
}

use LineSide::{After, Before, Both};

#[test]
fn each_line_has_the_number_of_its_own_side() {
    let lines = lines(
        "a.txt",
        &[hunk(
            7,
            9,
            &[
                (Both, "a"),
                (Before, "b"),
                (Before, "c"),
                (After, "d"),
                (Both, "e"),
            ],
        )],
    );
    assert_eq!(
        lines.rows[0],
        Row::Gap(String::new()),
        "lines are left out before it"
    );
    let numbers: Vec<u64> = (1..6).map(|row| line(&lines, row).number).collect();
    assert_eq!(numbers, [9, 8, 9, 10, 11]);
    assert_eq!(lines.changes, [2]);
    let changes: Vec<Option<usize>> = (1..6).map(|row| line(&lines, row).change).collect();
    assert_eq!(changes, [None, Some(0), Some(0), Some(0), None]);
}

#[test]
fn only_lines_that_share_enough_are_marked() {
    let of = |older: &str, newer: &str| {
        let lines = lines("a.txt", &[hunk(1, 1, &[(Before, older), (After, newer)])]);
        [line(&lines, 0), line(&lines, 1)].map(|line| marked(line).concat())
    };
    assert_eq!(of("let a = 1;", "let a = 22;"), ["1", "22"]);
    assert_eq!(of("let a = 1;", "let a = 1; // one"), ["", " // one"]);
    assert_eq!(of("completely", "something else"), ["", ""]);
    // Characters are counted, not bytes.
    assert_eq!(of("naïve ü x", "naïve ö x"), ["ü", "ö"]);
}

#[test]
fn lines_are_paired_only_when_as_many_came_as_went() {
    let lines = lines(
        "a.txt",
        &[hunk(
            1,
            1,
            &[
                (Before, "let a = 1;"),
                (After, "let a = 2;"),
                (After, "let b = 1;"),
            ],
        )],
    );
    assert!((0..3).all(|row| marked(line(&lines, row)).is_empty()));
}

#[test]
fn code_is_colored_by_the_name_of_the_file() {
    let of = |path| {
        let lines = lines(
            path,
            &[hunk(
                1,
                1,
                &[(Before, "fn old() {}"), (After, "fn new() {}")],
            )],
        );
        [0, 1].map(|row| {
            let keyword = line(&lines, row)
                .runs
                .iter()
                .find(|run| run.text.trim() == "fn");
            keyword.and_then(|run| run.code)
        })
    };
    assert_eq!(of("src/lib.rs"), [None, Some(Code::Keyword)]);
    assert_ne!(of("notes")[1], Some(Code::Keyword));
    assert_eq!(language("a/b.c/Makefile"), "Makefile");
}

#[test]
fn a_return_at_the_end_shows_only_where_the_lines_do_not_agree() {
    let all = lines("a.txt", &[hunk(1, 1, &[(Before, "a\r"), (After, "b\r")])]);
    assert_eq!(line(&all, 1).text(), "b");
    let some = lines("a.txt", &[hunk(1, 1, &[(Before, "a\r"), (After, "a")])]);
    assert_eq!(line(&some, 0).text(), "a\\u{d}");
}

#[test]
fn what_a_terminal_acts_on_is_spelled_out() {
    assert_eq!(
        spelled("a\tb\u{1b}[0m\u{202e}\u{fe0f}é"),
        "a    b\\u{1b}[0m\\u{202e}\u{fe0f}é"
    );
}

#[test]
fn a_line_is_cut_into_rows_by_the_cells_it_takes() {
    let of = |text, room| -> Vec<String> {
        let lines = lines("a.txt", &[hunk(1, 1, &[(After, text)])]);
        line(&lines, 0)
            .wrapped(room)
            .iter()
            .map(|runs| runs.iter().map(|run| run.text.as_str()).collect())
            .collect()
    };
    assert_eq!(of("abcdef", 3), ["abc", "def"]);
    assert_eq!(of("", 3), [""]);
    assert_eq!(
        of("日本語", 3),
        ["日", "本", "語"],
        "no half of a character"
    );
    assert_eq!(of("日", 1), ["日"], "one that never fits is drawn once");
    assert_eq!(
        of("a⚠\u{fe0f}b", 2),
        ["a", "⚠\u{fe0f}", "b"],
        "a symbol drawn two cells wide is counted as two"
    );
}

#[test]
fn what_is_looked_for_is_the_name_and_the_changed_lines() {
    let file = "src/Lib.rs";
    let hunks = vec![hunk(
        1,
        1,
        &[(Both, "Same"), (Before, "Old"), (After, "New")],
    )];
    let body = Body::of(file, FileDiff::Hunks { hunks });
    assert_eq!(body.searched, "src/lib.rs\nold\nnew");
    assert!(body.lines().is_some());
    let body = Body::of(file, FileDiff::Hunks { hunks: Vec::new() });
    assert!(body.lines().is_none(), "only its permissions changed");
}

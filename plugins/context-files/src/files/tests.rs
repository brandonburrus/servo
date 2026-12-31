use super::*;
use std::fs;

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn a_short_file_is_read_whole() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), "be brief\n").unwrap();
    let excerpt = excerpt(
        File::open(dir.path().join("AGENTS.md")).unwrap(),
        Limits::default(),
    )
    .unwrap();
    assert_eq!(excerpt.total, 9);
    assert_eq!(excerpt.cut, None);
    assert_eq!(excerpt.render("AGENTS.md"), "be brief");
}

#[test]
fn a_file_of_long_lines_is_cut_by_the_line_count() {
    let dir = tempfile::tempdir().unwrap();
    let text: String = (1..=250).map(|n| format!("line {n}\n")).collect();
    fs::write(dir.path().join("AGENTS.md"), &text).unwrap();
    let excerpt = excerpt(
        File::open(dir.path().join("AGENTS.md")).unwrap(),
        Limits::default(),
    )
    .unwrap();
    assert_eq!(lines_of(excerpt.text.as_bytes()), 200);
    let shown = excerpt.render("AGENTS.md");
    assert!(
        shown.ends_with("[truncated: shown 200 of 250 lines; read AGENTS.md for the rest]"),
        "{shown}"
    );
}

#[test]
fn a_single_long_line_is_cut_by_bytes_and_keeps_its_text() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), "x".repeat(20_000)).unwrap();
    let excerpt = excerpt(
        File::open(dir.path().join("AGENTS.md")).unwrap(),
        Limits::default(),
    )
    .unwrap();
    assert_eq!(excerpt.text.len(), Limits::default().bytes);
    let shown = excerpt.render("AGENTS.md");
    assert!(
        shown.ends_with("[truncated: shown 14000 of 20000 bytes; read AGENTS.md for the rest]"),
        "{shown}"
    );
}

#[test]
fn a_byte_cut_between_lines_drops_the_partial_line() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), "aaa\nbbb\nccc\n").unwrap();
    let excerpt = excerpt(
        File::open(dir.path().join("AGENTS.md")).unwrap(),
        Limits::new(1, 100),
    )
    .unwrap();
    assert_eq!(excerpt.text, "aaa\n");
    assert_eq!(excerpt.cut, Some(Cut::Lines { shown: 1, total: 3 }));
}

#[test]
fn the_cut_never_splits_a_character() {
    let dir = tempfile::tempdir().unwrap();
    // 'é' is two bytes, so a cap at an odd offset lands inside one.
    let text = format!("a{}", "é".repeat(4000));
    fs::write(dir.path().join("AGENTS.md"), &text).unwrap();
    let limits = Limits::new(2, 500);
    let excerpt = excerpt(File::open(dir.path().join("AGENTS.md")).unwrap(), limits).unwrap();
    assert!(excerpt.text.len() <= limits.bytes);
    assert_eq!(excerpt.text, "aééé");
    let capped = cap(&text, limits);
    assert_eq!(capped, excerpt);
}

#[test]
fn the_token_limit_sets_the_byte_cap() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), "z".repeat(1000)).unwrap();
    let limits = Limits::new(50, 500);
    let excerpt = excerpt(File::open(dir.path().join("AGENTS.md")).unwrap(), limits).unwrap();
    assert_eq!(excerpt.text.len(), 200);
    assert!(
        excerpt
            .render("AGENTS.md")
            .contains("shown 200 of 1000 bytes")
    );
}

#[test]
fn the_line_limit_cuts_a_file_of_short_lines_before_the_token_limit_does() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), "a\n".repeat(100)).unwrap();
    let excerpt = excerpt(
        File::open(dir.path().join("AGENTS.md")).unwrap(),
        Limits::new(1500, 10),
    )
    .unwrap();
    assert_eq!(excerpt.text.lines().count(), 10);
    assert_eq!(excerpt.total, 200);
    assert!(
        excerpt
            .render("AGENTS.md")
            .contains("[truncated: shown 10 of 100 lines; read AGENTS.md for the rest]")
    );
    let capped = cap(&"b\n".repeat(100), Limits::new(1500, 3));
    assert_eq!(capped.text, "b\nb\nb\n");
}

#[test]
fn a_file_within_both_limits_is_whole() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), "one\ntwo\n").unwrap();
    let excerpt = excerpt(
        File::open(dir.path().join("AGENTS.md")).unwrap(),
        Limits::new(1, 2),
    )
    .unwrap();
    assert_eq!(excerpt.text, "one\n");
    let whole = excerpt_of("one\ntwo\n", Limits::new(100, 2));
    assert_eq!(whole.text, "one\ntwo\n");
    assert_eq!(whole.render("x"), "one\ntwo");
}

fn excerpt_of(text: &str, limits: Limits) -> Excerpt {
    cap(text, limits)
}

#[test]
fn binary_files_and_folders_are_not_context() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), [0xff, 0xfe, 0x00, 0x01]).unwrap();
    assert_eq!(
        excerpt(
            File::open(dir.path().join("AGENTS.md")).unwrap(),
            Limits::default()
        ),
        None
    );
    assert_eq!(
        excerpt(File::open(dir.path()).unwrap(), Limits::default()),
        None,
        "a directory is not a file"
    );
}

#[test]
fn a_symlink_to_another_root_file_is_shown_once() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), "rules").unwrap();
    std::os::unix::fs::symlink("AGENTS.md", dir.path().join("CLAUDE.md")).unwrap();
    fs::write(dir.path().join("GEMINI.md"), "rules").unwrap();
    fs::write(dir.path().join("CONTEXT.md"), "other").unwrap();
    let found = root_files(
        dir.path(),
        &names(&[
            "AGENTS.md",
            "CLAUDE.md",
            "GEMINI.md",
            "CONTEXT.md",
            "MISSING.md",
        ]),
        &Importer::new(dir.path(), None, None, Limits::default()),
        Limits::default(),
        &mut Seen::default(),
    );
    let labels: Vec<&str> = found.iter().map(|file| file.label.as_str()).collect();
    assert_eq!(labels, ["AGENTS.md", "CONTEXT.md"]);
}

#[test]
fn an_empty_file_contributes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), "  \n").unwrap();
    let names = names(&["AGENTS.md"]);
    let importer = Importer::new(dir.path(), None, None, Limits::default());
    let (limits, mut read) = (Limits::default(), Seen::default());
    let found = root_files(dir.path(), &names, &importer, limits, &mut read);
    assert!(found.is_empty());
}

#[test]
fn nested_files_are_found_below_the_root_only() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), "root").unwrap();
    assert!(!has_nested(dir.path(), &names(&["AGENTS.md"])));
    fs::create_dir_all(dir.path().join("a/b")).unwrap();
    fs::write(dir.path().join("a/b/AGENTS.md"), "deep").unwrap();
    assert!(has_nested(dir.path(), &names(&["AGENTS.md"])));
    assert!(!has_nested(dir.path(), &names(&["CLAUDE.md"])));
    assert!(!has_nested(dir.path(), &[]));
}

#[test]
fn the_scan_skips_hidden_and_build_directories() {
    let dir = tempfile::tempdir().unwrap();
    for skipped in [".git", "target", "node_modules"] {
        fs::create_dir_all(dir.path().join(skipped).join("pkg")).unwrap();
        fs::write(dir.path().join(skipped).join("pkg/AGENTS.md"), "x").unwrap();
    }
    assert!(!has_nested(dir.path(), &names(&["AGENTS.md"])));
}

#[test]
fn nested_files_come_shallowest_first_and_stop_at_the_directory() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("a/b/c")).unwrap();
    fs::create_dir_all(dir.path().join("a/other")).unwrap();
    fs::write(dir.path().join("AGENTS.md"), "root").unwrap();
    fs::write(dir.path().join("a/AGENTS.md"), "a").unwrap();
    fs::write(dir.path().join("a/b/AGENTS.md"), "b").unwrap();
    fs::write(dir.path().join("a/other/AGENTS.md"), "other").unwrap();
    let found = nested_for(
        dir.path(),
        &dir.path().join("a/b/c/new.rs"),
        &names(&["AGENTS.md"]),
    );
    assert_eq!(
        found,
        [
            dir.path().join("a/AGENTS.md"),
            dir.path().join("a/b/AGENTS.md")
        ]
    );
}

#[test]
fn a_path_that_does_not_exist_uses_its_nearest_directory() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("a")).unwrap();
    fs::write(dir.path().join("a/AGENTS.md"), "a").unwrap();
    let found = nested_for(
        dir.path(),
        &dir.path().join("a/not/yet/there.rs"),
        &names(&["AGENTS.md"]),
    );
    assert_eq!(found, [dir.path().join("a/AGENTS.md")]);
    assert!(
        nested_for(
            dir.path(),
            &dir.path().join("top.rs"),
            &names(&["AGENTS.md"])
        )
        .is_empty()
    );
}

use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    /// Capping never splits a character or exceeds the byte and line limits,
    /// cuts on a line boundary unless the first line alone is longer than the
    /// byte cap, and renders the footer that matches the cut.
    #[test]
    fn capping_arbitrary_text_respects_limits_and_renders_a_footer(
        text in "[a-zA-Z0-9 \\n\\té😀]{0,300}",
        tokens in 1usize..=64,
        lines in 1usize..=16,
        extra in 0u64..=64,
    ) {
        let limits = Limits::new(tokens, lines);
        let capped = cap(&text, limits);
        prop_assert!(text.starts_with(&capped.text));
        prop_assert!(capped.text.len() <= limits.bytes);
        let total_lines = lines_of(text.as_bytes());
        let shown_lines = lines_of(capped.text.as_bytes());
        prop_assert!(shown_lines <= limits.lines as u64);
        prop_assert_eq!(capped.total, text.len() as u64);
        let rendered = capped.render("AGENTS.md");
        match capped.cut {
            Some(Cut::Lines { shown, total }) => {
                prop_assert_eq!(shown, shown_lines);
                prop_assert_eq!(total, total_lines);
                prop_assert!(shown < total);
                prop_assert_eq!(
                    rendered,
                    format!(
                        "{}\n[truncated: shown {shown} of {total} lines; read AGENTS.md for the rest]",
                        capped.text.trim_end()
                    )
                );
            }
            Some(Cut::Bytes { shown, total }) => {
                prop_assert_eq!(shown, capped.text.len() as u64);
                prop_assert_eq!(total, text.len() as u64);
                prop_assert!(shown < total);
                prop_assert_eq!(
                    rendered,
                    format!(
                        "{}\n[truncated: shown {shown} of {total} bytes; read AGENTS.md for the rest]",
                        capped.text.trim_end()
                    )
                );
            }
            None => {
                prop_assert_eq!(shown_lines, total_lines);
                prop_assert_eq!(rendered, capped.text.trim_end());
            }
        }

        let prefixed = cap_of(&text, limits, text.len() as u64 + extra, total_lines + extra);
        let prefixed_rendered = prefixed.render("sub/AGENTS.md");
        if extra > 0 {
            prop_assert!(prefixed_rendered.contains("[truncated: shown "));
            prop_assert!(prefixed_rendered.ends_with("read sub/AGENTS.md for the rest]"));
        }
    }
}

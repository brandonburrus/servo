use super::*;
use std::fs;

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn a_short_file_is_read_whole() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), "be brief\n").unwrap();
    let excerpt = excerpt(&dir.path().join("AGENTS.md"), Limits::default()).unwrap();
    assert_eq!(excerpt.total, 9);
    assert_eq!(excerpt.render("AGENTS.md"), "be brief");
}

#[test]
fn a_long_file_is_cut_with_a_footer_naming_it() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), "x".repeat(7000)).unwrap();
    let excerpt = excerpt(&dir.path().join("AGENTS.md"), Limits::default()).unwrap();
    assert_eq!(excerpt.text.len(), Limits::default().bytes);
    let shown = excerpt.render("AGENTS.md");
    assert!(shown.ends_with("[truncated: shown 6000 of 7000 bytes; read AGENTS.md for the rest]"));
}

#[test]
fn the_cut_never_splits_a_character() {
    let dir = tempfile::tempdir().unwrap();
    // 'é' is two bytes, so a cap at an odd offset lands inside one.
    let text = format!("a{}", "é".repeat(4000));
    fs::write(dir.path().join("AGENTS.md"), &text).unwrap();
    let excerpt = excerpt(&dir.path().join("AGENTS.md"), Limits::default()).unwrap();
    assert!(excerpt.text.len() <= Limits::default().bytes);
    assert!(excerpt.text.ends_with('é'));
    let capped = cap(&text, Limits::default());
    assert_eq!(capped, excerpt);
}

#[test]
fn the_token_limit_sets_the_byte_cap() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), "z".repeat(1000)).unwrap();
    let limits = Limits::new(50, 500);
    let excerpt = excerpt(&dir.path().join("AGENTS.md"), limits).unwrap();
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
    let excerpt = excerpt(&dir.path().join("AGENTS.md"), Limits::new(1500, 10)).unwrap();
    assert_eq!(excerpt.text.lines().count(), 10);
    assert_eq!(excerpt.total, 200);
    assert!(
        excerpt
            .render("AGENTS.md")
            .contains("[truncated: shown 20 of 200 bytes")
    );
    let capped = cap(&"b\n".repeat(100), Limits::new(1500, 3));
    assert_eq!(capped.text, "b\nb\nb\n");
}

#[test]
fn a_file_within_both_limits_is_whole() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), "one\ntwo\n").unwrap();
    let excerpt = excerpt(&dir.path().join("AGENTS.md"), Limits::new(1, 2)).unwrap();
    assert_eq!(excerpt.text, "one\n");
    let whole = excerpt_of("one\ntwo\n", Limits::new(100, 2));
    assert_eq!(whole.text, "one\ntwo\n");
    assert_eq!(whole.render("x"), "one\ntwo");
}

fn excerpt_of(text: &str, limits: Limits) -> Excerpt {
    cap(text, limits)
}

#[test]
fn binary_and_missing_files_are_not_context() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), [0xff, 0xfe, 0x00, 0x01]).unwrap();
    assert_eq!(
        excerpt(&dir.path().join("AGENTS.md"), Limits::default()),
        None
    );
    assert_eq!(
        excerpt(&dir.path().join("CLAUDE.md"), Limits::default()),
        None
    );
    assert_eq!(
        excerpt(dir.path(), Limits::default()),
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
        Limits::default(),
    );
    let labels: Vec<&str> = found.iter().map(|(label, _)| label.as_str()).collect();
    assert_eq!(labels, ["AGENTS.md", "CONTEXT.md"]);
}

#[test]
fn an_empty_file_contributes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), "  \n").unwrap();
    assert!(root_files(dir.path(), &names(&["AGENTS.md"]), Limits::default()).is_empty());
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
    /// and rendering adds the footer exactly when the excerpt was cut short.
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
        let kept_lines = capped.text.split_inclusive('\n').count();
        prop_assert!(kept_lines <= limits.lines);
        prop_assert_eq!(capped.total, text.len() as u64);
        let rendered = capped.render("AGENTS.md");
        if (capped.text.len() as u64) < capped.total {
            let footer = format!(
                "[truncated: shown {} of {} bytes; read AGENTS.md for the rest]",
                capped.text.len(),
                capped.total
            );
            prop_assert!(rendered.ends_with(&footer));
        } else {
            prop_assert_eq!(rendered, capped.text.trim_end());
        }

        let whole = cap_of(&text, limits, text.len() as u64 + extra);
        let whole_rendered = whole.render("sub/AGENTS.md");
        if extra > 0 {
            let footer = format!(
                "[truncated: shown {} of {} bytes; read sub/AGENTS.md for the rest]",
                whole.text.len(),
                whole.total
            );
            prop_assert!(whole_rendered.ends_with(&footer));
        }
    }
}

use super::*;

fn cursor(text: &str) -> Result<(Mode, String), String> {
    parse(text, Kind::Cursor).map(|(mode, body, _)| (mode, body))
}

fn matches(text: &str, kind: Kind, path: &str) -> bool {
    let (mode, body, _) = parse(text, kind).unwrap();
    Rule {
        path: "r".to_owned(),
        mode,
        body,
        body_total: 0,
        body_lines: 0,
    }
    .matches(path)
}

#[test]
fn always_apply_wins_over_globs_and_description() {
    let (mode, body) =
        cursor("---\nalwaysApply: true\nglobs: *.rs\ndescription: x\n---\nUse tabs.\n").unwrap();
    assert!(matches!(mode, Mode::Always));
    assert_eq!(body, "Use tabs.");
}

#[test]
fn globs_attach_when_not_always() {
    let text = "---\nglobs: src/**/*.tsx\nalwaysApply: false\n---\nbody";
    assert!(matches(text, Kind::Cursor, "src/ui/a.tsx"));
    assert!(!matches(text, Kind::Cursor, "docs/a.tsx"));
}

#[test]
fn a_description_alone_is_listed_not_attached() {
    let (mode, _) =
        cursor("---\ndescription: RPC conventions\nalwaysApply: false\n---\nx").unwrap();
    assert!(matches!(mode, Mode::Described(text) if text == "RPC conventions"));
}

#[test]
fn no_fields_and_no_front_matter_are_manual() {
    assert!(matches!(
        cursor("---\nalwaysApply: false\n---\nx").unwrap().0,
        Mode::Manual
    ));
    let (mode, body) = cursor("just text\n").unwrap();
    assert!(matches!(mode, Mode::Manual));
    assert_eq!(body, "just text");
}

#[test]
fn globs_may_be_comma_separated_a_list_or_braced() {
    for text in [
        "---\nglobs: docs/**/*.md, docs/**/*.mdx\n---\n",
        "---\nglobs:\n  - docs/**/*.md\n  - docs/**/*.mdx\n---\n",
        "---\nglobs: [\"docs/**/*.md\", \"docs/**/*.mdx\"]\n---\n",
        "---\nglobs: docs/**/*.{md,mdx}\n---\n",
    ] {
        assert!(matches(text, Kind::Cursor, "docs/a/b.mdx"), "{text}");
        assert!(matches(text, Kind::Cursor, "docs/x.md"), "{text}");
        assert!(!matches(text, Kind::Cursor, "docs/x.txt"), "{text}");
    }
}

#[test]
fn a_pattern_without_a_slash_matches_at_any_depth_but_star_stays_in_a_segment() {
    let text = "---\nglobs: *.rs\n---\n";
    assert!(matches(text, Kind::Cursor, "main.rs"));
    assert!(matches(text, Kind::Cursor, "a/b/main.rs"));
    let rooted = "---\nglobs: src/*.rs\n---\n";
    assert!(matches(rooted, Kind::Cursor, "src/a.rs"));
    assert!(!matches(rooted, Kind::Cursor, "src/deep/a.rs"));
}

#[test]
fn copilot_apply_to_everything_is_always_and_a_pattern_is_a_glob() {
    for all in ["*", "**", "**/*"] {
        let text = format!("---\napplyTo: \"{all}\"\n---\nx");
        assert!(
            matches!(parse(&text, Kind::Copilot).unwrap().0, Mode::Always),
            "{all}"
        );
    }
    let text = "---\napplyTo: \"**/*.ts,**/*.tsx\"\n---\nx";
    assert!(matches(text, Kind::Copilot, "a/b.tsx"));
    assert!(matches!(
        parse("---\n---\nx", Kind::Copilot).unwrap().0,
        Mode::Manual
    ));
}

#[test]
fn broken_front_matter_is_an_error_not_configuration() {
    assert!(
        cursor("---\nglobs: *.rs\nbody never closed")
            .unwrap_err()
            .contains("never closed")
    );
    assert!(
        cursor("---\nnot a field\n---\n")
            .unwrap_err()
            .contains("cannot read")
    );
    assert!(
        cursor("---\n- orphan\n---\n")
            .unwrap_err()
            .contains("before any key")
    );
    assert!(
        cursor("---\nglobs: {a\n---\n")
            .unwrap_err()
            .contains("bad pattern")
    );
}

#[test]
fn comments_quotes_and_block_values_are_read_as_yaml_would() {
    let (mode, _) = cursor("---\nalwaysApply: true # team-wide\n---\n").unwrap();
    assert!(matches!(mode, Mode::Always));
    let (mode, _) = cursor("---\nglobs: \"src/#x/*.rs\" # only here\n---\n").unwrap();
    assert!(matches!(&mode, Mode::Glob(globs) if globs[0].is_match("src/#x/a.rs")));
    let (mode, _) =
        cursor("---\ndescription: >\n  Backend\n  conventions\n# done\nalwaysApply: false\n---\nx")
            .unwrap();
    assert!(matches!(mode, Mode::Described(text) if text == "Backend conventions"));
    let (mode, _) = cursor("---\nglobs:\n  - \"*.rs\" # rust\n  - '*.toml'\n---\n").unwrap();
    assert!(matches!(&mode, Mode::Glob(globs) if globs.len() == 2));
    let (mode, _) = cursor("---\ndescription: it's a#b\n---\n").unwrap();
    assert!(matches!(mode, Mode::Described(text) if text == "it's a#b"));
}

#[test]
fn a_huge_rule_is_read_only_as_far_as_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("r")).unwrap();
    let body = "word ".repeat(400_000);
    fs::write(
        dir.path().join("r/big.mdc"),
        format!("---\nalwaysApply: true\n---\n{body}"),
    )
    .unwrap();
    let (rules, problems) = load(
        &Gate::new(dir.path(), None),
        &["r".to_owned()],
        Kind::Cursor,
    );
    assert!(problems.is_empty());
    assert!(rules[0].body.len() <= RULE_READ_LIMIT);
    assert_eq!(rules[0].body_total, body.len() as u64);
}

#[test]
fn links_that_leave_the_workspace_are_not_rules() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(
        outside.path().join("secret.mdc"),
        "---\nalwaysApply: true\n---\nTOP SECRET",
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("rules")).unwrap();
    fs::write(
        dir.path().join("rules/ok.mdc"),
        "---\nalwaysApply: true\n---\nok",
    )
    .unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("secret.mdc"),
        dir.path().join("rules/link.mdc"),
    )
    .unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("linked")).unwrap();
    let (rules, _) = load(
        &Gate::new(dir.path(), None),
        &["rules".to_owned(), "linked".to_owned()],
        Kind::Cursor,
    );
    let paths: Vec<&str> = rules.iter().map(|rule| rule.path.as_str()).collect();
    assert_eq!(paths, ["rules/ok.mdc"]);
}

#[test]
fn crlf_and_bom_files_still_parse() {
    let (mode, body) = cursor("\u{feff}---\r\nalwaysApply: true\r\n---\r\nBody\r\n").unwrap();
    assert!(matches!(mode, Mode::Always));
    assert_eq!(body, "Body");
}

#[test]
fn load_reads_only_the_kinds_own_extension_and_reports_bad_files() {
    let dir = tempfile::tempdir().unwrap();
    let rules = dir.path().join(".cursor/rules/frontend");
    fs::create_dir_all(&rules).unwrap();
    fs::write(rules.join("b.mdc"), "---\nalwaysApply: true\n---\nB").unwrap();
    fs::write(
        dir.path().join(".cursor/rules/a.mdc"),
        "---\ndescription: A\n---\nA",
    )
    .unwrap();
    fs::write(dir.path().join(".cursor/rules/plain.md"), "ignored").unwrap();
    fs::write(
        dir.path().join(".cursor/rules/bad.mdc"),
        "---\nnever closed",
    )
    .unwrap();
    let (rules, problems) = load(
        &Gate::new(dir.path(), None),
        &[".cursor/rules".to_owned(), "missing".to_owned()],
        Kind::Cursor,
    );
    let paths: Vec<&str> = rules.iter().map(|rule| rule.path.as_str()).collect();
    assert_eq!(
        paths,
        [".cursor/rules/a.mdc", ".cursor/rules/frontend/b.mdc"]
    );
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].path, ".cursor/rules/bad.mdc");
}

#[test]
fn copilot_load_wants_instructions_md() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join(".github/instructions");
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("ts.instructions.md"),
        "---\napplyTo: \"**/*.ts\"\n---\nTS",
    )
    .unwrap();
    fs::write(root.join("notes.md"), "ignored").unwrap();
    let (rules, problems) = load(
        &Gate::new(dir.path(), None),
        &[".github/instructions".to_owned()],
        Kind::Copilot,
    );
    assert_eq!(rules.len(), 1);
    assert!(problems.is_empty());
    assert!(rules[0].matches("src/a.ts"));
}

#[test]
fn a_non_utf8_rule_is_a_problem() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("r")).unwrap();
    fs::write(dir.path().join("r/x.mdc"), [0xff, 0xfe, b'\n']).unwrap();
    let (rules, problems) = load(
        &Gate::new(dir.path(), None),
        &["r".to_owned()],
        Kind::Cursor,
    );
    assert!(rules.is_empty());
    assert_eq!(problems[0].reason, "not readable text");
}

use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    /// Arbitrary rule text never panics either parser; a successful parse has a
    /// front-matter byte offset on a character boundary and a trimmed body.
    #[test]
    fn parsing_arbitrary_rule_text_neither_panics_nor_splits_a_character(
        bytes in prop::collection::vec(any::<u8>(), 0..256),
        copilot in any::<bool>(),
    ) {
        let text = String::from_utf8_lossy(&bytes);
        let kind = if copilot { Kind::Copilot } else { Kind::Cursor };
        if let Ok((_, body, front)) = parse(&text, kind) {
            prop_assert!(front <= text.len());
            prop_assert!(text.is_char_boundary(front));
            prop_assert_eq!(&body, body.trim());
        }
    }

    /// A simple description-only front matter parses as described and keeps
    /// the description text verbatim.
    #[test]
    fn a_description_only_rule_parses_as_described(
        description in "[a-zA-Z](?:[a-zA-Z0-9_-]| [a-zA-Z0-9_-]){0,25}",
        body in "[a-zA-Z0-9 \\n]{0,40}",
    ) {
        let text = format!("---\ndescription: {description}\n---\n{body}");
        let (mode, parsed_body, front) = parse(&text, Kind::Cursor).expect("valid front matter");
        prop_assert!(matches!(mode, Mode::Described(ref text) if text == &description));
        prop_assert_eq!(parsed_body, body.trim());
        prop_assert!(text.is_char_boundary(front));
    }

    /// Commas outside braces split patterns; inside `{...}` they stay together.
    #[test]
    fn commas_split_patterns_only_outside_braces(
        parts in prop::collection::vec("[a-z][a-z0-9-]{0,8}", 1..=5),
        first in "[a-z]{1,6}",
        second in "[a-z]{1,6}",
    ) {
        let joined = parts.join(",");
        prop_assert_eq!(split_commas(&joined), parts);
        let braced = format!("src/**/*.{{{first},{second}}}");
        prop_assert_eq!(split_commas(&braced), vec![braced.clone()]);
    }

    /// A comment starts only after whitespace outside quotes, and quoting a
    /// value keeps it intact.
    #[test]
    fn comments_and_quotes_keep_the_value_they_do_not_own(
        value in "[a-zA-Z0-9 _-]{0,24}",
        inner in "[a-zA-Z0-9 _,.-]{0,24}",
    ) {
        let plain = format!("{value} # a note");
        prop_assert_eq!(strip_comment(&plain), value.trim_end());
        let quoted = format!("\"{inner}\" # a note");
        let expected = format!("\"{inner}\"");
        prop_assert_eq!(strip_comment(&quoted), expected);
        let double = format!("\"{inner}\"");
        let single = format!("'{inner}'");
        prop_assert_eq!(unquote(&double), inner.as_str());
        prop_assert_eq!(unquote(&single), inner.as_str());
    }
}

#[test]
fn a_claude_rule_applies_to_its_paths_or_always() {
    let mode = |text: &str| parse(text, Kind::Claude).unwrap().0;
    assert!(matches!(mode("Use tabs."), Mode::Always));
    assert!(matches!(
        mode("---\ntitle: x\n---\nUse tabs."),
        Mode::Always
    ));
    for text in [
        "---\npaths: src/**/*.ts, /*.md\n---\n",
        "---\npaths:\n  - \"src/**/*.ts\"\n  - '/*.md'\n---\n",
    ] {
        assert!(matches(text, Kind::Claude, "src/a/b.ts"), "{text}");
        assert!(matches(text, Kind::Claude, "a.md"), "{text}");
        assert!(!matches(text, Kind::Claude, "docs/a.md"), "{text}");
    }
    assert!(matches(
        "---\npaths: \"*.md\"\n---\n",
        Kind::Claude,
        "docs/a.md"
    ));
    let bad = parse("---\npaths: \"src/[a\"\n---\nx", Kind::Claude).unwrap_err();
    assert!(bad.contains("bad pattern"), "{bad}");
}

#[test]
fn the_rules_of_claude_code_are_found_in_subfolders_and_not_behind_a_link_that_leaves() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("out.md"), "out").unwrap();
    let rules = dir.path().join(".claude/rules");
    fs::create_dir_all(rules.join("web")).unwrap();
    fs::write(rules.join("web/ts.md"), "in").unwrap();
    fs::write(rules.join("notes.txt"), "no rule").unwrap();
    std::os::unix::fs::symlink(outside.path().join("out.md"), rules.join("out.md")).unwrap();
    let (rules, problems) = load(
        &Gate::new(dir.path(), None),
        &[".claude/rules".to_owned()],
        Kind::Claude,
    );
    let paths: Vec<&str> = rules.iter().map(|rule| rule.path.as_str()).collect();
    assert_eq!(paths, [".claude/rules/web/ts.md"]);
    assert!(problems.is_empty());
}

#[test]
fn a_rule_that_two_tools_have_is_one() {
    let rule = |path: &str, text: &str, kind| {
        let (mode, body, _) = parse(text, kind).unwrap();
        Rule {
            path: path.to_owned(),
            mode,
            body,
            body_total: 0,
            body_lines: 0,
        }
    };
    let rules = without_copies(vec![
        rule("a.md", "Same.", Kind::Claude),
        rule("b.mdc", "---\nalwaysApply: true\n---\nSame.", Kind::Cursor),
        rule("c.mdc", "---\nglobs: \"*.rs\"\n---\nSame.", Kind::Cursor),
        rule("d.md", "---\npaths: \"*.ts\"\n---\nScoped.", Kind::Claude),
        rule("e.mdc", "---\nglobs: \"*.tsx\"\n---\nScoped.", Kind::Cursor),
        rule("f.mdc", "Same.", Kind::Cursor),
    ]);
    let paths: Vec<&str> = rules.iter().map(|rule| rule.path.as_str()).collect();
    assert_eq!(paths, ["a.md", "d.md", "f.mdc"], "a listed one stays");
    assert!(rules[1].matches("x.ts") && rules[1].matches("x.tsx"));
}

#[test]
fn blank_lines_around_a_rule_are_not_missing_from_it() {
    let dir = tempfile::tempdir().unwrap();
    let text = "---\nalwaysApply: true\n---\n\n# Title\nrule text\n\n";
    fs::write(dir.path().join("a.mdc"), text).unwrap();
    let gate = Gate::new(dir.path(), None);
    let (rules, _) = load(&gate, &[String::new()], Kind::Cursor);
    let rule = &rules[0];
    assert_eq!((rule.body_lines, rule.body_total), (2, 17));
    let limits = files::Limits::default();
    let excerpt = files::cap_of(&rule.body, limits, rule.body_total, rule.body_lines);
    assert!(!excerpt.truncated());
}

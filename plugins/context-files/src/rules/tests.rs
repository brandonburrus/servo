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
    let (rules, problems) = load(dir.path(), &["r".to_owned()], Kind::Cursor);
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
        dir.path(),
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
        dir.path(),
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
        dir.path(),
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
    let (rules, problems) = load(dir.path(), &["r".to_owned()], Kind::Cursor);
    assert!(rules.is_empty());
    assert_eq!(problems[0].reason, "not readable text");
}

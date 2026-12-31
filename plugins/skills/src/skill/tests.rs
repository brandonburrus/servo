use super::*;

fn skill(front: &str, body: &str) -> String {
    format!("---\n{front}\n---\n{body}")
}

fn parsed(text: &str) -> Parsed {
    parse(text, "demo").expect("a valid skill")
}

fn refused(text: &str) -> String {
    parse(text, "demo").expect_err("an invalid skill")
}

#[test]
fn a_minimal_skill_has_a_name_a_description_and_a_body() {
    let got = parsed(&skill(
        "name: demo\ndescription: Does the demo.",
        "# Demo\n\nSteps.\n",
    ));
    assert_eq!(got.name, "demo");
    assert_eq!(got.description, "Does the demo.");
    assert_eq!(got.body, "# Demo\n\nSteps.\n");
}

#[test]
fn optional_and_unknown_fields_are_accepted_and_ignored() {
    let front = "name: demo\ndescription: d\nlicense: MIT\ncompatibility: needs git\n\
                 metadata:\n  author: me\n  version: \"1\"\nallowed-tools: Bash(git:*) Read\n\
                 x-custom: [1, 2]";
    assert_eq!(parsed(&skill(front, "b")).name, "demo");
}

#[test]
fn a_description_may_be_a_block_scalar_and_is_one_line_in_listings() {
    let front = "name: demo\ndescription: >\n  First part\n  second part.";
    let got = parsed(&skill(front, "b"));
    assert_eq!(one_line(&got.description), "First part second part.");
}

#[test]
fn a_byte_order_mark_and_crlf_line_endings_are_tolerated() {
    let text = "\u{feff}---\r\nname: demo\r\ndescription: d\r\n---\r\nBody\r\n";
    let got = parsed(text);
    assert_eq!(got.name, "demo");
    assert_eq!(got.body, "Body\r\n");
}

#[test]
fn leading_blank_lines_are_dropped_from_the_body_and_inner_ones_kept() {
    let got = parsed(&skill(
        "name: demo\ndescription: d",
        "\n  \n\nFirst\n\nSecond\n",
    ));
    assert_eq!(got.body, "First\n\nSecond\n");
}

#[test]
fn a_file_with_no_frontmatter_is_refused() {
    assert!(refused("# just markdown\n").contains("does not open with"));
    assert!(refused("").contains("does not open with"));
}

#[test]
fn an_unclosed_frontmatter_is_refused() {
    assert!(refused("---\nname: demo\ndescription: d\n").contains("not closed"));
}

#[test]
fn a_dashes_line_inside_the_body_is_not_a_second_frontmatter() {
    let got = parsed(&skill("name: demo\ndescription: d", "one\n---\ntwo\n"));
    assert_eq!(got.body, "one\n---\ntwo\n");
}

#[test]
fn empty_frontmatter_names_the_missing_field() {
    assert!(refused("---\n---\nbody").contains("name is missing"));
}

#[test]
fn a_missing_or_blank_description_is_refused() {
    assert!(refused(&skill("name: demo", "b")).contains("description is missing"));
    assert!(refused(&skill("name: demo\ndescription: \"  \"", "b")).contains("description"));
}

#[test]
fn a_description_is_capped_at_1024_characters() {
    let long = "x".repeat(1025);
    assert!(
        refused(&skill(&format!("name: demo\ndescription: {long}"), "b"))
            .contains("longer than 1024")
    );
    let exact = "é".repeat(1024);
    parsed(&skill(&format!("name: demo\ndescription: {exact}"), "b"));
}

#[test]
fn a_name_follows_every_rule_of_the_specification() {
    let cases = [
        ("Demo", "lowercase"),
        ("de_mo", "lowercase"),
        ("démo", "lowercase"),
        ("-demo", "start or end with a hyphen"),
        ("demo-", "start or end with a hyphen"),
        ("de--mo", "consecutive hyphens"),
        ("other", "must match"),
    ];
    for (name, reason) in cases {
        let problem = refused(&skill(&format!("name: {name}\ndescription: d"), "b"));
        assert!(problem.contains(reason), "{name}: {problem}");
    }
}

#[test]
fn a_name_is_capped_at_64_characters() {
    let long = "a".repeat(65);
    let problem =
        parse(&skill(&format!("name: {long}\ndescription: d"), "b"), &long).expect_err("too long");
    assert!(problem.contains("longer than 64"), "{problem}");
    let exact = "a".repeat(64);
    parse(
        &skill(&format!("name: {exact}\ndescription: d"), "b"),
        &exact,
    )
    .unwrap();
}

#[test]
fn a_numeric_name_is_a_valid_name() {
    let got = parse(&skill("name: \"123\"\ndescription: d", "b"), "123").unwrap();
    assert_eq!(got.name, "123");
}

#[test]
fn a_colon_in_a_plain_description_is_quoted_rather_than_refused() {
    let front = "name: demo\ndescription: Use when: the user asks for it";
    let got = parsed(&skill(front, "b"));
    assert_eq!(got.description, "Use when: the user asks for it");
}

#[test]
fn a_quoted_description_with_an_apostrophe_survives_the_retry() {
    let front = "name: demo\ndescription: It's for when: you need it";
    let got = parsed(&skill(front, "b"));
    assert_eq!(got.description, "It's for when: you need it");
}

#[test]
fn yaml_that_stays_broken_is_refused_with_the_parsers_first_line() {
    let problem = refused(&skill("name: demo\ndescription: d\nx: [unclosed", "b"));
    assert!(
        problem.starts_with("the frontmatter is not valid YAML"),
        "{problem}"
    );
    assert!(!problem.contains('\n'), "{problem}");
}

#[test]
fn a_skill_is_invocable_by_both_and_has_no_hint_unless_it_says_otherwise() {
    let got = parsed(&skill("name: demo\ndescription: d", "b"));
    assert!(got.model_invocable);
    assert!(got.user_invocable);
    assert_eq!(got.argument_hint, None);
}

#[test]
fn an_argument_hint_is_read_as_the_text_it_was_written_as() {
    for (written, shown) in [
        ("[issue-number]", "[issue-number]"),
        ("[filename] [format]", "[filename] [format]"),
        ("<id> [--force]", "<id> [--force]"),
        ("\"[quoted]\"", "[quoted]"),
        ("'it''s [x]'", "it's [x]"),
        ("[a, b]", "[a, b]"),
        ("[owner's repo]", "[owner's repo]"),
    ] {
        let got = parsed(&skill(
            &format!("name: demo\ndescription: d\nargument-hint: {written}"),
            "b",
        ));
        assert_eq!(got.argument_hint.as_deref(), Some(shown), "{written}");
    }
}

#[test]
fn an_argument_hint_may_be_a_block_scalar_and_is_one_line() {
    let front = "name: demo\ndescription: d\nargument-hint: >\n  [one]\n  [two]";
    assert_eq!(
        parsed(&skill(front, "b")).argument_hint.as_deref(),
        Some("[one] [two]")
    );
}

#[test]
fn an_empty_argument_hint_is_no_hint() {
    for written in [
        "argument-hint:",
        "argument-hint: ''",
        "argument-hint: \"  \"",
    ] {
        let got = parsed(&skill(
            &format!("name: demo\ndescription: d\n{written}"),
            "b",
        ));
        assert_eq!(got.argument_hint, None, "{written}");
    }
}

#[test]
fn a_long_argument_hint_is_cut_for_the_usage_column() {
    let long = format!("[{}]", "word ".repeat(30));
    let got = parsed(&skill(
        &format!("name: demo\ndescription: d\nargument-hint: {long}"),
        "b",
    ));
    let hint = got.argument_hint.expect("a hint");
    assert!(hint.chars().count() <= 80, "{hint}");
    assert!(hint.ends_with("..."), "{hint}");
    let exact = "x".repeat(80);
    let got = parsed(&skill(
        &format!("name: demo\ndescription: d\nargument-hint: {exact}"),
        "b",
    ));
    assert_eq!(got.argument_hint, Some(exact));
}

#[test]
fn the_two_invocation_fields_are_booleans() {
    let got = parsed(&skill(
        "name: demo\ndescription: d\ndisable-model-invocation: true\nuser-invocable: false",
        "b",
    ));
    assert!(!got.model_invocable);
    assert!(!got.user_invocable);
    let got = parsed(&skill(
        "name: demo\ndescription: d\ndisable-model-invocation: false\nuser-invocable: true",
        "b",
    ));
    assert!(got.model_invocable && got.user_invocable);
}

#[test]
fn a_quoted_boolean_is_the_boolean_and_only_an_absent_field_is_the_default() {
    let got = parsed(&skill(
        "name: demo\ndescription: d\ndisable-model-invocation: \"True\"\nuser-invocable: 'false'",
        "b",
    ));
    assert!(!got.model_invocable);
    assert!(!got.user_invocable);
    let got = parsed(&skill("name: demo\ndescription: d", "b"));
    assert!(got.model_invocable && got.user_invocable);
}

/// A field with nothing after it is not `false`: a skill whose author meant to
/// hold it back from the model would be offered to it.
#[test]
fn an_empty_or_null_invocation_field_refuses_the_skill() {
    for (field, value) in [
        ("disable-model-invocation", ""),
        ("disable-model-invocation", "null"),
        ("disable-model-invocation", "~"),
        ("user-invocable", ""),
        ("user-invocable", "null"),
    ] {
        let problem = refused(&skill(
            &format!("name: demo\ndescription: d\n{field}: {value}"),
            "b",
        ));
        assert_eq!(
            problem,
            format!("{field} must be true or false"),
            "{field}: {value:?}"
        );
    }
}

/// The specification's two optional fields are checked though Servo reads
/// neither.
#[test]
fn compatibility_and_metadata_follow_the_specification() {
    let ok = |extra: &str| parsed(&skill(&format!("name: demo\ndescription: d\n{extra}"), "b"));
    ok("compatibility: Needs git and network access");
    ok(&format!("compatibility: {}", "x".repeat(COMPATIBILITY_MAX)));
    ok("metadata:\n  author: example-org\n  version: 1.0\n  stable: true");
    ok("metadata:");

    let refused_with =
        |extra: &str| refused(&skill(&format!("name: demo\ndescription: d\n{extra}"), "b"));
    assert_eq!(
        refused_with(&format!(
            "compatibility: {}",
            "x".repeat(COMPATIBILITY_MAX + 1)
        )),
        "compatibility is longer than 500 characters"
    );
    assert_eq!(refused_with("compatibility: ''"), "compatibility is empty");
    assert_eq!(
        refused_with("compatibility: [git]"),
        "compatibility must be text"
    );
    for metadata in [
        "metadata: [x]",
        "metadata: text",
        "metadata:\n  nested:\n    a: b",
        "metadata:\n  list: [a, b]",
    ] {
        assert_eq!(
            refused_with(metadata),
            "metadata must be a mapping of names to text",
            "{metadata}"
        );
    }
}

#[test]
fn a_value_that_is_not_true_or_false_refuses_the_skill() {
    for (field, value) in [
        ("disable-model-invocation", "ture"),
        ("disable-model-invocation", "1"),
        ("user-invocable", "maybe"),
        ("user-invocable", "[true]"),
    ] {
        let problem = refused(&skill(
            &format!("name: demo\ndescription: d\n{field}: {value}"),
            "b",
        ));
        assert_eq!(
            problem,
            format!("{field} must be true or false"),
            "{field}: {value}"
        );
    }
}

#[test]
fn a_field_that_must_be_text_refuses_a_list_or_a_mapping() {
    assert_eq!(
        refused(&skill("name: demo\ndescription:\n  - a", "b")),
        "description must be text"
    );
    assert_eq!(
        refused(&skill("name:\n  first: demo\ndescription: d", "b")),
        "name must be text"
    );
}

#[test]
fn frontmatter_that_is_not_a_mapping_is_refused() {
    let problem = refused("---\n- one\n- two\n---\nbody");
    assert!(problem.contains("not valid YAML"), "{problem}");
    assert!(problem.contains("not a mapping"), "{problem}");
}

#[test]
fn an_unquoted_number_is_the_name_it_was_written_as() {
    let got = parse(&skill("name: 123\ndescription: d", "b"), "123").unwrap();
    assert_eq!(got.name, "123");
}

#[test]
fn one_line_collapses_every_run_of_whitespace() {
    assert_eq!(one_line("a  b\n c\t\td "), "a b c d");
}

/// What an approval of a package lists as a skill also loads.
#[test]
fn a_description_may_begin_with_what_yaml_reads_as_something_else() {
    for description in [
        "[beta] Formats it",
        "*new* Formats it",
        "@me: Formats it",
        "{a} b",
    ] {
        let text = skill(&format!("description: {description}"), "Body");
        let got = parse_packaged("demo", &text).expect("a skill");
        assert_eq!(got.description, description);
        let text = skill(&format!("name: demo\ndescription: {description}"), "Body");
        assert_eq!(parsed(&text).description, description);
    }
}

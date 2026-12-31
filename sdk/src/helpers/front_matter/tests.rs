use super::*;

fn of(text: &str) -> (Map<String, Value>, &str) {
    let front = split(text).expect("closed").expect("front matter");
    (front.fields().expect("fields"), front.body)
}

#[test]
fn a_file_is_cut_at_its_marks() {
    assert_eq!(split("# Hello\n---\n"), Ok(None));
    let (fields, body) = of("\u{feff}---\r\nname: a\nn: 3\n---\nBody\n---\n");
    assert_eq!(fields["name"], "a");
    assert_eq!(fields["n"], 3);
    assert_eq!(body, "Body\n---\n");
    assert!(of("---\n---\nx").0.is_empty());
    assert!(of("---\n# only a comment\n---").0.is_empty());
    split("---\nname: a\n").expect_err("not closed");
    let front = split("---\na: 1\nb: 2\n---\nBody").expect("closed");
    assert_eq!(front.expect("front matter").body_line(), 5);
}

#[test]
fn text_for_a_person_is_read_as_it_is_written() {
    for (written, key, read) in [
        (
            "description: Use when: it's late",
            "description",
            "Use when: it's late",
        ),
        (
            "description: [beta] Reviews the diff",
            "description",
            "[beta] Reviews the diff",
        ),
        ("description: [beta]", "description", "[beta]"),
        (
            "argument-hint: [pr] [focus]",
            "argument-hint",
            "[pr] [focus]",
        ),
        ("argument-hint: [issue]", "argument-hint", "[issue]"),
        ("description: \"a: b\"", "description", "a: b"),
        (
            "description: one\n  two\nargument-hint: [a] [b]",
            "description",
            "one two",
        ),
        (
            "x: &d \"text\"\ndescription: *d\nargument-hint: [a] [b]",
            "description",
            "text",
        ),
        ("description: >\n  one\n  two", "description", "one two"),
    ] {
        assert_eq!(
            fields(written).expect(written)[key].as_str().map(str::trim),
            Some(read),
            "{written}"
        );
    }
}

#[test]
fn what_is_no_mapping_says_so() {
    assert!(fields("- a").expect_err("a list").contains("not a mapping"));
    assert!(fields("a: [").expect_err("open").contains("not valid YAML"));
}

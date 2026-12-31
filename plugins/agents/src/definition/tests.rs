use super::*;

/// A definition whose frontmatter has `fields` after a name and a description.
fn with(fields: &str) -> Result<Definition, String> {
    parse(
        &format!("---\nname: helper\ndescription: Helps.\n{fields}\n---\nDo it.\n"),
        Path::new("/agents/helper.md"),
    )
}

fn problem(fields: &str) -> String {
    with(fields).unwrap_err()
}

#[test]
fn the_file_from_the_spec_is_read_whole() {
    let text = "---\n\
                name: code-reviewer\n\
                description: Reviews a diff for bugs. Use after a change is complete.\n\
                model: anthropic/claude-opus-5-6\n\
                effort: high\n\
                read_only: true\n\
                commands: [mcp-github, 'skill*']\n\
                limits: { requests: 40, cost: 1.5 }\n\
                ---\n\n\
                Read the diff first.\n\nReport only problems.\n";
    let read = parse(text, Path::new("/agents/code-reviewer.md")).unwrap();
    assert_eq!(read.name, "code-reviewer");
    assert_eq!(
        read.description,
        "Reviews a diff for bugs. Use after a change is complete."
    );
    assert_eq!(
        read.instructions.as_deref(),
        Some("Read the diff first.\n\nReport only problems.")
    );
    assert_eq!(read.model.as_deref(), Some("anthropic/claude-opus-5-6"));
    assert_eq!(read.effort, Some(ReasoningEffort::parse("high").unwrap()));
    assert!(read.read_only && !read.worktree);
    assert_eq!(
        read.commands,
        Some(vec!["mcp-github".to_owned(), "skill*".to_owned()])
    );
    assert_eq!(read.limits.requests, Some(40));
    assert_eq!(read.limits.cost_micros, Some(1_500_000));
    assert!(read.skills.is_empty());
    assert_eq!(read.path, Path::new("/agents/code-reviewer.md"));
}

/// The hash is of the file's bytes, so it can be checked with `shasum -a 256`.
#[test]
fn the_hash_is_of_the_whole_text() {
    assert_eq!(
        hash("abc").as_str(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn a_file_with_only_the_required_fields_leaves_the_rest_to_the_parent() {
    let read = parse(
        "---\nname: a_1\ndescription: d\n---\n \n",
        Path::new("a.md"),
    )
    .unwrap();
    assert_eq!(read.instructions, None);
    assert_eq!(read.model, None);
    assert_eq!(read.effort, None);
    assert_eq!(read.commands, None);
    assert!(!read.read_only && !read.worktree);
    assert!(read.limits.is_empty());
}

#[test]
fn a_name_outside_the_rules_is_refused() {
    let named = |name: &str| {
        parse(
            &format!("---\nname: {name}\ndescription: d\n---\n"),
            Path::new("a.md"),
        )
    };
    assert!(named(&"a".repeat(64)).is_ok());
    assert_eq!(
        named(&"a".repeat(65)).unwrap_err(),
        "name is longer than 64 characters"
    );
    for bad in ["Code Reviewer", "a.b", "\"a/../b\"", "café"] {
        assert_eq!(
            named(bad).unwrap_err(),
            "name may only use lowercase letters, digits, - and _",
            "{bad}"
        );
    }
    assert_eq!(named("").unwrap_err(), "name is missing or empty");
}

#[test]
fn a_file_without_a_description_or_a_frontmatter_is_refused() {
    let read = |text: &str| parse(text, Path::new("a.md")).unwrap_err();
    assert_eq!(
        read("---\nname: a\n---\n"),
        "description is missing or empty"
    );
    assert_eq!(read("---\n---\n"), "name is missing or empty");
    assert_eq!(
        read("# Agents\n"),
        "the file does not open with a --- frontmatter line"
    );
    assert_eq!(
        read("---\nname: a\n"),
        "the frontmatter is not closed by a --- line"
    );
    assert_eq!(
        read("---\n- a\n---\n"),
        "the frontmatter is not valid YAML: it is not a mapping of fields"
    );
    assert!(
        read("---\nname: a\ncommands: [a\n---\n")
            .starts_with("the frontmatter is not valid YAML: ")
    );
    assert_eq!(
        read("---\nname: a\ndescription:\n- d\n---\n"),
        "description must be text"
    );
}

/// Other tools take a description with a colon in it unquoted, and YAML does not.
#[test]
fn a_description_yaml_would_misread_is_read_as_it_was_written() {
    let text = "---\nname: a\ndescription: Use when: it's done\n---\n";
    assert_eq!(
        parse(text, Path::new("a.md")).unwrap().description,
        "Use when: it's done"
    );
}

#[test]
fn a_worktree_can_be_asked_for_the_way_other_tools_do() {
    assert!(with("worktree: true").unwrap().worktree);
    let isolated = with("isolation: worktree").unwrap();
    assert!(isolated.worktree);
    // Servo's own field is the one that was written for Servo.
    assert!(
        !with("isolation: worktree\nworktree: false")
            .unwrap()
            .worktree
    );
    assert!(!with("isolation: container").unwrap().worktree);
}

#[test]
fn a_turn_limit_becomes_a_request_limit_unless_there_is_one() {
    for key in ["maxTurns", "max_turns", "steps"] {
        let read = with(&format!("{key}: 12")).unwrap();
        assert_eq!(read.limits.requests, Some(12), "{key}");
        assert_eq!(
            problem(&format!("{key}: many")),
            format!("{key} is \"many\", which is not a limit; use a whole number of at least 1")
        );
    }
    let both = with("maxTurns: 12\nlimits: { requests: 3 }").unwrap();
    assert_eq!(both.limits.requests, Some(3));
}

#[test]
fn inheriting_the_model_names_none() {
    assert_eq!(with("model: inherit").unwrap().model, None);
    assert_eq!(with("model:").unwrap().model, None);
    assert_eq!(
        with("model: sonnet").unwrap().model.as_deref(),
        Some("sonnet"),
        "a short name is looked up when the agent starts"
    );
}

#[test]
fn a_field_servo_does_not_have_changes_nothing() {
    let mut read = with("tools: Read, Grep\npermissionMode: plan\ncolor: red").unwrap();
    let plain = with("").unwrap();
    assert_ne!(read.sha256, plain.sha256);
    read.sha256 = plain.sha256.clone();
    assert_eq!(read, plain);
}

#[test]
fn skills_are_a_list_or_one_text_with_commas() {
    for fields in [
        "skills: [review-code, write-docs]",
        "skills:\n  - review-code\n  - ' write-docs '\n  - review-code",
        "skills: review-code, write-docs,",
    ] {
        assert_eq!(
            with(fields).unwrap().skills,
            ["review-code", "write-docs"],
            "{fields}"
        );
    }
    for none in ["skills:", "skills: []", "skills: ''"] {
        assert!(with(none).unwrap().skills.is_empty(), "{none}");
    }
    for bad in ["skills: 3", "skills: [1]", "skills: { a: b }"] {
        assert_eq!(
            problem(bad),
            "skills must be a list of skill names",
            "{bad}"
        );
    }
}

#[test]
fn a_restriction_that_cannot_be_read_is_an_error_and_not_the_default() {
    assert_eq!(
        problem("read_only: ture"),
        "read_only must be true or false"
    );
    assert_eq!(problem("read_only:"), "read_only must be true or false");
    assert_eq!(problem("worktree: 1"), "worktree must be true or false");
    let commands = "commands must be a list of command names, where * stands for any text";
    for bad in [
        "commands: skill",
        "commands:",
        "commands: [1]",
        "commands: ['']",
    ] {
        assert_eq!(problem(bad), commands, "{bad}");
    }
    assert_eq!(
        problem("limits: 5"),
        "limits is 5, which is not an object of limits"
    );
    assert_eq!(
        problem("effort: very high"),
        "reasoning effort very high must be a single token without spaces"
    );
}

#[test]
fn a_pattern_that_takes_names_away_is_refused() {
    assert_eq!(
        problem("commands: ['*', '!agent']"),
        "commands has !agent, but a pattern cannot start with !; name the commands to offer"
    );
    assert_eq!(with("commands: []").unwrap().commands, Some(Vec::new()));
}

#[test]
fn a_file_cannot_ask_for_a_worktree_it_may_not_write() {
    assert_eq!(
        problem("read_only: true\nisolation: worktree"),
        "an agent cannot be read_only and have a worktree"
    );
}

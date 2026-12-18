//! A `SKILL.md` file: its frontmatter, the rules the Agent Skills specification
//! puts on it, and its body.
//!
//! The specification is at <https://agentskills.io/specification>. A file that
//! breaks a rule here is not loaded, and the rule it broke is the reason reported.

use serde_json::{Map, Value};

/// The longest `name` the specification allows.
const NAME_MAX: usize = 64;

/// The longest `description` the specification allows.
const DESCRIPTION_MAX: usize = 1024;

/// The longest `compatibility` the specification allows.
const COMPATIBILITY_MAX: usize = 500;

/// The longest `argument-hint` that is shown whole. It sits in `/help`'s usage
/// column, which has room for a few words and not for a description.
const HINT_MAX: usize = 80;

/// A valid skill file, split into the fields Servo reads and the instructions.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Parsed {
    pub(crate) name: String,
    pub(crate) description: String,
    /// What a person is shown after `/<name>`: `[issue-number]`. Not a rule on
    /// what they may type.
    pub(crate) argument_hint: Option<String>,
    /// False when `disable-model-invocation` is true: only a person runs it.
    pub(crate) model_invocable: bool,
    /// False when `user-invocable` is false: only the model loads it.
    pub(crate) user_invocable: bool,
    /// The text after the frontmatter, without its leading blank lines.
    pub(crate) body: String,
}

/// Read a skill file whose directory is called `dir_name`.
///
/// The problem is a phrase that completes "this skill was skipped: ...".
pub(crate) fn parse(text: &str, dir_name: &str) -> Result<Parsed, String> {
    let (yaml, body) = split(text)?;
    let front = frontmatter(yaml)?;

    let name = text_field(&front, "name")?.unwrap_or_default();
    check_name(&name, dir_name)?;

    let description = text_field(&front, "description")?.unwrap_or_default();
    if description.is_empty() {
        return Err("`description` is missing or empty".to_owned());
    }
    if description.chars().count() > DESCRIPTION_MAX {
        return Err(format!(
            "`description` is longer than {DESCRIPTION_MAX} characters"
        ));
    }

    // Fields Servo does not read are still checked against the specification: a
    // skill that breaks a rule is skipped for it, not quietly loaded.
    if let Some(compatibility) = text_field(&front, "compatibility")? {
        if compatibility.is_empty() {
            return Err("`compatibility` is empty".to_owned());
        }
        if compatibility.chars().count() > COMPATIBILITY_MAX {
            return Err(format!(
                "`compatibility` is longer than {COMPATIBILITY_MAX} characters"
            ));
        }
    }
    check_metadata(&front)?;

    let argument_hint = text_field(&front, "argument-hint")?
        .map(|hint| one_line(&hint))
        .filter(|hint| !hint.is_empty())
        .map(|hint| cut(&hint, HINT_MAX));
    let model_invocable = !flag(&front, "disable-model-invocation", false)?;
    let user_invocable = flag(&front, "user-invocable", true)?;

    Ok(Parsed {
        name,
        description,
        argument_hint,
        model_invocable,
        user_invocable,
        body: without_leading_blank_lines(body).to_owned(),
    })
}

/// `text` cut to `max` characters, with `...` where it was cut.
fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let kept: String = text.chars().take(max - 3).collect();
    format!("{}...", kept.trim_end())
}

/// A field that holds text, trimmed. A number or a boolean is the text it was
/// written as, so `name: 123` is the name `123`; a list or a mapping is an error.
fn text_field(front: &Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match front.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.trim().to_owned())),
        Some(Value::Number(number)) => Ok(Some(number.to_string())),
        Some(Value::Bool(value)) => Ok(Some(value.to_string())),
        Some(_) => Err(format!("`{key}` must be text")),
    }
}

/// `metadata` is a mapping from names to text that Servo never reads. A list, or a
/// value that is itself a list or a mapping, breaks the rule; a number or a
/// boolean is the text it was written as, the way `version: 1.0` is written.
fn check_metadata(front: &Map<String, Value>) -> Result<(), String> {
    match front.get("metadata") {
        None | Some(Value::Null) => Ok(()),
        Some(Value::Object(entries))
            if entries.values().all(|value| {
                matches!(value, Value::String(_) | Value::Number(_) | Value::Bool(_))
            }) =>
        {
            Ok(())
        }
        Some(_) => Err("`metadata` must be a mapping of names to text".to_owned()),
    }
}

/// A field that is true or false, and the default only when it is absent. A value
/// that is anything else, an empty one included, is an error rather than the
/// default: `disable-model-invocation: ture`, or the same with nothing after it,
/// that quietly let the model invoke a skill its author meant to hold back would
/// be the worse mistake.
fn flag(front: &Map<String, Value>, key: &str, default: bool) -> Result<bool, String> {
    match front.get(key) {
        None => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(Value::String(text)) if text.trim().eq_ignore_ascii_case("true") => Ok(true),
        Some(Value::String(text)) if text.trim().eq_ignore_ascii_case("false") => Ok(false),
        Some(_) => Err(format!("`{key}` must be true or false")),
    }
}

/// A description as one line, which is what an index or a listing has room for.
pub(crate) fn one_line(description: &str) -> String {
    description.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The text between the opening `---` line and the next one, and what follows.
fn split(text: &str) -> Result<(&str, &str), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    let opening = lines.next().unwrap_or_default();
    if opening.trim_end() != "---" {
        return Err("the file does not open with a `---` frontmatter line".to_owned());
    }
    let start = opening.len();
    let mut offset = start;
    for line in lines {
        if line.trim_end() == "---" {
            return Ok((&text[start..offset], &text[offset + line.len()..]));
        }
        offset += line.len();
    }
    Err("the frontmatter is not closed by a `---` line".to_owned())
}

fn frontmatter(yaml: &str) -> Result<Map<String, Value>, String> {
    let yaml = literal_hint(yaml);
    match read(&yaml) {
        Ok(front) => Ok(front),
        Err(problem) => {
            // An unquoted value with a colon in it is not YAML, and is the commonest
            // way a skill written for a more forgiving client fails: "Use when: ...".
            // Quoting the two fields this reads as text and trying once more loads it
            // without loosening anything else.
            if let Some(requoted) = requote(&yaml)
                && let Ok(front) = read(&requoted)
            {
                return Ok(front);
            }
            Err(format!("the frontmatter is not valid YAML: {problem}"))
        }
    }
}

/// The frontmatter as a mapping. Nothing at all is an empty one.
fn read(yaml: &str) -> Result<Map<String, Value>, String> {
    if yaml.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_saphyr::from_str::<Value>(yaml) {
        Ok(Value::Object(front)) => Ok(front),
        Ok(Value::Null) => Ok(Map::new()),
        Ok(_) => Err("it is not a mapping of fields".to_owned()),
        Err(error) => Err(first_line(&error.to_string()).to_owned()),
    }
}

/// The frontmatter with a plain `argument-hint:` value made a quoted string.
///
/// The hint is text for a person, and the way it is usually written is not text
/// to YAML: `[issue-number]` is a list, and `[filename] [format]` is not valid.
/// Reading the value as written is what the author meant, so it is quoted before
/// the parse and never depends on the retry. A value already quoted, or written as
/// a block scalar, is left alone.
fn literal_hint(yaml: &str) -> String {
    yaml.lines()
        .map(|line| {
            let Some(value) = line.strip_prefix("argument-hint:") else {
                return line.to_owned();
            };
            let value = value.trim();
            if value.is_empty() || value.starts_with(['"', '\'', '|', '>']) {
                return line.to_owned();
            }
            format!("argument-hint: '{}'", value.replace('\'', "''"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The frontmatter with each plain `name:` or `description:` value that YAML would
/// misread put in single quotes, or `None` when there is nothing to change.
fn requote(yaml: &str) -> Option<String> {
    let mut changed = false;
    let lines: Vec<String> = yaml
        .lines()
        .map(|line| {
            for key in ["name", "description"] {
                let Some(value) = line
                    .strip_prefix(key)
                    .and_then(|rest| rest.strip_prefix(':'))
                else {
                    continue;
                };
                let value = value.trim();
                let plain =
                    !value.is_empty() && !value.starts_with(|c: char| "\"'>|[{&*!%@`#".contains(c));
                let ambiguous =
                    value.contains(": ") || value.contains(" #") || value.ends_with(':');
                if plain && ambiguous {
                    changed = true;
                    return format!("{key}: '{}'", value.replace('\'', "''"));
                }
            }
            line.to_owned()
        })
        .collect();
    changed.then(|| lines.join("\n"))
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or(text).trim()
}

fn check_name(name: &str, dir_name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("`name` is missing or empty".to_owned());
    }
    if name.chars().count() > NAME_MAX {
        return Err(format!("`name` is longer than {NAME_MAX} characters"));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err("`name` may only use lowercase letters, digits, and hyphens".to_owned());
    }
    if name.starts_with('-') || name.ends_with('-') {
        return Err("`name` may not start or end with a hyphen".to_owned());
    }
    if name.contains("--") {
        return Err("`name` may not contain consecutive hyphens".to_owned());
    }
    if name != dir_name {
        return Err(format!(
            "`name` is `{name}` but its directory is `{dir_name}`; they must match"
        ));
    }
    Ok(())
}

fn without_leading_blank_lines(body: &str) -> &str {
    let mut rest = body;
    while let Some(end) = rest.find('\n') {
        if !rest[..end].trim().is_empty() {
            break;
        }
        rest = &rest[end + 1..];
    }
    rest
}

#[cfg(test)]
mod tests {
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
        assert!(refused("---\n---\nbody").contains("`name` is missing"));
    }

    #[test]
    fn a_missing_or_blank_description_is_refused() {
        assert!(refused(&skill("name: demo", "b")).contains("`description` is missing"));
        assert!(refused(&skill("name: demo\ndescription: \"  \"", "b")).contains("`description`"));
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
        let problem = parse(&skill(&format!("name: {long}\ndescription: d"), "b"), &long)
            .expect_err("too long");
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
        let problem = refused(&skill("name: demo\ndescription: [unclosed", "b"));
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
                format!("`{field}` must be true or false"),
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
            "`compatibility` is longer than 500 characters"
        );
        assert_eq!(
            refused_with("compatibility: ''"),
            "`compatibility` is empty"
        );
        assert_eq!(
            refused_with("compatibility: [git]"),
            "`compatibility` must be text"
        );
        for metadata in [
            "metadata: [x]",
            "metadata: text",
            "metadata:\n  nested:\n    a: b",
            "metadata:\n  list: [a, b]",
        ] {
            assert_eq!(
                refused_with(metadata),
                "`metadata` must be a mapping of names to text",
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
                format!("`{field}` must be true or false"),
                "{field}: {value}"
            );
        }
    }

    #[test]
    fn a_field_that_must_be_text_refuses_a_list_or_a_mapping() {
        assert_eq!(
            refused(&skill("name: demo\ndescription: [a, b]", "b")),
            "`description` must be text"
        );
        assert_eq!(
            refused(&skill("name:\n  first: demo\ndescription: d", "b")),
            "`name` must be text"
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

    #[test]
    fn requote_leaves_a_clean_frontmatter_alone() {
        assert_eq!(requote("name: demo\ndescription: plain text"), None);
        assert_eq!(requote("name: demo\ndescription: \"a: b\""), None);
    }
}

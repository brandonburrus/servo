//! A `SKILL.md` file: its frontmatter, the rules the Agent Skills specification
//! puts on it, and its body.
//!
//! The specification is at <https://agentskills.io/specification>. A file that
//! breaks a rule here is not loaded, and the rule it broke is the reason reported.

use serde::Deserialize;

/// The longest `name` the specification allows.
const NAME_MAX: usize = 64;

/// The longest `description` the specification allows.
const DESCRIPTION_MAX: usize = 1024;

/// A valid skill file, split into the fields Servo reads and the instructions.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Parsed {
    pub(crate) name: String,
    pub(crate) description: String,
    /// The text after the frontmatter, without its leading blank lines.
    pub(crate) body: String,
}

/// The two required fields. Everything else a skill may carry is ignored: it is
/// either optional in the specification or a client's own extension.
#[derive(Debug, Default, Deserialize)]
struct Frontmatter {
    name: Option<String>,
    description: Option<String>,
}

/// Read a skill file whose directory is called `dir_name`.
///
/// The problem is a phrase that completes "this skill was skipped: ...".
pub(crate) fn parse(text: &str, dir_name: &str) -> Result<Parsed, String> {
    let (yaml, body) = split(text)?;
    let front = frontmatter(yaml)?;

    let name = front
        .name
        .map(|name| name.trim().to_owned())
        .unwrap_or_default();
    check_name(&name, dir_name)?;

    let description = front
        .description
        .map(|description| description.trim().to_owned())
        .unwrap_or_default();
    if description.is_empty() {
        return Err("`description` is missing or empty".to_owned());
    }
    if description.chars().count() > DESCRIPTION_MAX {
        return Err(format!(
            "`description` is longer than {DESCRIPTION_MAX} characters"
        ));
    }

    Ok(Parsed {
        name,
        description,
        body: without_leading_blank_lines(body).to_owned(),
    })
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

fn frontmatter(yaml: &str) -> Result<Frontmatter, String> {
    if yaml.trim().is_empty() {
        return Ok(Frontmatter::default());
    }
    match serde_saphyr::from_str::<Frontmatter>(yaml) {
        Ok(front) => Ok(front),
        Err(error) => {
            // An unquoted value with a colon in it is not YAML, and is the commonest
            // way a skill written for a more forgiving client fails: "Use when: ...".
            // Quoting the two fields this reads and trying once more loads it
            // without loosening anything else.
            if let Some(requoted) = requote(yaml)
                && let Ok(front) = serde_saphyr::from_str::<Frontmatter>(&requoted)
            {
                return Ok(front);
            }
            Err(format!(
                "the frontmatter is not valid YAML: {}",
                first_line(&error.to_string())
            ))
        }
    }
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
    fn one_line_collapses_every_run_of_whitespace() {
        assert_eq!(one_line("a  b\n c\t\td "), "a b c d");
    }

    #[test]
    fn requote_leaves_a_clean_frontmatter_alone() {
        assert_eq!(requote("name: demo\ndescription: plain text"), None);
        assert_eq!(requote("name: demo\ndescription: \"a: b\""), None);
    }
}

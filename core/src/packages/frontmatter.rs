//! The YAML at the top of a skill, an agent, or a command of a package.
//!
//! Only what the approval shows is read here: names and descriptions. The plugin that loads
//! the file reads the rest by its own rules.

use serde_json::{Map, Value};

/// The fields at the top of `text`, and what follows them. A file that does not start with
/// `---` has none.
///
/// The problem completes "`path` was skipped: ...".
pub(super) fn split(text: &str) -> Result<(Map<String, Value>, &str), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    let opening = lines.next().unwrap_or_default();
    if opening.trim_end() != "---" {
        return Ok((Map::new(), text));
    }
    let start = opening.len();
    let mut end = start;
    for line in lines {
        if line.trim_end() == "---" {
            return Ok((fields(&text[start..end])?, &text[end + line.len()..]));
        }
        end += line.len();
    }
    Err("the frontmatter is not closed by a --- line".to_owned())
}

fn fields(yaml: &str) -> Result<Map<String, Value>, String> {
    read(yaml).or_else(|problem| {
        // Other agents take `description: Use when: ...` and `argument-hint: [a] [b]` as
        // they are written, and YAML does not.
        read(&quoted(yaml)).map_err(|_| format!("the frontmatter is not valid YAML: {problem}"))
    })
}

fn read(yaml: &str) -> Result<Map<String, Value>, String> {
    if yaml.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_saphyr::from_str::<Value>(yaml) {
        Ok(Value::Object(fields)) => Ok(fields),
        Ok(Value::Null) => Ok(Map::new()),
        Ok(_) => Err("it is not a mapping of fields".to_owned()),
        Err(error) => {
            let text = error.to_string();
            Err(text.lines().next().unwrap_or_default().trim().to_owned())
        }
    }
}

/// `yaml` with every plain value on one line of the fields that are text put in quotes.
fn quoted(yaml: &str) -> String {
    let lines = yaml.lines().map(|line| {
        for key in ["name", "description", "argument-hint"] {
            let value = line
                .strip_prefix(key)
                .and_then(|rest| rest.strip_prefix(':'));
            let Some(value) = value.map(str::trim) else {
                continue;
            };
            if !value.is_empty() && !value.starts_with(['"', '\'', '|', '>']) {
                return format!("{key}: '{}'", value.replace('\'', "''"));
            }
        }
        line.to_owned()
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// A field as one line of text. A number or a boolean is the text it was written as, and a
/// list is what `argument-hint: [issue]` comes to.
pub(super) fn text(fields: &Map<String, Value>, key: &str) -> Option<String> {
    let text = match fields.get(key)? {
        Value::String(text) => text.clone(),
        value @ (Value::Number(_) | Value::Bool(_)) => value.to_string(),
        Value::Array(entries) => {
            let entries: Vec<&str> = entries.iter().filter_map(Value::as_str).collect();
            format!("[{}]", entries.join(", "))
        }
        _ => return None,
    };
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!line.is_empty()).then_some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_without_frontmatter_is_all_text() {
        let (fields, body) = split("# Hello\n---\n").unwrap();
        assert!(fields.is_empty());
        assert_eq!(body, "# Hello\n---\n");
    }

    #[test]
    fn fields_and_text_are_told_apart() {
        let (fields, body) = split("\u{feff}---\nname: a\nn: 3\n---\nBody\n").unwrap();
        assert_eq!(text(&fields, "name").as_deref(), Some("a"));
        assert_eq!(text(&fields, "n").as_deref(), Some("3"));
        assert_eq!(text(&fields, "missing"), None);
        assert_eq!(body, "Body\n");
        assert!(split("---\n---\nx").unwrap().0.is_empty());
        assert!(split("---\n# only a comment\n---\nx").unwrap().0.is_empty());
    }

    #[test]
    fn what_other_agents_write_unquoted_is_read() {
        let source = "---\ndescription: Use when: it's late\nargument-hint: [a] [b]\n---\n";
        let (fields, _) = split(source).unwrap();
        assert_eq!(
            text(&fields, "description").as_deref(),
            Some("Use when: it's late")
        );
        assert_eq!(text(&fields, "argument-hint").as_deref(), Some("[a] [b]"));
        let (fields, _) = split("---\nargument-hint: [issue, name]\n---\n").unwrap();
        assert_eq!(
            text(&fields, "argument-hint").as_deref(),
            Some("[issue, name]")
        );
    }

    #[test]
    fn broken_frontmatter_says_so() {
        assert!(split("---\nname: a\n").unwrap_err().contains("not closed"));
        assert!(
            split("---\n- a\n---\n")
                .unwrap_err()
                .contains("not a mapping")
        );
        assert!(
            split("---\na: [\n---\n")
                .unwrap_err()
                .contains("not valid YAML")
        );
    }
}

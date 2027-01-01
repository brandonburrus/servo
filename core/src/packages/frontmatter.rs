//! The YAML at the top of a skill, an agent, or a command of a package.
//!
//! Only what the approval shows is read here: names and descriptions. The plugin that loads
//! the file reads it with the same reader.

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::helpers::front_matter;

/// The fields at the top of `text`. A file that does not start with `---` has none.
///
/// The problem completes "`path` was skipped: ...".
pub(super) fn fields(text: &str) -> Result<Map<String, Value>, String> {
    let fields = match front_matter::split(text)? {
        Some(top) => top.fields()?,
        None => return Ok(Map::new()),
    };
    // The plugin that loads the file takes nothing else for them, so what is approved would
    // never load.
    for key in ["name", "description", "argument-hint"] {
        if matches!(fields.get(key), Some(Value::Array(_) | Value::Object(_))) {
            return Err(format!("{key} must be text"));
        }
    }
    Ok(fields)
}

/// A field as one line of text. A number or a boolean is the text it was written as.
pub(super) fn text(fields: &Map<String, Value>, key: &str) -> Option<String> {
    let text = match fields.get(key)? {
        Value::String(text) => text.clone(),
        value @ (Value::Number(_) | Value::Bool(_)) => value.to_string(),
        _ => return None,
    };
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!line.is_empty()).then_some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(source: &str, key: &str) -> Option<String> {
        text(&fields(source).unwrap(), key)
    }

    #[test]
    fn what_other_agents_write_unquoted_is_read() {
        assert!(fields("# Hello\n---\n").unwrap().is_empty());
        let source = "---\ndescription: Use when: it's late\nargument-hint: [a] [b]\n---\n";
        assert_eq!(
            shown(source, "description").as_deref(),
            Some("Use when: it's late")
        );
        assert_eq!(shown(source, "argument-hint").as_deref(), Some("[a] [b]"));
        let source = "---\ndescription: [beta] Reviews\nname: 3\n---\n";
        assert_eq!(
            shown(source, "description").as_deref(),
            Some("[beta] Reviews")
        );
        assert_eq!(shown(source, "name").as_deref(), Some("3"));
    }

    /// The approval shows the text that the model gets, also when another field does not read
    /// as it is written.
    #[test]
    fn a_value_that_stands_for_another_is_the_other() {
        let source = "---\nother: &d \"the text\"\ndescription: *d\nargument-hint: [a] [b]\n---\n";
        assert_eq!(shown(source, "description").as_deref(), Some("the text"));
    }

    #[test]
    fn a_description_of_several_lines_is_read_beside_a_hint() {
        let source = "---\ndescription: One\n  two\nargument-hint: [a] [b]\n---\n";
        assert_eq!(shown(source, "description").as_deref(), Some("One two"));
    }

    #[test]
    fn what_no_plugin_would_load_is_refused() {
        let problem = fields("---\ndescription:\n  - a\n---\n").unwrap_err();
        assert_eq!(problem, "description must be text");
        assert!(fields("---\nname: a\n").unwrap_err().contains("not closed"));
        assert!(
            fields("---\na: [\n---\n")
                .unwrap_err()
                .contains("not valid YAML")
        );
    }
}

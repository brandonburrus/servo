//! Small readings of text that every part of the format shares.

pub(crate) use servo_agent_plugin_sdk::nearest;

/// The longest heading, and the longest fixed choice is shorter still.
pub(crate) const HEADING_MAX: usize = 60;

/// Whether `name` can be an input, a result, a field, or an entry: a lowercase letter, then
/// lowercase letters, digits, and `_`.
pub(crate) fn is_name(name: &str) -> bool {
    name.starts_with(|first: char| first.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Whether `heading` can name a step.
pub(crate) fn is_heading(heading: &str) -> bool {
    !heading.is_empty()
        && heading.chars().count() <= HEADING_MAX
        && heading
            .chars()
            .all(|c| c.is_alphanumeric() || c == ' ' || c == '-')
}

/// `text` at its commas, but for those in parentheses, with each part trimmed.
///
/// `None` when a parenthesis has no partner.
pub(crate) fn listed(text: &str) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    let (mut depth, mut from) = (0usize, 0);
    for (at, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.checked_sub(1)?,
            ',' if depth == 0 => {
                parts.push(text[from..at].trim());
                from = at + 1;
            }
            _ => {}
        }
    }
    parts.push(text[from..].trim());
    (depth == 0).then_some(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_not_cut_inside_parentheses() {
        assert_eq!(
            listed("title, risk (one of low, high), note"),
            Some(vec!["title", "risk (one of low, high)", "note"])
        );
        assert_eq!(listed("risk (one of low"), None);
        assert_eq!(listed("low)"), None);
    }

    #[test]
    fn names_and_headings_have_their_own_letters() {
        assert!(is_name("start_from2"));
        assert!(!is_name("2nd") && !is_name("Score") && !is_name(""));
        assert!(is_heading("Check claims-2") && is_heading("Prüfen"));
        assert!(!is_heading("Build.it") && !is_heading(&"a".repeat(61)) && !is_heading(""));
    }
}

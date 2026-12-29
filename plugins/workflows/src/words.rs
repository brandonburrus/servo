//! Small readings of text that every part of the format shares.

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

/// The one of `known` that `word` was most likely meant to be.
pub(crate) fn nearest<'a>(word: &str, known: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let word = word.to_lowercase();
    known
        .into_iter()
        .map(|name| (distance(&word, &name.to_lowercase()), name))
        .min_by_key(|(far, _)| *far)
        .filter(|(far, name)| *far <= (name.chars().count() / 3).max(1))
        .map(|(_, name)| name)
}

/// How many letters have to change for `a` to become `b`.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, from) in a.chars().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, to) in b.iter().enumerate() {
            let changed = corner + usize::from(from != *to);
            corner = row[j + 1];
            row[j + 1] = changed.min(corner + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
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
    fn the_nearest_word_is_offered_only_when_it_is_near() {
        let known = ["read only", "repeat", "retry"];
        assert_eq!(nearest("readonly", known), Some("read only"));
        assert_eq!(nearest("Repeat", known), Some("repeat"));
        assert_eq!(nearest("temperature", known), None);
    }

    #[test]
    fn names_and_headings_have_their_own_letters() {
        assert!(is_name("start_from2"));
        assert!(!is_name("2nd") && !is_name("Score") && !is_name(""));
        assert!(is_heading("Check claims-2") && is_heading("Prüfen"));
        assert!(!is_heading("Build.it") && !is_heading(&"a".repeat(61)) && !is_heading(""));
    }
}

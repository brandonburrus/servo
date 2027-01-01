//! Saying one thing once: a warning that holds for many items names them all in one line.
//!
//! Only what is the same is folded. Two items with different problems stay two warnings, so
//! that neither hides the other.

use std::fmt::Display;

/// `names` as they stand in a sentence: `a`, `a and b`, or `a, b, and c`.
#[must_use]
pub fn joined<S: Display>(names: &[S]) -> String {
    match names {
        [] => String::new(),
        [only] => only.to_string(),
        [first, second] => format!("{first} and {second}"),
        [most @ .., last] => {
            let most: Vec<String> = most.iter().map(S::to_string).collect();
            format!("{}, and {last}", most.join(", "))
        }
    }
}

/// `items` put together by what is said of each, in the order each thing is first said.
#[must_use]
pub fn grouped<T, K: PartialEq>(items: impl IntoIterator<Item = (T, K)>) -> Vec<(Vec<T>, K)> {
    let mut groups: Vec<(Vec<T>, K)> = Vec::new();
    for (item, said) in items {
        match groups.iter_mut().find(|(_, known)| *known == said) {
            Some((held, _)) => held.push(item),
            None => groups.push((vec![item], said)),
        }
    }
    groups
}

/// `text` on one line, with at most `most` words and `...` where it was cut.
#[must_use]
pub fn brief(text: &str, most: usize) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    match words.get(..most) {
        Some(kept) if words.len() > most => format!("{}...", kept.join(" ")),
        _ => words.join(" "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_text_is_cut_after_a_word() {
        assert_eq!(brief(" one\n two ", 2), "one two");
        assert_eq!(brief("one two three", 2), "one two...");
    }

    #[test]
    fn names_read_as_a_sentence_has_them() {
        assert_eq!(joined::<&str>(&[]), "");
        assert_eq!(joined(&["a"]), "a");
        assert_eq!(joined(&["a", "b"]), "a and b");
        assert_eq!(joined(&["a", "b", "c"]), "a, b, and c");
    }

    #[test]
    fn only_what_is_said_the_same_goes_together() {
        let groups = grouped([("a", "gone"), ("b", "locked"), ("c", "gone")]);
        assert_eq!(groups, [(vec!["a", "c"], "gone"), (vec!["b"], "locked")]);
    }
}

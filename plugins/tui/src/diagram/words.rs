//! Words that say how something went, or what a request does, in the text beside the
//! lines of a diagram.
//!
//! A name inside of a node has the tone of its kind, so it is left alone, and so are the
//! members of a class. `valid` is the name of a field there, and not good news.

use super::Part;

/// What a request does. They count in capitals only: `delete` is a word like any other.
const REQUESTS: [(&str, Part); 11] = [
    ("GET", Part::Info),
    ("HEAD", Part::Info),
    ("OPTIONS", Part::Info),
    ("SELECT", Part::Info),
    ("POST", Part::Good),
    ("INSERT", Part::Good),
    ("PUT", Part::Caution),
    ("PATCH", Part::Caution),
    ("UPDATE", Part::Caution),
    ("DELETE", Part::Bad),
    ("DROP", Part::Bad),
];

const GOOD: [&str; 29] = [
    "accept",
    "accepted",
    "allow",
    "allowed",
    "approve",
    "approved",
    "authenticated",
    "authorized",
    "available",
    "complete",
    "completed",
    "correct",
    "granted",
    "healthy",
    "ok",
    "pass",
    "passed",
    "passes",
    "ready",
    "resolved",
    "succeed",
    "succeeded",
    "succeeds",
    "success",
    "successful",
    "valid",
    "validated",
    "verified",
    "yes",
];

const BAD: [&str; 33] = [
    "abort",
    "aborted",
    "blocked",
    "broken",
    "conflict",
    "crash",
    "crashed",
    "declined",
    "denied",
    "deny",
    "error",
    "errors",
    "exception",
    "expired",
    "fail",
    "failed",
    "fails",
    "failure",
    "forbidden",
    "incorrect",
    "invalid",
    "missing",
    "no",
    "refused",
    "reject",
    "rejected",
    "rejects",
    "timeout",
    "unauthenticated",
    "unauthorized",
    "unavailable",
    "unhealthy",
    "wrong",
];

const CAUTION: [&str; 10] = [
    "deprecated",
    "pending",
    "retries",
    "retry",
    "retrying",
    "skip",
    "skipped",
    "slow",
    "warning",
    "warnings",
];

/// The answers of HTTP that are written out in diagrams. Any other number is a number.
const ANSWERS: [u16; 38] = [
    200, 201, 202, 204, 206, 301, 302, 303, 304, 307, 308, 400, 401, 402, 403, 404, 405, 406, 408,
    409, 410, 412, 413, 415, 418, 422, 423, 425, 428, 429, 431, 451, 500, 501, 502, 503, 504, 511,
];

/// The words of `text` that have a tone of their own, as the places of their first
/// character and of the one after their last.
pub(super) fn toned(text: &[char]) -> Vec<(usize, usize, Part)> {
    let mut words: Vec<(usize, usize, String)> = Vec::new();
    let mut start = None;
    for (at, glyph) in text.iter().chain(&[' ']).enumerate() {
        // `error_code`, `is-valid` and `user.valid` are names and not words.
        let is_part = glyph.is_alphanumeric() || matches!(glyph, '_' | '-' | '.' | '/' | '\'');
        match (is_part, start) {
            (true, None) => start = Some(at),
            (false, Some(from)) => {
                let word: String = text[from..at].iter().collect();
                let plain = word.trim_end_matches('.');
                let end = from + plain.chars().count();
                words.push((from, end, plain.to_owned()));
                start = None;
            }
            _ => {}
        }
    }
    let count = words.len();
    let word = |at: usize| words.get(at).map(|(_, _, word)| word.as_str());
    (0..count)
        .filter_map(|at| {
            let before = at.checked_sub(1).and_then(word);
            let part = tone_of(word(at)?, before, word(at + 1), count)?;
            Some((words[at].0, words[at].1, part))
        })
        .collect()
}

fn tone_of(word: &str, before: Option<&str>, after: Option<&str>, count: usize) -> Option<Part> {
    if let Some((_, part)) = REQUESTS.iter().find(|(request, _)| *request == word) {
        return Some(*part);
    }
    if let Ok(answer) = word.parse::<u16>() {
        // `200 OK` and `404 not found` are answers, and `200 users` is a count.
        let is_said = after.is_none_or(|after| {
            after == "not"
                || after.starts_with(char::is_uppercase)
                || !after.starts_with(char::is_alphanumeric)
        });
        return (is_said && ANSWERS.contains(&answer)).then_some(match answer {
            200..300 => Part::Good,
            300..400 => Part::Info,
            400..500 => Part::Caution,
            _ => Part::Bad,
        });
    }
    let lower = word.to_lowercase();
    let is_not = before.is_some_and(|before| {
        let before = before.to_lowercase();
        matches!(before.as_str(), "not" | "no" | "never" | "without") || before.ends_with("n't")
    });
    let part = if GOOD.contains(&lower.as_str()) {
        Part::Good
    } else if BAD.contains(&lower.as_str()) {
        Part::Bad
    } else {
        return CAUTION.contains(&lower.as_str()).then_some(Part::Caution);
    };
    // `no` is an answer by itself, and only says something about the next word otherwise.
    if matches!(lower.as_str(), "yes" | "no") && count > 1 {
        return None;
    }
    Some(match (part, is_not) {
        (Part::Good, true) => Part::Bad,
        (Part::Bad, true) => Part::Good,
        (part, _) => part,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tones(text: &str) -> Vec<(String, Part)> {
        let glyphs: Vec<char> = text.chars().collect();
        let words = toned(&glyphs).into_iter();
        words
            .map(|(from, to, part)| (glyphs[from..to].iter().collect(), part))
            .collect()
    }

    fn has(text: &str, expected: &[(&str, Part)]) {
        let expected: Vec<(String, Part)> = expected
            .iter()
            .map(|(word, part)| ((*word).to_owned(), *part))
            .collect();
        assert_eq!(tones(text), expected, "{text}");
    }

    #[test]
    fn an_outcome_has_the_tone_of_how_it_went() {
        has("alt [valid]", &[("valid", Part::Good)]);
        has("[Invalid token]", &[("Invalid", Part::Bad)]);
        has("Yes", &[("Yes", Part::Good)]);
        has("No", &[("No", Part::Bad)]);
        has("then retry.", &[("retry", Part::Caution)]);
        has("no change", &[]);
    }

    #[test]
    fn a_word_before_it_turns_an_outcome_round() {
        has("not valid", &[("valid", Part::Bad)]);
        has("isn't ready", &[("ready", Part::Bad)]);
        has("no errors", &[("errors", Part::Good)]);
    }

    #[test]
    fn a_request_counts_in_capitals_only() {
        has("POST /login", &[("POST", Part::Good)]);
        has("GET /delete", &[("GET", Part::Info)]);
        has("DELETE FROM users", &[("DELETE", Part::Bad)]);
        has("get the post", &[]);
    }

    #[test]
    fn an_answer_is_told_from_a_count() {
        has("200 OK", &[("200", Part::Good), ("OK", Part::Good)]);
        has("404 not found", &[("404", Part::Caution)]);
        has("302", &[("302", Part::Info)]);
        has("HTTP 503", &[("503", Part::Bad)]);
        has("200 users", &[]);
        has("250", &[]);
    }

    #[test]
    fn a_word_inside_of_a_name_is_left_alone() {
        has("error_code is-valid /error a.valid", &[]);
    }
}

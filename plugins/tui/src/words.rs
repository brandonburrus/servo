//! The words a person searches for, and where they are in a text.
//!
//! The host finds what was said. This is for what is on screen already: the titles, which
//! are filtered with each letter, and the words to mark in what was found.

use std::ops::Range;

use ratatui::style::Style;
use ratatui::text::Span;

/// Words that all have to be there, in any order and in any case, also inside a longer one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Words(Vec<String>);

impl Words {
    /// The words of `text`. Quotes keep words together, and `\"` is a quote mark.
    pub(crate) fn parse(text: &str) -> Self {
        let mut all = vec![String::new()];
        let mut quoted = false;
        let mut chars = text.chars().peekable();
        while let Some(char) = chars.next() {
            let end = all.len() - 1;
            match char {
                '\\' if chars.peek() == Some(&'"') => all[end].extend(chars.next()),
                '"' => {
                    quoted = !quoted;
                    all.push(String::new());
                }
                char if char.is_whitespace() && !quoted => all.push(String::new()),
                char => all[end].push(char),
            }
        }
        let words = all
            .iter()
            .map(|word| word.split_whitespace().collect::<Vec<_>>().join(" "));
        Self(
            words
                .filter(|word| !word.is_empty())
                .map(|word| word.chars().flat_map(char::to_lowercase).collect())
                .collect(),
        )
    }

    /// All of `text` as it stands, but for how much space is between its words.
    pub(crate) fn phrase(text: &str) -> Self {
        let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let folded: String = line.chars().flat_map(char::to_lowercase).collect();
        Self((!folded.is_empty()).then_some(folded).into_iter().collect())
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether every word is in `text`.
    pub(crate) fn are_in(&self, text: &str) -> bool {
        let text: String = text.chars().flat_map(char::to_lowercase).collect();
        self.0.iter().all(|word| text.contains(word.as_str()))
    }

    /// Where the words are in `text`, in order and apart from each other.
    pub(crate) fn places(&self, text: &str) -> Vec<Range<usize>> {
        let mut folded = String::with_capacity(text.len());
        // The character of `text` that each byte of `folded` comes from.
        let mut from: Vec<Range<usize>> = Vec::with_capacity(text.len());
        for (at, char) in text.char_indices() {
            folded.extend(char.to_lowercase());
            from.resize(folded.len(), at..at + char.len_utf8());
        }
        let mut places: Vec<Range<usize>> = Vec::new();
        for word in &self.0 {
            let found = folded.match_indices(word.as_str());
            places.extend(found.map(|(at, _)| from[at].start..from[at + word.len() - 1].end));
        }
        places.sort_by_key(|place| place.start);
        places.dedup_by(|next, before| {
            let meets = next.start <= before.end;
            if meets {
                before.end = before.end.max(next.end);
            }
            meets
        });
        places
    }

    /// `spans`, which are one line, with `style` over the words in it.
    pub(crate) fn marked(&self, spans: Vec<Span<'static>>, style: Style) -> Vec<Span<'static>> {
        let line: String = spans.iter().map(|span| &*span.content).collect();
        let places = self.places(&line);
        if places.is_empty() {
            return spans;
        }
        let mut out = Vec::with_capacity(spans.len() + places.len() * 2);
        let mut start = 0;
        for span in spans {
            let end = start + span.content.len();
            let mut at = start;
            for place in &places {
                let (from, to) = (place.start.clamp(at, end), place.end.clamp(at, end));
                if from >= to {
                    continue;
                }
                if at < from {
                    out.push(Span::styled(line[at..from].to_owned(), span.style));
                }
                out.push(Span::styled(
                    line[from..to].to_owned(),
                    span.style.patch(style),
                ));
                at = to;
            }
            if at < end {
                out.push(Span::styled(line[at..end].to_owned(), span.style));
            }
            start = end;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use ratatui::style::Stylize as _;

    use super::*;

    #[test]
    fn words_match_in_any_order_and_case_and_quotes_keep_them_together() {
        let words = Words::parse("Bucket  TOKEN");
        assert!(words.are_in("a token bucket"));
        assert!(!words.are_in("a token"));
        assert!(!Words::parse("\"bucket token\"").are_in("a token bucket"));
        assert!(Words::parse("\"token  bucket").are_in("a Token bucket"));
        assert!(Words::parse(r#"say \"hi\""#).are_in(r#"I say "hi""#));
        assert!(Words::parse("straße").are_in("STRAßE"));
        assert!(Words::parse(" \" \" ").is_empty());
    }

    #[test]
    fn places_are_those_of_the_text_as_it_is_written() {
        let of = |words: &str, text: &str| -> Vec<String> {
            let places = Words::parse(words).places(text);
            places.into_iter().map(|at| text[at].to_owned()).collect()
        };
        assert_eq!(of("token", "İ Token, tokens"), ["Token", "token"]);
        assert_eq!(of("abc bcd", "xabcdx"), ["abcd"]);
        assert_eq!(of("none", "text"), Vec::<String>::new());
        // One letter that is two in small letters.
        assert_eq!(of("i", "İ"), ["İ"]);
    }

    #[test]
    fn a_mark_goes_over_the_edge_of_a_span_and_leaves_the_text_as_it_is() {
        let spans = vec![Span::raw("a to"), "ken b".red()];
        let marked = Words::parse("token").marked(spans, Style::new().bold());
        let texts: Vec<&str> = marked.iter().map(|span| &*span.content).collect();
        assert_eq!(texts, ["a ", "to", "ken", " b"]);
        assert_eq!(marked[2].style, Style::new().red().bold());
        assert_eq!(marked[3].style, Style::new().red());
    }
}

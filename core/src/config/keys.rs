//! How a person names one place in the config, and the value they put there.
//!
//! A key is dot-separated (`tui.bash_verbosity`), but a provider or model id can
//! itself hold a dot (`gpt-4.1`), so a segment can be written whole two ways: as a
//! JSON string (`models."gpt-4.1".context_window`, the way TOML quotes a dotted
//! key) or in brackets (`models[gpt-4.1].context_window`). Both name the same
//! path; a listing prints the quoted form, and only where a segment needs it.

use serde_json::Value;

/// Parse a key such as `providers.openai.models."gpt-4.1".context_window`.
///
/// The error is the problem alone, for the caller to attach its source.
pub(super) fn parse(text: &str) -> Result<Vec<String>, String> {
    let (path, rest) = parse_prefix(text)?;
    if !rest.is_empty() {
        return Err(format!("`{text}` has `{rest}` after the key"));
    }
    Ok(path)
}

/// Split `key=value` at the first `=` that is not inside a quoted or bracketed
/// segment, so a model id holding `=` can still be named.
pub(super) fn split_assignment(text: &str) -> Result<(Vec<String>, &str), String> {
    let (path, rest) = parse_prefix(text)?;
    match rest.strip_prefix('=') {
        Some(value) => Ok((path, value)),
        None if rest.is_empty() => Err(format!("`{text}` has no `=value`")),
        None => Err(format!("`{text}` has `{rest}` after the key")),
    }
}

/// The key as a person would type it: bare segments joined by dots, and a
/// segment that could not be read back bare written as a JSON string.
pub fn display(path: &[String]) -> String {
    let mut text = String::new();
    for (index, segment) in path.iter().enumerate() {
        if index > 0 {
            text.push('.');
        }
        if is_bare(segment) {
            text.push_str(segment);
        } else {
            text.push_str(&Value::String(segment.clone()).to_string());
        }
    }
    text
}

/// A value typed on a command line: JSON when it parses as JSON, the text itself
/// as a string otherwise.
///
/// `output` is a string and `5000` a number without quoting either; a string
/// that would parse as something else is written quoted, `'"true"'`.
pub fn parse_value(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()))
}

/// Whether `segment` reads back as itself without quoting.
fn is_bare(segment: &str) -> bool {
    !segment.is_empty() && segment.chars().all(|c| !ends_bare(c))
}

/// A character that ends a bare segment.
fn ends_bare(c: char) -> bool {
    matches!(c, '.' | '[' | ']' | '"' | '=') || c.is_whitespace()
}

/// Read one key from the front of `text`, returning the rest unread.
fn parse_prefix(text: &str) -> Result<(Vec<String>, &str), String> {
    let mut path = Vec::new();
    let mut rest = text;
    // Whether the next thing must be a segment: at the start and after a dot.
    let mut need_segment = true;
    loop {
        if let Some(after) = rest.strip_prefix('[') {
            let Some(end) = after.find(']') else {
                return Err(format!("`{text}` opens a `[` it does not close"));
            };
            let segment = &after[..end];
            if segment.is_empty() {
                return Err(format!("`{text}` has an empty `[]` segment"));
            }
            path.push(segment.to_owned());
            rest = &after[end + 1..];
            need_segment = false;
        } else if need_segment {
            let (segment, after) = segment(text, rest)?;
            path.push(segment);
            rest = after;
            need_segment = false;
        } else if let Some(after) = rest.strip_prefix('.') {
            rest = after;
            need_segment = true;
        } else {
            return Ok((path, rest));
        }
    }
}

/// Read one bare or quoted segment from the front of `rest`.
fn segment<'a>(text: &str, rest: &'a str) -> Result<(String, &'a str), String> {
    if rest.starts_with('"') {
        // The shortest prefix that is a whole JSON string is the segment, so an
        // escaped quote inside it does not end it.
        let mut stream = serde_json::Deserializer::from_str(rest).into_iter::<String>();
        return match stream.next() {
            Some(Ok(segment)) if !segment.is_empty() => {
                Ok((segment, &rest[stream.byte_offset()..]))
            }
            Some(Ok(_)) => Err(format!("`{text}` has an empty quoted segment")),
            _ => Err(format!("`{text}` opens a quoted segment it does not close")),
        };
    }
    let end = rest.find(ends_bare).unwrap_or(rest.len());
    if end == 0 {
        return Err(if rest.is_empty() {
            format!("`{text}` ends where a key segment should be")
        } else {
            format!("`{text}` has an empty key segment")
        });
    }
    Ok((rest[..end].to_owned(), &rest[end..]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn path(segments: &[&str]) -> Vec<String> {
        segments
            .iter()
            .map(|segment| (*segment).to_owned())
            .collect()
    }

    #[test]
    fn a_dotted_key_splits_at_every_dot() {
        assert_eq!(
            parse("tui.bash_verbosity").unwrap(),
            path(&["tui", "bash_verbosity"])
        );
        assert_eq!(parse("model").unwrap(), path(&["model"]));
    }

    #[test]
    fn a_quoted_segment_keeps_its_dots() {
        assert_eq!(
            parse(r#"providers.openai.models."gpt-4.1".context_window"#).unwrap(),
            path(&["providers", "openai", "models", "gpt-4.1", "context_window"])
        );
        assert_eq!(parse(r#""a\"b".c"#).unwrap(), path(&[r#"a"b"#, "c"]));
    }

    #[test]
    fn a_bracketed_segment_keeps_its_dots_and_names_the_same_path() {
        let quoted = parse(r#"providers.openai.models."gpt-4.1".context_window"#).unwrap();
        assert_eq!(
            parse("providers.openai.models[gpt-4.1].context_window").unwrap(),
            quoted
        );
        assert_eq!(
            parse("providers.openai.models.[gpt-4.1].context_window").unwrap(),
            quoted
        );
        assert_eq!(parse("[a.b]").unwrap(), path(&["a.b"]));
        assert_eq!(parse("a[b][c]").unwrap(), path(&["a", "b", "c"]));
    }

    #[test]
    fn a_malformed_key_is_refused_with_what_is_wrong() {
        for (text, problem) in [
            ("", "ends where a key segment should be"),
            ("a.", "ends where a key segment should be"),
            ("a..b", "empty key segment"),
            (".a", "empty key segment"),
            ("a[b", "does not close"),
            ("a[]", "empty `[]` segment"),
            (r#"a."b"#, "does not close"),
            (r#"a."""#, "empty quoted segment"),
            ("a b", "has ` b` after the key"),
            ("a]b", "has `]b` after the key"),
            ("a=b", "has `=b` after the key"),
        ] {
            let error = parse(text).unwrap_err();
            assert!(error.contains(problem), "{text:?}: {error}");
        }
    }

    #[test]
    fn an_assignment_splits_at_the_first_equals_outside_a_segment() {
        assert_eq!(
            split_assignment("tui.bash_verbosity=output").unwrap(),
            (path(&["tui", "bash_verbosity"]), "output")
        );
        assert_eq!(split_assignment("a=b=c").unwrap(), (path(&["a"]), "b=c"));
        assert_eq!(
            split_assignment(r#"models."x=y".id=1"#).unwrap(),
            (path(&["models", "x=y", "id"]), "1")
        );
        assert_eq!(
            split_assignment("a[x=y]=").unwrap(),
            (path(&["a", "x=y"]), "")
        );
    }

    #[test]
    fn an_assignment_without_a_value_is_refused() {
        assert!(split_assignment("a.b").unwrap_err().contains("no `=value`"));
        assert!(
            split_assignment("a b=c")
                .unwrap_err()
                .contains("after the key")
        );
        assert!(
            split_assignment("=c")
                .unwrap_err()
                .contains("empty key segment")
        );
    }

    #[test]
    fn a_key_displays_quoted_only_where_a_segment_needs_it() {
        assert_eq!(
            display(&path(&["tui", "bash_verbosity"])),
            "tui.bash_verbosity"
        );
        assert_eq!(
            display(&path(&["providers", "o", "models", "gpt-4.1", "x"])),
            r#"providers.o.models."gpt-4.1".x"#
        );
        assert_eq!(display(&path(&["a b", r#"c"d"#])), r#""a b"."c\"d""#);
        for segments in [
            path(&["a", "b.c", "d"]),
            path(&["x=y"]),
            path(&["[odd]", "two words"]),
        ] {
            assert_eq!(parse(&display(&segments)).unwrap(), segments);
        }
    }

    #[test]
    fn a_value_is_json_when_it_parses_and_text_otherwise() {
        assert_eq!(parse_value("output"), json!("output"));
        assert_eq!(parse_value("5000"), json!(5000));
        assert_eq!(parse_value("true"), json!(true));
        assert_eq!(parse_value(r#""true""#), json!("true"));
        assert_eq!(parse_value(r#"["A","B"]"#), json!(["A", "B"]));
        assert_eq!(parse_value(r#"{"auto": true}"#), json!({"auto": true}));
        assert_eq!(parse_value("openai/gpt-4.1"), json!("openai/gpt-4.1"));
        assert_eq!(parse_value(""), json!(""));
    }
}

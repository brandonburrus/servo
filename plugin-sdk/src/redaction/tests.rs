use super::*;

/// The texts are put together from these, so that names, separators, quotes, and the
/// characters around them meet in every order.
const PIECES: [&str; 58] = [
    "token",
    "Token",
    "to\u{212a}en",
    "api_key",
    "API-KEY",
    "key",
    "client",
    "secret",
    "\u{17f}ecret",
    "SECRET",
    "password",
    "pa\u{17f}\u{17f}word",
    "passwd",
    "access",
    "auth",
    "refresh_token",
    "authorization",
    "Authorization",
    "bearer",
    "Bearer",
    "basic",
    "ba\u{17f}ic",
    "_",
    "-",
    "--",
    ":",
    ":",
    ":",
    "=",
    "=",
    "=",
    "==",
    "::",
    " ",
    " ",
    "  ",
    "\n",
    "\u{a0}",
    "\t",
    "\"",
    "\"",
    "\"",
    "'",
    "'",
    "\\",
    "\\\"",
    "\\\n",
    ",",
    ";",
    "}",
    "{",
    "abc123DEF456",
    "x",
    "é",
    "[redacted]",
    "https://",
    "@",
    "aZ9.~+/=-qwertyuiop",
];

/// Longer pieces, so that whole matches are common too.
const PHRASES: [&str; 12] = [
    "authorization: bearer ",
    "\"authorization\" = \"basic ",
    "Authorization:Ba\u{17f}ic\n",
    "bearer ",
    "abcd1234efgh",
    "api_key=",
    "'token' : '",
    "secret-key = \"",
    "to\u{212a}en:",
    "my-password: ",
    "pa\u{17f}swd=",
    "\\\"token\\\":\\\"",
];

/// Numbers that are the same in every run.
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % limit as u64).expect("small")
    }
}

type Spans = Vec<Vec<Option<(usize, usize)>>>;

fn spans(captures: &Captures<'_>) -> Vec<Option<(usize, usize)>> {
    let groups = captures.iter();
    groups
        .map(|it| it.map(|it| (it.start(), it.end())))
        .collect()
}

fn at_separators(regex: &Regex, around: Around, text: &str) -> Spans {
    let mut found = Vec::new();
    separator::matches(regex, around, text, |it| found.push(spans(it)));
    found
}

/// Every pattern that is found by its separator.
fn separated() -> Vec<(Regex, Around)> {
    let rules = compiled_rules().iter();
    let mut patterns: Vec<_> = rules
        .filter_map(|rule| Some((rule.regex.clone(), rule.around?)))
        .collect();
    assert_eq!(patterns.len(), 4);
    patterns.push((named_opening().clone(), Around::Opening));
    patterns.push((quoted_opening().clone(), Around::Opening));
    patterns
}

/// The pattern alone says what a secret is. Looking for its separator first must not
/// change that, or a secret gets out.
#[test]
fn a_pattern_found_by_its_separator_finds_what_it_does_alone() {
    let patterns = separated();
    let mut numbers = Numbers(0x5eed);
    let mut matched = vec![0; patterns.len()];
    let rounds = std::env::var("SERVO_REDACTION_ROUNDS")
        .ok()
        .and_then(|rounds| rounds.parse().ok())
        .unwrap_or(3_000);
    for _ in 0..rounds {
        let length = 1 + numbers.below(24);
        let text: String = (0..length)
            .map(|_| match numbers.below(3) {
                0 => PHRASES[numbers.below(PHRASES.len())],
                _ => PIECES[numbers.below(PIECES.len())],
            })
            .collect();
        for ((regex, around), matched) in patterns.iter().zip(&mut matched) {
            let expected: Spans = regex.captures_iter(&text).map(|it| spans(&it)).collect();
            let found = at_separators(regex, *around, &text);
            assert_eq!(found, expected, "{regex:?} in {text:?}");
            *matched += expected.len();
        }
    }
    assert!(matched.iter().all(|&count| count > 50), "{matched:?}");
}

/// Text made to have many separators in one value, or none of them a match, is read about
/// once and not once for each.
#[test]
fn many_separators_that_match_nothing_are_not_read_again() {
    for piece in [
        "étoken:",
        "étoken=",
        "étoken='x\"",
        "authorization:",
        "étoken:token: ",
    ] {
        let text = piece.repeat(20_000);
        for (regex, around) in separated() {
            // A test that reads all of it each time does not end within the time a test has.
            at_separators(&regex, around, &text);
        }
    }
}

/// A value can become known after the text that holds it was found clean.
#[test]
fn a_text_that_was_clean_is_redacted_once_its_secret_is_known() {
    let redactor = PatternRedactor::new();
    let text = format!("{} plainwordsecret", "some words ".repeat(50));
    for _ in 0..2 {
        assert_eq!(redactor.redact(&text, &[]).count, 0);
    }
    let known = ["plainwordsecret".to_owned()];
    for _ in 0..2 {
        let redacted = redactor.redact(&text, &known);
        assert_eq!(redacted.count, 1);
        assert!(!redacted.text.contains("plainwordsecret"));
    }
    let with_url = format!("{text} https://example.com/path");
    assert_eq!(redactor.redact(&with_url, &[]).count, 0);
    let urls = PatternRedactor::with_redacted_urls();
    assert_eq!(urls.redact(&with_url, &[]).count, 1);
}

/// What one kind of token looks like, made from what the table says of it.
fn token(kind: &Token, start: &str) -> String {
    let count = |many: &&str| {
        let digits = many.trim_matches(['{', '}', ',']);
        "0".repeat(digits.parse().expect("a count"))
    };
    let parts: Vec<String> = kind.parts.iter().map(count).collect();
    format!("{start}{}", parts.join("."))
}

/// A stream that is cut anywhere gives what the whole text does, for every kind of secret.
#[test]
fn no_secret_gets_through_where_a_stream_is_cut() {
    let redactor = PatternRedactor::default();
    let mut texts: Vec<String> = Vec::new();
    for kind in &TOKENS {
        texts.extend(kind.starts.iter().map(|start| token(kind, start)));
    }
    for name in CREDENTIALS {
        let name = name.replace("[_-]?", "_");
        texts.push(format!("{name}=abcdef123456"));
        texts.push(format!("{name}: \"abcdef123456\""));
    }
    texts.extend(
        [
            "Authorization: Bearer abcdef123456",
            "bearer abcdef123456",
            "https://ana:abcdef123456@example.com",
            "-----BEGIN PRIVATE KEY-----\nabcdef123456\n-----END PRIVATE KEY-----",
        ]
        .map(str::to_owned),
    );
    for secret in texts {
        let text = format!("one {secret} two");
        let whole = redactor.redact(&text, &[]);
        assert!(whole.count > 0, "{text}");
        let expected = without_notices(&whole.text);
        for cut in (0..=text.len()).filter(|cut| text.is_char_boundary(*cut)) {
            let mut stream = redactor.bounded_stream(&[]).expect("a stream");
            let mut out = stream.push(&text[..cut]);
            out.push_str(&stream.push(&text[cut..]));
            out.push_str(&stream.finish());
            assert_eq!(without_notices(&out), expected, "cut at {cut}: {text}");
        }
    }
}

/// The search by separators passes over a name that does not end in one of its few words.
#[test]
fn every_name_of_a_credential_ends_in_a_word_that_is_looked_for() {
    for name in CREDENTIALS {
        assert!(
            separator::NAMES.iter().any(|end| name.ends_with(end)),
            "{name}"
        );
    }
}

/// A quote in a JSON string is escaped, so its credential is found in the decoded text.
#[test]
fn a_quoted_credential_in_an_argument_leaves_no_notice() {
    let redactor = PatternRedactor::default();
    for (raw, expected) in [
        (
            r#"{"command":"printf 'password: \"correct-horse-9\"'"}"#,
            r#"{"command":"printf 'password: \"[redacted]\"'"}"#,
        ),
        (
            r#"{"command":"password=correct-horse-9"#,
            r#"{"command":"password=[redacted]"#,
        ),
    ] {
        let redacted = redact_tool_call_arguments(&redactor, raw, &[]);
        assert_eq!(redacted.as_deref(), Some(expected));
    }
}

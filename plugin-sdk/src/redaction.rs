//! Shared pattern and exact-value redaction.
//!
//! One compiled pattern set backs the secrets plugin, the host boundary, and
//! the core sanitizer so every surface recognizes the same credential shapes.

use regex::{Captures, Regex};
use std::sync::OnceLock;

use crate::{Redaction, RedactionStream, Redactor, StreamRedaction};

mod clean;
mod scrub;
mod separator;

pub use scrub::Scrub;
use separator::Around;

/// The fixed placeholder every match is replaced with.
pub const MARKER: &str = "[redacted]";

/// Stored values shorter than this many characters are not matched exactly, so
/// ordinary short words are not mangled.
pub const MIN_EXACT_LEN: usize = 8;

fn strip_matching_quotes(text: &str) -> &str {
    for quote in ['"', '\''] {
        if let Some(inner) = text
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            return inner;
        }
    }
    text
}

fn is_complete_placeholder(text: &str) -> bool {
    strip_matching_quotes(text) == MARKER
}

fn trim_matching_quotes(text: &str, start: usize, end: usize) -> (usize, usize) {
    let matched = &text[start..end];
    if matched.len() >= 2 {
        for quote in ['"', '\''] {
            if matched.starts_with(quote) && matched.ends_with(quote) {
                return (start + 1, end - 1);
            }
        }
    }
    (start, end)
}

fn is_credential_like_token(token: &str) -> bool {
    if token.len() < 8 {
        return false;
    }
    let has_digit = token.bytes().any(|b| b.is_ascii_digit());
    let has_symbol = token
        .bytes()
        .any(|b| matches!(b, b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b'-'));
    let has_upper = token.bytes().any(|b| b.is_ascii_uppercase());
    let has_lower = token.bytes().any(|b| b.is_ascii_lowercase());
    has_digit || has_symbol || (has_upper && has_lower)
}

/// Whether `value`, a string in a config, looks like a credential whatever it is named: one
/// of the shapes that the patterns know, or a long run of letters and digits that no word,
/// model, or date has.
#[doc(hidden)]
#[must_use]
pub fn looks_like_a_credential(value: &str) -> bool {
    const RUN: usize = 20;
    let is_random = |run: &str| {
        run.len() >= RUN
            && run.bytes().any(|b| b.is_ascii_digit())
            && run.bytes().any(|b| b.is_ascii_alphabetic())
    };
    value
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .any(is_random)
        || PatternRedactor::new()
            .redact_without_notice(value, &[])
            .is_some()
}

fn is_identifier_segment(segment: &str) -> bool {
    let mut bytes = segment.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn looks_like_property_access(value: &str) -> bool {
    value.len() < 40 && value.contains('.') && value.split('.').all(is_identifier_segment)
}

fn is_named_credential_value(value: &str) -> bool {
    if value.is_empty() || !value.bytes().any(|b| b.is_ascii_alphanumeric()) {
        return false;
    }
    if value.starts_with('=') {
        return false;
    }
    let contains_marker = value.contains(MARKER);
    let allowed_punctuation = b"._~+/=-";
    if value.bytes().any(|b| {
        !(b.is_ascii_alphanumeric()
            || allowed_punctuation.contains(&b)
            || (contains_marker && matches!(b, b'[' | b']')))
    }) {
        return false;
    }
    if value.starts_with('/') || value.starts_with('~') || value.starts_with('.') {
        return false;
    }
    if looks_like_property_access(value) {
        return false;
    }
    let lower = value.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "true"
            | "false"
            | "null"
            | "none"
            | "nil"
            | "undefined"
            | "string"
            | "number"
            | "boolean"
            | "object"
            | "array"
            | "unknown"
            | "any"
            | "void"
            | "default"
            | "this"
            | "self"
    ) {
        return false;
    }
    if value.bytes().all(|b| b.is_ascii_alphabetic()) {
        let has_upper = value.bytes().any(|b| b.is_ascii_uppercase());
        let has_lower = value.bytes().any(|b| b.is_ascii_lowercase());
        if value.len() < MIN_EXACT_LEN || (has_upper && has_lower) {
            return false;
        }
    } else if !contains_marker
        && value.contains('_')
        && !value.bytes().any(|b| b.is_ascii_digit())
        && !value
            .bytes()
            .any(|b| matches!(b, b'.' | b'~' | b'+' | b'/' | b'=' | b'-'))
    {
        // Identifier-like values such as `request_token` without digits or other
        // punctuation read as code, not credential literals.
        return false;
    }
    true
}

struct Rule {
    regex: Regex,
    /// The capture group holding the secret span; the whole match when absent.
    group: Option<usize>,
    /// Optional validator for the captured span to reject prose or code.
    accept: Option<fn(&str) -> bool>,
    /// What stands around the separator of every match, for a pattern that is found by it.
    around: Option<Around>,
}

impl Rule {
    fn new(pattern: &str, group: Option<usize>) -> Self {
        Self {
            regex: Regex::new(pattern).expect("redaction pattern is valid"),
            group,
            accept: None,
            around: None,
        }
    }

    fn with_accept(pattern: &str, group: Option<usize>, accept: fn(&str) -> bool) -> Self {
        Self {
            regex: Regex::new(pattern).expect("redaction pattern is valid"),
            group,
            accept: Some(accept),
            around: None,
        }
    }

    /// Look for the matches at their separators, which finds the same ones sooner.
    fn found_by(mut self, around: Around) -> Self {
        self.around = Some(around);
        self
    }

    fn matches(&self, text: &str, ranges: &mut Vec<(usize, usize)>) {
        self.collect(text, ranges, false);
    }

    /// The full span of every accepted match, including the context before a
    /// captured value, so a stream boundary never splits a match or strips the
    /// context redaction needs.
    fn spans(&self, text: &str, spans: &mut Vec<(usize, usize)>) {
        self.collect(text, spans, true);
    }

    fn collect(&self, text: &str, ranges: &mut Vec<(usize, usize)>, whole: bool) {
        let mut add = |captures: &Captures<'_>| ranges.extend(self.range(text, captures, whole));
        match self.around {
            Some(around) => separator::matches(&self.regex, around, text, add),
            None => self.regex.captures_iter(text).for_each(|it| add(&it)),
        }
    }

    /// What of a match to redact, or all of it for `whole`; nothing when it is no secret.
    fn range(&self, text: &str, captures: &Captures<'_>, whole: bool) -> Option<(usize, usize)> {
        let complete = captures.get(0)?;
        let matched = match self.group {
            Some(group) => captures.get(group)?,
            None => complete,
        };
        let matched_text = matched.as_str();
        if is_complete_placeholder(matched_text)
            || self.accept.is_some_and(|accept| !accept(matched_text))
            || matched.is_empty()
        {
            return None;
        }
        let (start, end) = if whole {
            (complete.start(), complete.end())
        } else {
            trim_matching_quotes(text, matched.start(), matched.end())
        };
        (start < end).then_some((start, end))
    }
}

fn is_quoted_named_credential_value(value: &str) -> bool {
    let inner = strip_matching_quotes(value);
    if inner.is_empty() || inner == MARKER {
        return false;
    }
    if inner.contains('\\') {
        return inner.bytes().any(|byte| byte.is_ascii_alphanumeric());
    }
    is_named_credential_value(inner)
}

/// The names that a value after them is a credential for, as patterns. Each ends in one of
/// [`separator::NAMES`].
const CREDENTIALS: [&str; 13] = [
    "api[_-]?key",
    "access[_-]?token",
    "refresh[_-]?token",
    "auth[_-]?token",
    "id[_-]?token",
    "client[_-]?secret",
    "secret[_-]?access[_-]?key",
    "secret[_-]?key",
    "access[_-]?key",
    "token",
    "secret",
    "password",
    "passwd",
];

/// The pattern of a name in [`CREDENTIALS`], with what may stand before and around it.
fn named_credential() -> &'static str {
    static NAMED: OnceLock<String> = OnceLock::new();
    NAMED.get_or_init(|| {
        let names = CREDENTIALS.join("|");
        format!(r#"["']?\b(?:[A-Za-z0-9]+[_-])*(?:{names})\b["']?"#)
    })
}

/// A kind of token that is known by how it begins. The rule for a whole text and the hold on a
/// stream are both made from it.
struct Token {
    starts: &'static [&'static str],
    /// The ranges of a character class.
    letters: &'static str,
    /// What else is in it.
    marks: &'static str,
    /// How many of them there are, for each part. A dot divides the parts.
    parts: &'static [&'static str],
}

const LETTERS: &str = "A-Za-z0-9";

const TOKENS: [Token; 11] = [
    Token::new(&["sk-", "rk-", "pk-"], LETTERS, "_-", &["{12,}"]),
    Token::new(
        &["ghp_", "gho_", "ghu_", "ghs_", "ghr_"],
        LETTERS,
        "",
        &["{20,}"],
    ),
    Token::new(&["github_pat_"], LETTERS, "_", &["{20,}"]),
    Token::new(
        &["xoxb-", "xoxa-", "xoxp-", "xoxr-", "xoxs-"],
        LETTERS,
        "-",
        &["{10,}"],
    ),
    Token::new(&["AKIA"], "0-9A-Z", "", &["{16}"]),
    Token::new(&["AIza"], LETTERS, "_-", &["{30,}"]),
    Token::new(&["glpat-", "tvly-"], LETTERS, "_-", &["{16,}"]),
    Token::new(&["npm_"], LETTERS, "", &["{20,}"]),
    // Firecrawl, as `tvly-` is Tavily: both are search services.
    Token::new(&["fc-"], "0-9a-fA-F", "", &["{32}"]),
    Token::new(&["pypi-"], LETTERS, "_-", &["{20,}"]),
    Token::new(&["SG."], LETTERS, "_-", &["{16,}", "{16,}"]),
];

impl Token {
    const fn new(
        starts: &'static [&'static str],
        letters: &'static str,
        marks: &'static str,
        parts: &'static [&'static str],
    ) -> Self {
        Self {
            starts,
            letters,
            marks,
            parts,
        }
    }

    fn rule(&self) -> Rule {
        let starts: Vec<String> = self.starts.iter().map(|it| regex::escape(it)).collect();
        // A `-` at the end of a class is itself.
        let part = |many: &&str| format!("[{}{}]{many}", self.letters, self.marks);
        let parts: Vec<String> = self.parts.iter().map(part).collect();
        let pattern = format!(r"\b(?:{})(?:{})\b", starts.join("|"), parts.join(r"\."));
        Rule::new(&pattern, None)
    }

    /// Whether `ch` can be in it after its beginning.
    fn holds(&self, ch: char) -> bool {
        let ranges = self.letters.as_bytes().chunks(3);
        let in_range = |range: &[u8]| (range[0]..=range[2]).any(|at| char::from(at) == ch);
        ranges.clone().any(in_range)
            || self.marks.contains(ch)
            || (self.parts.len() > 1 && ch == '.')
    }

    /// Whether `text` is one that is not complete, or may go on.
    fn may_begin(&self, text: &str) -> bool {
        self.starts.iter().any(|start| {
            let rest = text.strip_prefix(start);
            start.starts_with(text)
                || rest.is_some_and(|rest| rest.chars().all(|ch| self.holds(ch)))
        })
    }
}

fn compiled_rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let named = named_credential();
        let mut rules = vec![
            // PEM private-key blocks, including a truncated block that never ends.
            Rule::new(
                r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|$)",
                None,
            ),
            // Authorization headers and bare bearer/basic tokens.
            Rule::new(
                r#"(?i)\bauthorization["']?\s*[:=]\s*["']?(?:bearer|basic)\s+([A-Za-z0-9._~+/=-]{8,})"#,
                Some(1),
            )
            .found_by(Around::Authorization),
            Rule::with_accept(
                r"(?i)\b(?:bearer|basic)\s+([A-Za-z0-9._~+/=-]{8,})",
                Some(1),
                is_credential_like_token,
            ),
            // Named credentials in text, env-style assignments, JSON, and query strings.
            Rule::with_accept(
                &format!(r#"(?i){named}\s*[:=]\s*("(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*')"#),
                Some(1),
                is_quoted_named_credential_value,
            )
            .found_by(Around::Quoted),
            Rule::with_accept(
                &format!(r#"(?i){named}\s*=\s*([^\s"'&;,}}]+)"#),
                Some(1),
                is_named_credential_value,
            )
            .found_by(Around::Bare(b'=')),
            Rule::with_accept(
                &format!(r#"(?i){named}\s*:\s*([^\s"'&;,}}]+)"#),
                Some(1),
                is_named_credential_value,
            )
            .found_by(Around::Bare(b':')),
            // URL userinfo (`scheme://user:password@host`).
            Rule::new(r"(?i)\b[a-z][a-z0-9+.-]*://([^/\s@]+)@", Some(1)),
        ];
        // Common provider and platform tokens, after the key blocks that may hold one.
        rules.splice(1..1, TOKENS.iter().map(Token::rule));
        rules
    })
}

/// The redaction engine. Its patterns are compiled once for a process, when it first reads
/// something.
#[derive(Clone)]
pub struct PatternRedactor {
    redact_urls: bool,
}

impl std::fmt::Debug for PatternRedactor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PatternRedactor")
            .field("redact_urls", &self.redact_urls)
            .finish()
    }
}

impl Default for PatternRedactor {
    fn default() -> Self {
        Self::new()
    }
}

impl PatternRedactor {
    /// Compile the patterns now, which takes milliseconds, so that nothing waits for it later.
    #[doc(hidden)]
    pub fn prepare() {
        compiled_rules();
    }

    #[must_use]
    pub fn new() -> Self {
        Self { redact_urls: false }
    }

    /// A redactor that also replaces whole HTTP(S) URLs for surfaces where an
    /// endpoint URL is itself sensitive (diagnostic logs and traces).
    pub fn with_redacted_urls() -> Self {
        Self { redact_urls: true }
    }

    fn exact_values<'a>(&self, known: &'a [String]) -> Vec<&'a str> {
        let mut exact: Vec<&str> = known
            .iter()
            .filter(|value| {
                value.chars().count() >= MIN_EXACT_LEN
                    && value.as_str() != MARKER
                    && !value.is_empty()
            })
            .map(String::as_str)
            .collect();
        exact.sort_by_key(|value| std::cmp::Reverse(value.len()));
        exact
    }

    fn ranges(&self, text: &str, known: &[String]) -> Vec<(usize, usize)> {
        let mut ranges = Vec::new();
        for rule in compiled_rules() {
            rule.matches(text, &mut ranges);
        }
        if self.redact_urls {
            redact_url_ranges(text, &mut ranges);
        }
        for value in self.exact_values(known) {
            for (start, _) in text.match_indices(value) {
                ranges.push((start, start + value.len()));
            }
        }
        ranges.sort_unstable();
        ranges
    }

    fn spans(&self, text: &str, known: &[String]) -> Vec<(usize, usize)> {
        let mut spans = Vec::new();
        for rule in compiled_rules() {
            rule.spans(text, &mut spans);
        }
        if self.redact_urls {
            redact_url_ranges(text, &mut spans);
        }
        for value in self.exact_values(known) {
            for (start, _) in text.match_indices(value) {
                spans.push((start, start + value.len()));
            }
        }
        spans.sort_unstable();
        spans
    }

    pub fn redact_without_notice(&self, text: &str, known: &[String]) -> Option<(String, usize)> {
        let key = clean::key(text, known, self.redact_urls);
        if key.is_some_and(clean::is_clean) {
            return None;
        }
        let ranges = self.ranges(text, known);
        if ranges.is_empty() {
            if let Some(key) = key {
                clean::remember(key);
            }
            return None;
        }

        let mut output = String::with_capacity(text.len() + 32);
        let mut cursor = 0;
        let mut count = 0;
        for (start, end) in ranges {
            if start < cursor {
                cursor = cursor.max(end);
                continue;
            }
            output.push_str(&text[cursor..start]);
            output.push_str(MARKER);
            cursor = end;
            count += 1;
        }
        output.push_str(&text[cursor..]);
        Some((output, count))
    }

    /// The longest prefix of `text` that can be emitted while the rest may
    /// still change a match.
    fn stream_cut(&self, text: &str, known: &[String]) -> usize {
        let mut cut = incomplete_token_start(text).min(unfinished_word_start(text));
        if let Some(start) = unresolved_context_start(text) {
            cut = cut.min(start);
        }
        if let Some(start) = partial_known_start(text, known) {
            cut = cut.min(start);
        }
        if let Some(start) = partial_pem_start(text) {
            cut = cut.min(start);
        }
        if let Some(start) = unclosed_credential_quote_start(text) {
            cut = cut.min(start);
        }
        if let Some(start) = unclosed_url_userinfo_start(text) {
            cut = cut.min(start);
        }
        let spans = self.spans(text, known);
        loop {
            let next = spans
                .iter()
                .filter(|&&(start, end)| start < cut && cut < end)
                .map(|&(start, _)| start)
                .min();
            match next {
                Some(start) if start < cut => cut = start,
                _ => break,
            }
        }
        while cut > 0 && !text.is_char_boundary(cut) {
            cut -= 1;
        }
        cut
    }

    pub fn redact_tool_call_arguments(
        &self,
        arguments_raw: &str,
        known: &[String],
    ) -> Option<String> {
        redact_tool_call_arguments(self, arguments_raw, known)
    }
}

impl PatternRedactor {
    fn stream_instance(&self) -> Self {
        Self {
            redact_urls: self.redact_urls,
        }
    }
}

/// Bound on how much text the pattern stream may hold while deciding whether
/// an open construct is a credential. Past this, the construct is redacted and
/// its continuation is withheld until its terminator.
const MAX_PATTERN_HOLD: usize = 8 * 1024;

#[derive(Clone, Copy, Debug)]
enum HoldKind {
    Pem,
    Quote(char),
    Token,
    Url,
    Named,
    Known(usize),
    Unknown,
}

#[derive(Debug)]
struct SkipState {
    kind: HoldKind,
    quote_escaped: bool,
    pem_tail: String,
    pem_end_seen: bool,
}

pub struct PatternStream {
    redactor: PatternRedactor,
    known: Vec<String>,
    pending: String,
    skip: Option<SkipState>,
    changed: bool,
}

impl std::fmt::Debug for PatternStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PatternStream")
            .field("pending_bytes", &self.pending.len())
            .field("skipping", &self.skip.is_some())
            .finish()
    }
}

impl PatternStream {
    fn new(redactor: &PatternRedactor, known: &[String]) -> Self {
        Self {
            redactor: redactor.stream_instance(),
            known: known.to_vec(),
            pending: String::new(),
            skip: None,
            changed: false,
        }
    }

    fn hold_kind(&self, text: &str) -> HoldKind {
        let mut best: Option<(usize, HoldKind)> = None;
        let mut consider = |start: usize, kind: HoldKind| {
            if best.is_none_or(|(at, _)| start < at) {
                best = Some((start, kind));
            }
        };
        if let Some(start) = partial_pem_start(text) {
            consider(start, HoldKind::Pem);
        }
        if let Some(start) = unclosed_credential_quote_start(text) {
            let quote = text[start..]
                .chars()
                .find(|&ch| ch == '"' || ch == '\'')
                .unwrap_or('"');
            consider(start, HoldKind::Quote(quote));
        }
        let token = incomplete_token_start(text);
        if token < text.len() {
            consider(token, HoldKind::Token);
        }
        if let Some(start) = unclosed_url_userinfo_start(text) {
            consider(start, HoldKind::Url);
        }
        if let Some(start) = unresolved_context_start(text) {
            consider(start, HoldKind::Named);
        }
        if let Some(start) = partial_known_start(text, &self.known) {
            let tail = &text[start..];
            let len = self
                .known
                .iter()
                .filter(|value| value.starts_with(tail))
                .map(|value| value.len() - tail.len())
                .min()
                .unwrap_or(0);
            consider(start, HoldKind::Known(len));
        }
        best.map_or(HoldKind::Unknown, |(_, kind)| kind)
    }

    fn force(&mut self, out: &mut String) {
        let text = std::mem::take(&mut self.pending);
        let kind = self.hold_kind(&text);
        self.changed = true;
        out.push_str(MARKER);
        if matches!(kind, HoldKind::Known(0)) {
            return;
        }
        self.skip = Some(SkipState {
            kind,
            quote_escaped: false,
            pem_tail: String::new(),
            pem_end_seen: false,
        });
    }

    fn drain_skip(&mut self, text: &str) -> Option<String> {
        let state = self.skip.as_mut()?;
        match state.kind {
            HoldKind::Known(remaining) => {
                let mut remaining = remaining;
                for (at, ch) in text.char_indices() {
                    if remaining == 0 {
                        self.skip = None;
                        return Some(text[at..].to_owned());
                    }
                    remaining = remaining.saturating_sub(ch.len_utf8());
                    if remaining == 0 {
                        self.skip = None;
                        return Some(text[at + ch.len_utf8()..].to_owned());
                    }
                }
                state.kind = HoldKind::Known(remaining);
                None
            }
            HoldKind::Pem => {
                for (at, ch) in text.char_indices() {
                    state.pem_tail.push(ch);
                    if state.pem_tail.len() > 64 {
                        let mut drop_at = state.pem_tail.len() - 64;
                        while !state.pem_tail.is_char_boundary(drop_at) {
                            drop_at += 1;
                        }
                        state.pem_tail.drain(..drop_at);
                    }
                    if state.pem_tail.contains("-----END ") {
                        state.pem_end_seen = true;
                    }
                    if state.pem_end_seen && state.pem_tail.contains("PRIVATE KEY-----") {
                        self.skip = None;
                        return Some(text[at + ch.len_utf8()..].to_owned());
                    }
                }
                None
            }
            HoldKind::Quote(quote) => {
                let mut rest = None;
                for (at, ch) in text.char_indices() {
                    if state.quote_escaped {
                        state.quote_escaped = false;
                    } else if ch == '\\' {
                        state.quote_escaped = true;
                    } else if ch == quote {
                        rest = Some(text[at + ch.len_utf8()..].to_owned());
                        break;
                    }
                }
                if rest.is_some() {
                    self.skip = None;
                }
                rest
            }
            HoldKind::Token => {
                if let Some((at, _)) = text.char_indices().find(|&(_, ch)| !is_auth_token_char(ch))
                {
                    self.skip = None;
                    return Some(text[at..].to_owned());
                }
                None
            }
            HoldKind::Url => {
                if let Some((at, ch)) = text
                    .char_indices()
                    .find(|&(_, ch)| matches!(ch, '@' | '/' | '?' | '#') || ch.is_whitespace())
                {
                    self.skip = None;
                    return Some(if ch == '@' {
                        text[at + ch.len_utf8()..].to_owned()
                    } else {
                        text[at..].to_owned()
                    });
                }
                None
            }
            HoldKind::Named => {
                if let Some((at, _)) = text
                    .char_indices()
                    .find(|&(_, ch)| is_named_value_delimiter(ch) || matches!(ch, ':' | '='))
                {
                    self.skip = None;
                    return Some(text[at..].to_owned());
                }
                None
            }
            HoldKind::Unknown => None,
        }
    }

    fn process(&mut self, out: &mut String) {
        loop {
            if self.skip.is_some() {
                let Some(pending) = self.take_pending_if_skipping() else {
                    break;
                };
                let rest = self.drain_skip(&pending);
                if let Some(rest) = rest
                    && !rest.is_empty()
                {
                    self.pending.push_str(&rest);
                    continue;
                }
                break;
            }
            if self.pending.is_empty() {
                break;
            }
            let cut = self.redactor.stream_cut(&self.pending, &self.known);
            if cut > 0 {
                let rest = self.pending.split_off(cut);
                let prefix = std::mem::replace(&mut self.pending, rest);
                if let Some((redacted, _)) =
                    self.redactor.redact_without_notice(&prefix, &self.known)
                {
                    self.changed = true;
                    out.push_str(&redacted);
                } else {
                    out.push_str(&prefix);
                }
                continue;
            }
            if self.pending.len() >= MAX_PATTERN_HOLD {
                self.force(out);
                if self.skip.is_some() {
                    let pending = std::mem::take(&mut self.pending);
                    if let Some(rest) = self.drain_skip(&pending)
                        && !rest.is_empty()
                    {
                        self.pending.push_str(&rest);
                        continue;
                    }
                }
                break;
            }
            break;
        }
    }

    fn take_pending_if_skipping(&mut self) -> Option<String> {
        (!self.pending.is_empty()).then(|| std::mem::take(&mut self.pending))
    }
}

impl RedactionStream for PatternStream {
    fn push(&mut self, text: &str) -> String {
        let mut out = String::new();
        if self.skip.is_some() {
            if let Some(rest) = self.drain_skip(text)
                && !rest.is_empty()
            {
                self.pending.push_str(&rest);
            }
        } else {
            self.pending.push_str(text);
        }
        self.process(&mut out);
        out
    }

    fn finish(&mut self) -> String {
        if self.skip.is_some() {
            self.pending.clear();
            return String::new();
        }
        let text = std::mem::take(&mut self.pending);
        match self.redactor.redact_without_notice(&text, &self.known) {
            Some((mut output, count)) => {
                self.changed = true;
                output.push_str(&notice(count));
                output
            }
            None => text,
        }
    }

    fn holding(&self) -> bool {
        self.skip.is_some() || !self.pending.is_empty()
    }

    fn changed(&self) -> bool {
        self.changed
    }
}

impl Redactor for PatternRedactor {
    fn id(&self) -> &'static str {
        "patterns"
    }

    fn bounded_stream(&self, known: &[String]) -> Option<Box<dyn RedactionStream>> {
        Some(Box::new(PatternStream::new(self, known)))
    }

    fn redact(&self, text: &str, known: &[String]) -> Redaction {
        let Some((mut output, count)) = self.redact_without_notice(text, known) else {
            return Redaction::unchanged(text);
        };
        output.push_str(&notice(count));
        Redaction {
            text: output,
            count,
        }
    }

    fn redact_stream(&self, text: &str, known: &[String]) -> StreamRedaction {
        let cut = self.stream_cut(text, known);
        if cut == 0 {
            return StreamRedaction::default();
        }
        let prefix = &text[..cut];
        let text = self
            .redact_without_notice(prefix, known)
            .map_or_else(|| prefix.to_owned(), |(redacted, _)| redacted);
        StreamRedaction {
            text,
            consumed: cut,
        }
    }
}

/// Where the trailing token still being written starts, if more bytes could
/// turn part of it into a credential token.
///
/// Ordinary prose is emitted at once rather than held back just for being the
/// last word of a chunk: only token prefixes and partial URL userinfo can still
/// grow into a match.
fn incomplete_token_start(text: &str) -> usize {
    if text.is_empty() || text.chars().last().is_some_and(char::is_whitespace) {
        return text.len();
    }
    let token_start = text
        .char_indices()
        .rev()
        .find(|(_, ch)| ch.is_whitespace())
        .map_or(0, |(at, ch)| at + ch.len_utf8());
    let token = &text[token_start..];
    for (offset, ch) in token.char_indices() {
        if !ch.is_ascii_alphabetic() {
            continue;
        }
        if offset > 0 {
            let previous = token[..offset].chars().next_back();
            if previous.is_some_and(|ch| ch.is_alphanumeric() || ch == '_') {
                continue;
            }
        }
        if TOKENS.iter().any(|kind| kind.may_begin(&token[offset..])) {
            return token_start + offset;
        }
    }
    text.len()
}

/// The longest word that is held because a secret may come after it.
const LONGEST_WORD: usize = 64;

/// The schemes of URLs that often have a login in them, which are held before their `:` came.
/// Any other one is held from the `:` on.
const SCHEMES: [&str; 20] = [
    "amqp",
    "amqps",
    "ftp",
    "ftps",
    "git",
    "http",
    "https",
    "ldap",
    "ldaps",
    "mongodb",
    "mongodb+srv",
    "mysql",
    "postgres",
    "postgresql",
    "redis",
    "rediss",
    "sftp",
    "smtp",
    "ssh",
    "wss",
];

/// Where the last word starts, when it may be the beginning of what says that a secret follows:
/// the name of a credential, the scheme of a header or of a URL, or the first line of a key.
///
/// Such a word is known only once it is complete, and by then its first half would be gone.
fn unfinished_word_start(text: &str) -> usize {
    const KEY: &str = "-----BEGIN";
    if let Some(length) = (1..KEY.len())
        .rev()
        .find(|&end| text.ends_with(&KEY[..end]))
    {
        return text.len() - length;
    }
    let bare = text.strip_suffix('/').unwrap_or(text);
    let opens = bare.strip_suffix(':');
    let words = opens.unwrap_or(text);
    let in_word = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '+' | '.');
    let start = words.trim_end_matches(in_word).len();
    let word = &words[start..];
    if word.is_empty() || word.len() > LONGEST_WORD {
        return text.len();
    }
    let word = word.to_ascii_lowercase();
    let begins = |whole: &&str| whole.starts_with(&*word);
    let is_scheme = opens.is_some() || SCHEMES.iter().any(begins);
    let is_header = ["authorization", "bearer", "basic"].iter().any(begins);
    let plain = |name: &str| name.replace(['_', '-'], "");
    let is_name = word
        .char_indices()
        .filter(|&(at, _)| at == 0 || matches!(word.as_bytes()[at - 1], b'_' | b'-' | b'.' | b'+'))
        .map(|(at, _)| plain(&word[at..]))
        .any(|part| {
            CREDENTIALS
                .iter()
                .any(|name| plain(&name.replace("[_-]?", "")).starts_with(&*part))
        });
    match is_scheme || is_header || is_name {
        true => start,
        false => text.len(),
    }
}

/// Where a URL that has not yet terminated its userinfo starts.
fn unclosed_url_userinfo_start(text: &str) -> Option<usize> {
    static SCHEME: OnceLock<Regex> = OnceLock::new();
    let scheme = SCHEME.get_or_init(|| {
        Regex::new(r"(?i)\b[a-z][a-z0-9+.-]*://").expect("URL scheme pattern is valid")
    });
    for found in scheme.find_iter(text) {
        let rest = &text[found.end()..];
        if rest.is_empty() {
            return Some(found.start());
        }
        if let Some(end) = rest.find(|ch: char| ch == '@' || ch == '/' || ch.is_whitespace()) {
            if rest[end..].starts_with('@') {
                continue;
            }
            continue;
        }
        return Some(found.start());
    }
    None
}

fn is_named_value_delimiter(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '"' | '\'' | '&' | ';' | ',' | '}')
}

fn is_auth_token_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '~' | '+' | '/' | '=' | '-')
}

/// Where a credential context that still needs its value starts in the tail.
///
fn redact_url_ranges(text: &str, ranges: &mut Vec<(usize, usize)>) {
    static URL: OnceLock<Regex> = OnceLock::new();
    let url = URL.get_or_init(|| {
        Regex::new(r#"(?i)https?://[^\s)\]\}"'<>`,]+"#).expect("URL pattern is valid")
    });
    for found in url.find_iter(text) {
        ranges.push((found.start(), found.end()));
    }
}

/// The name of a credential and its separator, and the quote its value has, if any.
fn named_opening() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        let named = named_credential();
        Regex::new(&format!(r#"(?i)({named})\s*([:=])\s*(["']?)"#))
            .expect("named credential opener pattern is valid")
    })
}

/// The same for a value that has a quote.
fn quoted_opening() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        let named = named_credential();
        Regex::new(&format!(r#"(?i){named}\s*[:=]\s*(["'])"#))
            .expect("quoted credential opener pattern is valid")
    })
}

/// A named credential can be split between its keyword, separator, and value,
/// and an authorization header between its scheme and token. Emitting any part
/// of that context before the value ends would drop the context the later
/// redaction needs to recognize the value.
fn unresolved_context_start(text: &str) -> Option<usize> {
    let mut start: Option<usize> = None;
    let mut hold = |at: usize| {
        start = Some(start.map_or(at, |held: usize| held.min(at)));
    };

    separator::matches(named_opening(), Around::Opening, text, |captures| {
        let Some(full) = captures.get(0) else {
            return;
        };
        let quoted = captures.get(3).is_some_and(|quote| !quote.is_empty());
        if !quoted && !text[full.end()..].contains(is_named_value_delimiter) {
            hold(full.start());
        }
    });

    static NAMED_TRAILING: OnceLock<Regex> = OnceLock::new();
    let named_trailing = NAMED_TRAILING.get_or_init(|| {
        let named = named_credential();
        Regex::new(&format!(r#"(?i){named}\s*$"#))
            .expect("named credential trailing pattern is valid")
    });
    if let Some(found) = named_trailing.find(text) {
        hold(found.start());
    }

    static AUTH_OPEN: OnceLock<Regex> = OnceLock::new();
    let auth_open = AUTH_OPEN.get_or_init(|| {
        Regex::new(r#"(?i)\bauthorization\b["']?\s*[:=]\s*["']?"#)
            .expect("authorization opener pattern is valid")
    });
    for found in auth_open.find_iter(text) {
        let rest = &text[found.end()..];
        let scheme_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let scheme = rest[..scheme_end].to_ascii_lowercase();
        if !("bearer".starts_with(&scheme) || "basic".starts_with(&scheme)) {
            continue;
        }
        if scheme_end == rest.len() {
            hold(found.start());
            continue;
        }
        let after = rest[scheme_end..].trim_start_matches(char::is_whitespace);
        if after.is_empty() {
            hold(found.start());
            continue;
        }
        let mut chars = after.chars();
        if chars.next().is_some_and(is_auth_token_char) && chars.all(is_auth_token_char) {
            hold(found.start());
        }
    }

    static BEARER_WORD: OnceLock<Regex> = OnceLock::new();
    let bearer_word = BEARER_WORD
        .get_or_init(|| Regex::new(r"(?i)\b(?:bearer|basic)\b").expect("bearer pattern is valid"));
    for found in bearer_word.find_iter(text) {
        let rest = &text[found.end()..];
        match rest.chars().next() {
            None => hold(found.start()),
            Some(ch) if !ch.is_whitespace() => {}
            Some(_) => {
                let after = rest.trim_start_matches(char::is_whitespace);
                if after.is_empty() {
                    hold(found.start());
                } else {
                    let mut chars = after.chars();
                    if chars.next().is_some_and(is_auth_token_char) && chars.all(is_auth_token_char)
                    {
                        hold(found.start());
                    }
                }
            }
        }
    }

    static AUTH_TRAILING: OnceLock<Regex> = OnceLock::new();
    let auth_trailing = AUTH_TRAILING.get_or_init(|| {
        Regex::new(r#"(?i)\bauthorization\b["']?\s*$"#)
            .expect("authorization trailing pattern is valid")
    });
    if let Some(found) = auth_trailing.find(text) {
        hold(found.start());
    }

    start
}

/// Where a stored value that is still arriving starts in the tail of `text`.
fn partial_known_start(text: &str, known: &[String]) -> Option<usize> {
    let mut best = None;
    for value in known {
        if value.is_empty() || value.chars().count() < MIN_EXACT_LEN || value.as_str() == MARKER {
            continue;
        }
        let max = value.len().min(text.len());
        for k in (1..=max).rev() {
            if !value.is_char_boundary(k) || !text.is_char_boundary(text.len() - k) {
                continue;
            }
            if text.ends_with(&value[..k]) {
                let start = text.len() - k;
                best = Some(best.map_or(start, |best: usize| best.min(start)));
                break;
            }
        }
    }
    best
}

/// Where a PEM header that has not finished arriving starts, when everything
/// after it could still belong to a private-key block.
fn partial_pem_start(text: &str) -> Option<usize> {
    static PEM_END: OnceLock<Regex> = OnceLock::new();
    let pem_end = PEM_END.get_or_init(|| {
        Regex::new(r"-----END [A-Z0-9 ]*PRIVATE KEY-----").expect("PEM end pattern is valid")
    });
    let idx = text.rfind("-----BEGIN")?;
    let rest = &text[idx + "-----BEGIN".len()..];
    if let Some(marker) = rest.find("PRIVATE KEY-----") {
        let after = &rest[marker + "PRIVATE KEY-----".len()..];
        return (!pem_end.is_match(after)).then_some(idx);
    }
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    if rest
        .chars()
        .any(|ch| ch != '-' && ch != ' ' && !ch.is_ascii_uppercase() && !ch.is_ascii_digit())
    {
        return None;
    }
    Some(idx)
}

/// Where a quoted credential value that has not closed yet starts, including
/// the name and separator before it.
fn unclosed_credential_quote_start(text: &str) -> Option<usize> {
    let mut start = None;
    separator::matches(quoted_opening(), Around::Opening, text, |captures| {
        let (Some(full), Some(open)) = (captures.get(0), captures.get(1)) else {
            return;
        };
        // The first that is not closed is the answer, and the rest are in it.
        if start.is_none() && !closes(&text[open.end()..], open.as_str()) {
            start = Some(full.start());
        }
    });
    start
}

/// Whether `text` has the end of a string that began with `quote` before it.
fn closes(text: &str, quote: &str) -> bool {
    let mut escaped = false;
    text.bytes().any(|byte| {
        let ends = !escaped && quote.as_bytes() == [byte];
        escaped = !escaped && byte == b'\\';
        ends
    })
}

/// Redact a tool call's JSON arguments without changing keys, key order,
/// formatting, or non-string values when the redactor can name exactly what
/// changed. Returns none when nothing changed or the document is malformed.
pub fn redact_tool_call_arguments(
    redactor: &dyn Redactor,
    arguments_raw: &str,
    known: &[String],
) -> Option<String> {
    let original = arguments_raw;
    if serde_json::from_str::<serde_json::Value>(original).is_ok() {
        let (redacted, changed) = redact_json_tokens(redactor, original, known)?;
        return (changed > 0 && redacted != original).then_some(redacted);
    }
    let redaction = redactor.redact(original, known);
    (redaction.count > 0).then(|| without_notice(redaction.text, redaction.count))
}

fn redact_json_tokens(
    redactor: &dyn Redactor,
    raw: &str,
    known: &[String],
) -> Option<(String, usize)> {
    let bytes = raw.as_bytes();
    let mut output = String::with_capacity(raw.len());
    let mut changed = 0;
    let mut cursor = 0;
    let mut containers: Vec<JsonContainer> = Vec::new();
    while cursor < bytes.len() {
        if bytes[cursor] != b'"' {
            let next = raw[cursor..]
                .find('"')
                .map_or(bytes.len(), |offset| cursor + offset);
            for &byte in &bytes[cursor..next] {
                match byte {
                    b'{' => containers.push(JsonContainer::Object { key: None }),
                    b'[' => containers.push(JsonContainer::Array),
                    b'}' | b']' => {
                        containers.pop();
                    }
                    b',' => {
                        if let Some(JsonContainer::Object { key }) = containers.last_mut() {
                            *key = None;
                        }
                    }
                    _ => {}
                }
            }
            output.push_str(&raw[cursor..next]);
            cursor = next;
            continue;
        }
        let start = cursor;
        cursor += 1;
        let mut escaped = false;
        let mut end = None;
        while cursor < bytes.len() {
            match bytes[cursor] {
                b'\\' if !escaped => escaped = true,
                b'"' if !escaped => {
                    end = Some(cursor);
                    cursor += 1;
                    break;
                }
                _ => escaped = false,
            }
            cursor += 1;
        }
        let Some(end) = end else {
            output.push_str(&raw[start..]);
            break;
        };
        let token = &raw[start..=end];
        let is_key = raw[end + 1..].trim_start().starts_with(':');
        if is_key {
            if let Some(JsonContainer::Object { key }) = containers.last_mut() {
                *key = serde_json::from_str::<String>(token).ok();
            }
            output.push_str(token);
            continue;
        }
        if let Some(redacted) = redact_json_string_token(redactor, known, token)
            && redacted != token
        {
            output.push_str(&redacted);
            changed += 1;
            continue;
        }
        let current_key = match containers.last() {
            Some(JsonContainer::Object { key: Some(key) }) => Some(key.clone()),
            _ => None,
        };
        if let Some(key) = current_key
            && let Some(redacted) = redact_json_string_token_with_key(redactor, known, &key, token)
            && redacted != token
        {
            output.push_str(&redacted);
            changed += 1;
            continue;
        }
        output.push_str(token);
    }
    (changed > 0).then_some((output, changed))
}

fn redact_json_string_token_with_key(
    redactor: &dyn Redactor,
    known: &[String],
    key: &str,
    token: &str,
) -> Option<String> {
    let encoded_key = serde_json::to_string(key).ok()?;
    let synthetic = format!("{{{encoded_key}:{token}}}");
    let redaction = redactor.redact(&synthetic, known);
    if redaction.count == 0 {
        return None;
    }
    let prefix = json_value_prefix(&redaction.text)?;
    let value: serde_json::Value = serde_json::from_str(prefix).ok()?;
    let object = value.as_object()?;
    if object.len() != 1 {
        return None;
    }
    let redacted = object.get(key)?.as_str()?;
    serde_json::to_string(redacted).ok()
}

fn redact_json_string_token(
    redactor: &dyn Redactor,
    known: &[String],
    token: &str,
) -> Option<String> {
    let redaction = redactor.redact(token, known);
    if redaction.count > 0 {
        if let Some(prefix) = json_value_prefix(&redaction.text) {
            return Some(prefix.to_owned());
        }
        if let Ok(encoded) = serde_json::to_string(&without_notice(redaction.text, redaction.count))
        {
            return Some(encoded);
        }
    }
    let inner = &token[1..token.len().saturating_sub(1)];
    if !inner.contains('\\') {
        return None;
    }
    let decoded = serde_json::from_str::<String>(token).ok()?;
    let redaction = redactor.redact(&decoded, known);
    if redaction.count == 0 {
        return None;
    }
    serde_json::to_string(&without_notice(redaction.text, redaction.count)).ok()
}

enum JsonContainer {
    Object { key: Option<String> },
    Array,
}

const NOTICE_START: &str = "\n[redacted ";
const NOTICE_END: &str = " secret(s)]";

/// The line that says how much was taken out.
fn notice(count: usize) -> String {
    format!("{NOTICE_START}{count}{NOTICE_END}")
}

fn without_notice(text: String, count: usize) -> String {
    match text.strip_suffix(&notice(count)) {
        Some(trimmed) => trimmed.to_owned(),
        None => text,
    }
}

/// `text` without the lines that say how much the [`PatternRedactor`] took out, which it counts
/// for each string, so they differ between a block and a run of blocks. Another redactor's
/// notice stays.
#[must_use]
pub fn without_notices(text: &str) -> String {
    let mut parts = text.split(NOTICE_START);
    let mut kept = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        match part.split_once(NOTICE_END) {
            Some((count, rest)) if count.parse::<usize>().is_ok() => kept.push_str(rest),
            _ => {
                kept.push_str(NOTICE_START);
                kept.push_str(part);
            }
        }
    }
    kept
}

fn json_value_prefix(text: &str) -> Option<&str> {
    let mut values = serde_json::Deserializer::from_str(text).into_iter::<serde_json::Value>();
    values.next()?.ok()?;
    Some(&text[..values.byte_offset()])
}

#[cfg(test)]
mod tests;

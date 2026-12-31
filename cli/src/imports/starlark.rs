//! The part of Starlark that Codex writes its rules in: calls whose arguments are texts and
//! lists. Nothing is run, and a call that needs more than that is one that cannot be read.

/// A `prefix_rule` of a rules file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PrefixRule {
    /// The words of a command, each with the ones that can be there.
    pub(super) pattern: Vec<Vec<String>>,
    /// `allow`, `prompt` or `forbidden`.
    pub(super) decision: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    Text(String),
    Name(String),
    Mark(char),
}

enum Value {
    Text(String),
    List(Vec<Value>),
    Other,
}

/// The deepest list that is read. A rule needs two.
const DEEPEST: usize = 8;

/// The prefix rules of `text`, in order. One that cannot be read is what is written of it.
pub(super) fn prefix_rules(text: &str) -> Result<Vec<Result<PrefixRule, String>>, String> {
    let tokens = tokens(text)?;
    let mut rules = Vec::new();
    let mut at = 0;
    let mut depth = 0usize;
    while at < tokens.len() {
        let called = depth == 0
            && tokens[at] == Token::Name("prefix_rule".to_owned())
            && tokens.get(at + 1) == Some(&Token::Mark('('));
        if called {
            let end = closing(&tokens, at + 1).ok_or("a bracket is not closed")?;
            let arguments = &tokens[at + 2..end];
            rules.push(rule(arguments).ok_or_else(|| written(arguments)));
            at = end + 1;
            continue;
        }
        match tokens[at] {
            Token::Mark('(' | '[' | '{') => depth += 1,
            Token::Mark(')' | ']' | '}') => depth = depth.saturating_sub(1),
            _ => {}
        }
        at += 1;
    }
    Ok(rules)
}

fn tokens(text: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        if first == '#' {
            rest = rest.find('\n').map_or("", |end| &rest[end..]);
        } else if first == '"' || first == '\'' {
            let (text, after) = quoted(rest, first)?;
            tokens.push(Token::Text(text));
            rest = after;
        } else if first.is_alphanumeric() || first == '_' {
            let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_'));
            let (name, after) = rest.split_at(end.unwrap_or(rest.len()));
            // One before a quote, such as `r`, changes what the text means.
            if after.starts_with(['"', '\'']) {
                return Err(format!("it has a text that starts with {name}"));
            }
            tokens.push(Token::Name(name.to_owned()));
            rest = after;
        } else {
            if !first.is_whitespace() {
                tokens.push(Token::Mark(first));
            }
            rest = &rest[first.len_utf8()..];
        }
    }
    Ok(tokens)
}

/// The text that `rest` starts with, and what comes after it.
fn quoted(rest: &str, quote: char) -> Result<(String, &str), String> {
    let unclosed = || "a text is not closed".to_owned();
    let three: String = [quote; 3].iter().collect();
    let long = rest.starts_with(&three);
    let mut text = String::new();
    let mut inside = &rest[if long { 3 } else { 1 }..];
    loop {
        let next = inside.chars().next().ok_or_else(unclosed)?;
        if long && inside.starts_with(&three) {
            return Ok((text, &inside[3..]));
        }
        inside = &inside[next.len_utf8()..];
        match next {
            _ if next == quote && !long => return Ok((text, inside)),
            '\n' if !long => return Err(unclosed()),
            '\\' => {
                let escaped = inside.chars().next().ok_or_else(unclosed)?;
                inside = &inside[escaped.len_utf8()..];
                text.push(match escaped {
                    'n' => '\n',
                    't' => '\t',
                    '\\' | '"' | '\'' => escaped,
                    other => return Err(format!("it has a text with \\{other}")),
                });
            }
            next => text.push(next),
        }
    }
}

/// Where the bracket that opens at `open` is closed.
fn closing(tokens: &[Token], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (at, token) in tokens.iter().enumerate().skip(open) {
        match token {
            Token::Mark('(' | '[' | '{') => depth += 1,
            Token::Mark(')' | ']' | '}') => {
                depth -= 1;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
    }
    None
}

/// The rule that `arguments` make, when its pattern and its decision are plain values.
fn rule(arguments: &[Token]) -> Option<PrefixRule> {
    let mut pattern = None;
    let mut decision = "allow".to_owned();
    for argument in split(arguments) {
        let [Token::Name(name), Token::Mark('='), value @ ..] = argument else {
            return None;
        };
        match (name.as_str(), value_of(value, DEEPEST)) {
            ("pattern", Value::List(words)) => pattern = Some(words),
            ("decision", Value::Text(text)) => decision = text,
            ("pattern" | "decision", _) => return None,
            _ => {}
        }
    }
    let words = pattern?.into_iter().map(|word| match word {
        Value::Text(word) => Some(vec![word]),
        Value::List(words) => words
            .into_iter()
            .map(|word| match word {
                Value::Text(word) => Some(word),
                _ => None,
            })
            .collect(),
        Value::Other => None,
    });
    Some(PrefixRule {
        pattern: words.collect::<Option<_>>()?,
        decision,
    })
}

/// The parts of `tokens` between the commas that are in no bracket.
fn split(tokens: &[Token]) -> Vec<&[Token]> {
    let mut depth = 0usize;
    let parts = tokens.split(|token| {
        match token {
            Token::Mark('(' | '[' | '{') => depth += 1,
            Token::Mark(')' | ']' | '}') => depth = depth.saturating_sub(1),
            _ => {}
        }
        depth == 0 && *token == Token::Mark(',')
    });
    parts.filter(|part| !part.is_empty()).collect()
}

fn value_of(tokens: &[Token], deeper: usize) -> Value {
    match tokens {
        [Token::Text(text)] => Value::Text(text.clone()),
        [Token::Mark('['), .., Token::Mark(']')]
            if deeper > 0 && closing(tokens, 0) == Some(tokens.len() - 1) =>
        {
            let inside = split(&tokens[1..tokens.len() - 1]);
            let values = inside.into_iter().map(|part| value_of(part, deeper - 1));
            Value::List(values.collect())
        }
        _ => Value::Other,
    }
}

/// About what `tokens` said, for a person who looks for it.
fn written(tokens: &[Token]) -> String {
    let words = tokens.iter().map(|token| match token {
        Token::Text(text) => format!("\"{text}\""),
        Token::Name(name) => name.clone(),
        Token::Mark(mark) => mark.to_string(),
    });
    format!("prefix_rule({})", words.collect::<Vec<_>>().join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(pattern: &[&[&str]]) -> Vec<Vec<String>> {
        let owned = |words: &&[&str]| words.iter().map(|&word| word.to_owned()).collect();
        pattern.iter().map(owned).collect()
    }

    #[test]
    fn the_rules_that_codex_writes_are_read() {
        let text = r#"
# A comment with prefix_rule(pattern=["no"])
prefix_rule(pattern=["git", "push"], decision="forbidden")
prefix_rule(
    pattern = ["npm", ["run", 'test',],],  # either
    decision = "prompt",
    justification = """Ask, and
    say why""",
    match = ["npm run x", ["npm", "test"]],
)
prefix_rule(pattern=["ls"])
host_executable(name="git", paths=["/usr/bin/git"])
"#;
        let read: Vec<PrefixRule> = prefix_rules(text)
            .expect("it is read")
            .into_iter()
            .map(|rule| rule.expect("a plain rule"))
            .collect();
        let expected = [
            (words(&[&["git"], &["push"]]), "forbidden"),
            (words(&[&["npm"], &["run", "test"]]), "prompt"),
            (words(&[&["ls"]]), "allow"),
        ];
        let expected = expected.map(|(pattern, decision)| PrefixRule {
            pattern,
            decision: decision.to_owned(),
        });
        assert_eq!(read, expected);
    }

    #[test]
    fn a_rule_that_has_to_be_run_is_not_read() {
        for text in [
            r#"prefix_rule(pattern=["a"] + REST)"#,
            r#"prefix_rule(pattern=WORDS, decision="allow")"#,
            r#"prefix_rule(["a"])"#,
            r#"prefix_rule(pattern=["a"], decision=ALLOW)"#,
            r#"prefix_rule(pattern=["a", [1]])"#,
            r#"prefix_rule(decision="allow")"#,
        ] {
            let rules = prefix_rules(text).expect("the file is read");
            let [Err(written)] = &rules[..] else {
                panic!("{rules:?}");
            };
            assert!(written.starts_with("prefix_rule("), "{written}");
        }
    }

    #[test]
    fn a_list_inside_too_many_lists_is_not_read() {
        let (open, close) = ("[".repeat(100_000), "]".repeat(100_000));
        let text = format!("prefix_rule(pattern={open}{close})");
        let rules = prefix_rules(&text).expect("the file is read");
        assert!(matches!(&rules[..], [Err(_)]));
    }

    #[test]
    fn a_broken_file_is_an_error() {
        for text in [
            "prefix_rule(",
            "x = \"a",
            "'a\nb'",
            "r\"x\"",
            "\"\\x41\"",
            "\"\\",
        ] {
            assert!(prefix_rules(text).is_err(), "{text}");
        }
        assert_eq!(prefix_rules("def f():\n  return [1)").unwrap(), []);
    }
}

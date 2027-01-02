//! What a GraphQL document would change.
//!
//! Only as much of the language is read as that takes, and what cannot be read is refused.

use serde_json::{Map, Value};

/// What a document asks for.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Asks {
    /// It only reads.
    Nothing,
    Change(Change),
}

/// The one thing that a mutation does.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Change {
    /// Such as `createPullRequest`.
    pub(super) name: String,
    /// What it is given.
    pub(super) input: Map<String, Value>,
}

/// The document is not one that can be read for what it changes.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Unclear;

/// How deep the values of a mutation go, at most.
const DEEPEST: usize = 32;

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Name(String),
    Variable(String),
    Text(String),
    Number(String),
    Mark(char),
    Spread,
}

/// What `query` asks for with `variables`.
pub(super) fn read(query: &str, variables: &Map<String, Value>) -> Result<Asks, Unclear> {
    let tokens = tokens(query)?;
    let mut rest = tokens.as_slice();
    let (mut operations, mut mutation) = (0, None);
    while let Some(first) = rest.first() {
        let body = body_at(rest)?;
        let after = end_of(&rest[body..])? + body;
        let is_mutation = match first {
            Token::Mark('{') => false,
            Token::Name(kind) if kind == "query" => false,
            Token::Name(kind) if kind == "mutation" => true,
            Token::Name(kind) if kind == "fragment" => {
                rest = &rest[after..];
                continue;
            }
            _ => return Err(Unclear),
        };
        operations += 1;
        if is_mutation {
            mutation = Some((&rest[1..body], &rest[body + 1..after - 1]));
        }
        rest = &rest[after..];
    }
    match mutation {
        None if operations > 0 => Ok(Asks::Nothing),
        // With more than one, something else says which of them counts.
        Some((head, body)) if operations == 1 => change(head, body, variables).map(Asks::Change),
        _ => Err(Unclear),
    }
}

/// Where the selection of the definition that `tokens` begin with opens.
fn body_at(tokens: &[Token]) -> Result<usize, Unclear> {
    let mut at = 0;
    loop {
        match tokens.get(at).ok_or(Unclear)? {
            Token::Mark('{') => return Ok(at),
            Token::Mark('(') => at += end_of(&tokens[at..])?,
            _ => at += 1,
        }
    }
}

/// How long the group is that `tokens` begin with, its last mark included.
fn end_of(tokens: &[Token]) -> Result<usize, Unclear> {
    let mut open = Vec::new();
    for (at, token) in tokens.iter().enumerate() {
        match token {
            Token::Mark('(') => open.push(')'),
            Token::Mark('[') => open.push(']'),
            Token::Mark('{') => open.push('}'),
            Token::Mark(close @ (')' | ']' | '}')) if open.pop() != Some(*close) => {
                return Err(Unclear);
            }
            _ => {}
        }
        if open.is_empty() {
            return Ok(at + 1);
        }
    }
    Err(Unclear)
}

/// The one field of a mutation: `name(input: …) { … }`, perhaps with another name before it.
fn change(
    head: &[Token],
    body: &[Token],
    variables: &Map<String, Value>,
) -> Result<Change, Unclear> {
    // A variable with a value of its own is not among `variables`, and a directive can leave
    // the field out.
    if head.contains(&Token::Mark('=')) || head.contains(&Token::Mark('@')) {
        return Err(Unclear);
    }
    let body = match body {
        [Token::Name(_), Token::Mark(':'), rest @ ..] => rest,
        body => body,
    };
    let [Token::Name(name), rest @ ..] = body else {
        return Err(Unclear);
    };
    let [Token::Mark('('), Token::Name(given), Token::Mark(':'), ..] = rest else {
        return Err(Unclear);
    };
    let arguments = end_of(rest)?;
    let mut values = Values {
        rest: &rest[3..arguments - 1],
        variables,
    };
    let input = values.next(DEEPEST)?;
    let after = &rest[arguments..];
    let is_all = match after {
        [] => true,
        [Token::Mark('{'), ..] => end_of(after)? == after.len(),
        _ => false,
    };
    match input {
        Value::Object(input) if given == "input" && values.rest.is_empty() && is_all => {
            Ok(Change {
                name: name.clone(),
                input,
            })
        }
        _ => Err(Unclear),
    }
}

/// Reads the values of arguments, with each variable as what it stands for.
struct Values<'a> {
    rest: &'a [Token],
    variables: &'a Map<String, Value>,
}

impl Values<'_> {
    fn take(&mut self) -> Result<Token, Unclear> {
        let (first, rest) = self.rest.split_first().ok_or(Unclear)?;
        self.rest = rest;
        Ok(first.clone())
    }

    fn is_at(&mut self, mark: char) -> bool {
        let is_at = self.rest.first() == Some(&Token::Mark(mark));
        if is_at {
            self.rest = &self.rest[1..];
        }
        is_at
    }

    fn next(&mut self, deep: usize) -> Result<Value, Unclear> {
        let deeper = deep.checked_sub(1).ok_or(Unclear)?;
        match self.take()? {
            Token::Text(text) => Ok(Value::String(text)),
            // None of the changes is told apart by one.
            Token::Number(number) => Ok(Value::String(number)),
            Token::Variable(name) => Ok(self.variables.get(&name).cloned().unwrap_or_default()),
            Token::Name(name) => Ok(match name.as_str() {
                "null" => Value::Null,
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                _ => Value::String(name),
            }),
            Token::Mark('[') => {
                let mut all = Vec::new();
                while !self.is_at(']') {
                    all.push(self.next(deeper)?);
                }
                Ok(Value::Array(all))
            }
            Token::Mark('{') => {
                let mut all = Map::new();
                while !self.is_at('}') {
                    let Token::Name(name) = self.take()? else {
                        return Err(Unclear);
                    };
                    if !self.is_at(':') || all.contains_key(&name) {
                        return Err(Unclear);
                    }
                    all.insert(name, self.next(deeper)?);
                }
                Ok(Value::Object(all))
            }
            _ => Err(Unclear),
        }
    }
}

fn tokens(text: &str) -> Result<Vec<Token>, Unclear> {
    let mut rest = text;
    let mut all = Vec::new();
    while let Some(first) = rest.chars().next() {
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let word = |from: &str| from.find(|c| !plain(c)).unwrap_or(from.len());
        let taken = match first {
            ' ' | '\t' | '\n' | '\r' | ',' => 1,
            '#' => rest.find(['\n', '\r']).unwrap_or(rest.len()),
            '"' => {
                let (text, taken) = string(rest)?;
                all.push(Token::Text(text));
                taken
            }
            '$' => {
                let name = word(&rest[1..]);
                if name == 0 {
                    return Err(Unclear);
                }
                all.push(Token::Variable(rest[1..=name].to_owned()));
                name + 1
            }
            '.' if rest.starts_with("...") => {
                all.push(Token::Spread);
                3
            }
            '{' | '}' | '(' | ')' | '[' | ']' | ':' | '!' | '=' | '@' | '|' | '&' => {
                all.push(Token::Mark(first));
                1
            }
            '-' | '0'..='9' => {
                let number = |c: char| c.is_ascii_alphanumeric() || "+-._".contains(c);
                let taken = rest.find(|c| !number(c)).unwrap_or(rest.len());
                all.push(Token::Number(rest[..taken].to_owned()));
                taken
            }
            first if plain(first) => {
                let taken = word(rest);
                all.push(Token::Name(rest[..taken].to_owned()));
                taken
            }
            _ => return Err(Unclear),
        };
        rest = &rest[taken..];
    }
    Ok(all)
}

/// The string that `from` begins with, and how long it is there.
fn string(from: &str) -> Result<(String, usize), Unclear> {
    if let Some(block) = from.strip_prefix("\"\"\"") {
        let mut at = 0;
        loop {
            let end = at + block[at..].find("\"\"\"").ok_or(Unclear)?;
            if !block[..end].ends_with('\\') {
                // As it is written. Nothing that is told apart by its text has a line break.
                return Ok((block[..end].to_owned(), end + 6));
            }
            at = end + 3;
        }
    }
    let mut escaped = false;
    for (at, c) in from.char_indices().skip(1) {
        match c {
            '\n' | '\r' => return Err(Unclear),
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => {
                // The escapes are those of JSON.
                let text = serde_json::from_str(&from[..=at]).map_err(|_| Unclear)?;
                return Ok((text, at + 1));
            }
            _ => {}
        }
    }
    Err(Unclear)
}

#[cfg(test)]
mod tests;

//! The members of a class and the attributes of an entity, in the tones that code has:
//! a type is told from the name beside it as it is in a snippet.

use servo_agent_plugin_sdk::palette::Code;

use super::Part;

/// What the boxes of a diagram list under their names.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Members {
    Classes,
    Entities,
}

/// Words that say how a member is declared, and are no type.
const KEYWORDS: [&str; 11] = [
    "abstract",
    "async",
    "const",
    "final",
    "override",
    "private",
    "protected",
    "public",
    "readonly",
    "static",
    "virtual",
];

impl Members {
    /// What the boxes of `source` list, for the two kinds that list something.
    pub(super) fn of(source: &str) -> Option<Self> {
        let is = |word: &str| {
            source
                .lines()
                .any(|line| line.trim_start().starts_with(word))
        };
        if is("classDiagram") {
            Some(Self::Classes)
        } else if is("erDiagram") {
            Some(Self::Entities)
        } else {
            None
        }
    }

    /// What each character of one row is part of.
    pub(super) fn parts(self, row: &[char]) -> Vec<Part> {
        let mut parts = vec![Part::Text; row.len()];
        match self {
            Self::Classes => class_member(row, &mut parts),
            Self::Entities => attribute(row, &mut parts),
        }
        parts
    }
}

/// `+name: Type`, `+Type name = value`, or `+name(Type name) : Type`.
fn class_member(row: &[char], parts: &mut [Part]) {
    let start = row.iter().position(|c| *c != ' ').unwrap_or(row.len());
    let Some(open) = row.iter().position(|c| *c == '(') else {
        let value = row.iter().position(|c| *c == '=').unwrap_or(row.len());
        declared(row, parts, start, value);
        paint(row, parts, value, row.len(), Code::Constant);
        return;
    };
    // The name is the last word before the bracket. What is before it is its type.
    let before = row[..open].iter().rposition(|c| *c == ' ');
    let name = before.map_or(start, |space| space + 1).max(start);
    paint(row, parts, start, name, Code::Type);
    paint(row, parts, name, open, Code::Function);
    let close = row.iter().rposition(|c| *c == ')').unwrap_or(row.len());
    let close = close.max(open);
    let mut from = open;
    for to in outside(row, open + 1, close, ',').chain([close]) {
        // The bracket or the comma before a parameter is no part of it.
        parts[from] = Part::Syntax(Code::Delimiter);
        declared(row, parts, (from + 1).min(to), to);
        from = to;
    }
    paint(row, parts, close, row.len(), Code::Type);
}

/// `name: Type`, `Type name`, or a name alone.
fn declared(row: &[char], parts: &mut [Part], from: usize, to: usize) {
    let to = to.max(from);
    // The two colons of a path are part of a type.
    let colon = outside(row, from, to, ':')
        .find(|at| row.get(at + 1) != Some(&':') && (*at == 0 || row[at - 1] != ':'));
    if let Some(colon) = colon {
        paint(row, parts, from, colon, Code::Variable);
        paint(row, parts, colon, to, Code::Type);
        return;
    }
    let end = row[from..to]
        .iter()
        .rposition(|c| *c != ' ')
        .map_or(from, |last| from + last + 1);
    let name = outside(row, from, end, ' ').last().unwrap_or(from);
    paint(row, parts, from, name, Code::Type);
    paint(row, parts, name, to, Code::Variable);
}

/// Where `wanted` is between `from` and `to`, outside of any brackets.
fn outside(row: &[char], from: usize, to: usize, wanted: char) -> impl Iterator<Item = usize> {
    let mut depth = 0_usize;
    let mut found = Vec::new();
    for (at, glyph) in row.iter().enumerate().take(to).skip(from) {
        match glyph {
            '<' | '[' | '{' | '(' => depth += 1,
            '>' | ']' | '}' | ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if *glyph == wanted && depth == 0 {
            found.push(at);
        }
    }
    found.into_iter()
}

/// Give the words from `from` to `to` the tone of `code`, and what is between them that
/// of a delimiter.
fn paint(row: &[char], parts: &mut [Part], from: usize, to: usize, code: Code) {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut at = from;
    while at < to {
        let end = (at..to).find(|x| !is_word(row[*x])).unwrap_or(to);
        if end == at {
            parts[at] = Part::Syntax(Code::Delimiter);
            at += 1;
            continue;
        }
        let word: String = row[at..end].iter().collect();
        let code = if KEYWORDS.contains(&word.as_str()) {
            Code::Keyword
        } else {
            code
        };
        parts[at..end].fill(Part::Syntax(code));
        at = end;
    }
}

/// `type  name  keys  comment`, in columns with two spaces or more between them.
fn attribute(row: &[char], parts: &mut [Part]) {
    let mut at = 0;
    let mut column = 0;
    while at < row.len() {
        if row[at] == ' ' {
            at += 1;
            continue;
        }
        let end = (at..row.len())
            .find(|x| row[*x..].starts_with(&[' ', ' ']))
            .unwrap_or(row.len());
        let text: String = row[at..end].iter().collect();
        let is_key = text
            .split(',')
            .all(|key| matches!(key.trim(), "PK" | "FK" | "UK"));
        match column {
            0 => paint(row, parts, at, end, Code::Type),
            1 => paint(row, parts, at, end, Code::Variable),
            _ if is_key => paint(row, parts, at, end, Code::Constant),
            _ => parts[at..end].fill(Part::Syntax(Code::Comment)),
        }
        column += 1;
        at = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words of a row by what they are, without the delimiters and the spaces.
    fn read(members: Members, row: &str) -> Vec<(Code, String)> {
        let row: Vec<char> = row.chars().collect();
        let mut words: Vec<(Code, String)> = Vec::new();
        let mut goes_on = false;
        for (glyph, part) in row.iter().zip(members.parts(&row)) {
            let Part::Syntax(code) = part else {
                goes_on = false;
                continue;
            };
            if code == Code::Delimiter {
                goes_on = false;
                continue;
            }
            match words.last_mut() {
                Some((last, word)) if goes_on && *last == code => word.push(*glyph),
                _ => words.push((code, glyph.to_string())),
            }
            goes_on = true;
        }
        words
    }

    fn assert_reads(members: Members, row: &str, words: &[(Code, &str)]) {
        let expected: Vec<(Code, String)> = words
            .iter()
            .map(|(code, word)| (*code, (*word).to_owned()))
            .collect();
        assert_eq!(read(members, row), expected, "{row}");
    }

    #[test]
    fn a_field_has_a_type_and_a_name_in_either_order() {
        use Code::{Constant, Keyword, Type, Variable};
        for (row, words) in [
            ("+String name", &[(Type, "String"), (Variable, "name")][..]),
            ("+id: UUID", &[(Variable, "id"), (Type, "UUID")]),
            ("-int[] sides ", &[(Type, "int"), (Variable, "sides")]),
            ("RED", &[(Variable, "RED")]),
            (
                "Map<String, int> byName",
                &[
                    (Type, "Map"),
                    (Type, "String"),
                    (Type, "int"),
                    (Variable, "byName"),
                ],
            ),
            (
                "std::string name",
                &[(Type, "std"), (Type, "string"), (Variable, "name")],
            ),
            (
                "-static int MAX = 3",
                &[
                    (Keyword, "static"),
                    (Type, "int"),
                    (Variable, "MAX"),
                    (Constant, "3"),
                ],
            ),
        ] {
            assert_reads(Members::Classes, row, words);
        }
    }

    #[test]
    fn a_method_has_a_name_parameters_and_what_it_returns() {
        use Code::{Function, Type, Variable};
        for (row, words) in [
            (
                "+speak() : void",
                &[(Function, "speak"), (Type, "void")][..],
            ),
            (
                "#area(int scale, by: Map<String,int>) : double",
                &[
                    (Function, "area"),
                    (Type, "int"),
                    (Variable, "scale"),
                    (Variable, "by"),
                    (Type, "Map"),
                    (Type, "String"),
                    (Type, "int"),
                    (Type, "double"),
                ],
            ),
            (
                "void draw(x)",
                &[(Type, "void"), (Function, "draw"), (Variable, "x")],
            ),
        ] {
            assert_reads(Members::Classes, row, words);
        }
    }

    #[test]
    fn an_attribute_has_a_type_a_name_its_keys_and_a_comment() {
        use Code::{Comment, Constant, Type, Variable};
        assert_reads(
            Members::Entities,
            " int     id     PK,FK  the full name ",
            &[
                (Type, "int"),
                (Variable, "id"),
                (Constant, "PK"),
                (Constant, "FK"),
                (Comment, "the full name "),
            ],
        );
    }

    #[test]
    fn a_row_that_is_cut_short_anywhere_is_read() {
        for row in [") : void", "(", "=", ":", "a(b))(", "<<(:=", "", "  "] {
            let row: Vec<char> = row.chars().collect();
            for members in [Members::Classes, Members::Entities] {
                assert_eq!(members.parts(&row).len(), row.len());
            }
        }
    }
}

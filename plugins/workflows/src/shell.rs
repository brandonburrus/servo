//! Command lines with names in them.
//!
//! A value may come from a model that read hostile text, so it can only ever be one argument.
//! [`check`] refuses a line where the shell, or a program that takes code, would read more
//! into it, and [`fill`] quotes each value. The check knows less of the shell than the shell
//! does and refuses what it is not sure of.

use crate::run::Seen;
use crate::template::Piece;
use crate::value::Value;

/// The most bytes that a line has once its values are in.
const LINE_MAX: usize = 256 * 1024;

/// Programs that read their arguments as a line of the shell, whatever stands before them.
const READ_AGAIN: [&str; 9] = [
    "eval", "source", ".", "trap", "alias", "ssh", "su", "watch", "parallel",
];

/// Commands that read more into their arguments than text, where they are the command.
const READS_MORE: [&str; 17] = [
    "make",
    "gmake",
    "let",
    "unset",
    "declare",
    "typeset",
    "local",
    "export",
    "readonly",
    "read",
    "mapfile",
    "readarray",
    "getopts",
    "compgen",
    "complete",
    "bind",
    "enable",
];

/// Commands that do so with one of these flags.
const READS_MORE_WITH: [(&str, &[&str]); 4] = [
    ("test", &["-v", "-R"]),
    ("[", &["-v", "-R"]),
    ("printf", &["-v"]),
    ("wait", &["-p"]),
];

/// Programs that take code after a flag.
const INTERPRETERS: [&str; 18] = [
    "sh",
    "bash",
    "zsh",
    "dash",
    "ksh",
    "fish",
    "python",
    "node",
    "deno",
    "bun",
    "ruby",
    "perl",
    "php",
    "lua",
    "osascript",
    "powershell",
    "pwsh",
    "Rscript",
];

/// Programs and flags that another command follows, perhaps after options.
const WRAPPERS: [&str; 17] = [
    "env",
    "xargs",
    "sudo",
    "doas",
    "nohup",
    "exec",
    "command",
    "builtin",
    "nice",
    "timeout",
    "gtimeout",
    "setsid",
    "stdbuf",
    "caffeinate",
    "-exec",
    "-execdir",
    "-ok",
];

/// Programs whose first argument is code.
const PROGRAM_FIRST: [&str; 6] = ["awk", "gawk", "mawk", "nawk", "sed", "jq"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Quote {
    None,
    Single,
    Double,
}

/// One word of a command. A name in it is the character [`HERE`].
#[derive(Default)]
struct Word {
    text: String,
    is_quoted: bool,
}

/// What a name is while a line is read. No line has it, because it is no character that can
/// be typed.
const HERE: char = '\u{fdd0}';

/// Whether every name of a command line is an argument and nothing else.
///
/// # Errors
///
/// Says where one is not, as a phrase.
pub(crate) fn check(pieces: &[Piece]) -> Result<(), String> {
    if !pieces.iter().any(|piece| !matches!(piece, Piece::Text(_))) {
        return Ok(());
    }
    let mut line = String::new();
    for piece in pieces {
        match piece {
            Piece::Text(text) if text.contains(HERE) => {
                return Err("the command has a character that is none".to_owned());
            }
            Piece::Text(text) => line.push_str(text),
            _ => line.push(HERE),
        }
    }
    Reader::default().read(&line)
}

#[derive(Default)]
struct Reader {
    words: Vec<Word>,
    word: Option<Word>,
}

impl Reader {
    fn read(mut self, line: &str) -> Result<(), String> {
        for (sign, what) in [
            ("<<", "a here-document"),
            ("[[", "`[[ ]]`"),
            ("((", "arithmetic"),
            ("$[", "arithmetic"),
            ("`", "backquotes"),
        ] {
            if line.contains(sign) {
                return Err(format!("a value cannot be used in a command with {what}"));
            }
        }
        let mut quote = Quote::None;
        let mut before = ' ';
        // How many `${` are open, in quotes or not.
        let mut open = 0_u32;
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '{' if before == '$' && quote != Quote::Single => open += 1,
                '}' if quote != Quote::Single => open = open.saturating_sub(1),
                HERE if open > 0 => return Err("a value cannot be inside `${ }`".to_owned()),
                _ => {}
            }
            match (quote, c) {
                (Quote::None, HERE) if before == '\\' || before == '$' => {
                    return Err(format!("a value cannot follow `{before}`"));
                }
                (Quote::None, HERE) => self.word().text.push(HERE),
                (_, HERE) => {
                    return Err("a value cannot be inside quotes; Servo quotes it".to_owned());
                }
                (Quote::Single, '\'') | (Quote::Double, '"') => quote = Quote::None,
                (Quote::Double, '\\') => {
                    if let Some(next) = chars.next() {
                        if next == HERE {
                            return Err("a value cannot follow `\\`".to_owned());
                        }
                        self.word().text.push(next);
                    }
                }
                (Quote::Single | Quote::Double, c) => self.word().text.push(c),
                (Quote::None, '\'') if before == '$' => {
                    return Err("a value cannot be used in a command with `$'...'`".to_owned());
                }
                (Quote::None, '\'' | '"') => {
                    quote = if c == '\'' {
                        Quote::Single
                    } else {
                        Quote::Double
                    };
                    self.word().is_quoted = true;
                }
                (Quote::None, '\\') => match chars.next() {
                    Some(HERE) => return Err("a value cannot follow `\\`".to_owned()),
                    Some('\n') | None => {}
                    Some(next) => self.word().text.push(next),
                },
                (Quote::None, '#') if self.word.is_none() => {
                    let rest: String = chars.by_ref().take_while(|c| *c != '\n').collect();
                    if rest.contains(HERE) {
                        return Err("a value cannot be in a comment".to_owned());
                    }
                    self.end()?;
                }
                (Quote::None, '>' | '<') => {
                    self.next();
                    self.word().text.push(c);
                    // What follows is the name of a file, and a value there is no argument.
                    let skipped = |c: &char| matches!(c, '>' | '&' | '|' | ' ' | '\t');
                    while chars.next_if(skipped).is_some() {}
                    if chars.peek() == Some(&HERE) {
                        return Err("a value cannot be the file that `<` and `>` name".to_owned());
                    }
                }
                (Quote::None, ';' | '&' | '|' | '(' | ')' | '\n') => self.end()?,
                (Quote::None, c) if c.is_whitespace() => self.next(),
                (Quote::None, c) => self.word().text.push(c),
            }
            before = c;
        }
        if quote != Quote::None {
            return Err("a quote in the command is never closed".to_owned());
        }
        self.end()
    }

    fn word(&mut self) -> &mut Word {
        self.word.get_or_insert_with(Word::default)
    }

    fn next(&mut self) {
        self.words.extend(self.word.take());
    }

    /// Look at the simple command that ends here.
    fn end(&mut self) -> Result<(), String> {
        self.next();
        let mut words = std::mem::take(&mut self.words);
        let has = |word: &Word| word.text.contains(HERE);
        if !words.iter().any(has) {
            return Ok(());
        }
        // The words of the shell itself, and assignments, stand before the command.
        let opens = |word: &Word| {
            !word.is_quoted
                && (matches!(
                    word.text.as_str(),
                    "if" | "then" | "elif" | "else" | "do" | "while" | "until" | "!" | "{" | "time"
                ) || is_assignment(&word.text))
        };
        while words.first().is_some_and(opens) {
            if has(&words.remove(0)) {
                return Err("a value cannot be assigned to a variable".to_owned());
            }
        }
        match words.first() {
            Some(first) if has(first) => {
                return Err("a value cannot be the name of the command".to_owned());
            }
            _ => {}
        }
        let mut code: Option<&str> = None;
        let mut first_is_code: Option<&str> = None;
        // Whether a command is still to come after one of the wrappers. What follows an option
        // may be its value, so it does not count as the command.
        let (mut wrapped, mut option) = (false, false);
        for (at, word) in words.iter().enumerate() {
            let was_wrapped = wrapped;
            let name = word.text.rsplit('/').next().unwrap_or_default();
            if has(word) {
                if wrapped && !word.text.starts_with('-') && !is_assignment(&word.text) {
                    return Err("a value cannot be the name of the command".to_owned());
                }
                if let Some(program) = code.or(first_is_code) {
                    return Err(format!(
                        "a value cannot be an argument of `{program}` here, which could run it"
                    ));
                }
                if is_assignment(&word.text) {
                    return Err("a value cannot be assigned to a variable".to_owned());
                }
                continue;
            }
            if WRAPPERS.contains(&name) {
                (wrapped, option) = (true, false);
                continue;
            }
            let flag = word.text.starts_with('-');
            let number = word.text.starts_with(|c: char| c.is_ascii_digit());
            if !flag && !number && !option && !is_assignment(&word.text) {
                wrapped = false;
            }
            option = flag;
            if (at == 0 || was_wrapped) && reads_more(name, &words) {
                code = Some(name);
            } else if READ_AGAIN.contains(&name) {
                code = Some(name);
            } else if PROGRAM_FIRST.contains(&name) {
                first_is_code = Some(name);
            } else if is_interpreter(name) && words.iter().any(|word| takes_code(&word.text)) {
                code = Some(name);
            } else if !word.text.starts_with('-') {
                first_is_code = None;
            }
        }
        Ok(())
    }
}

/// `A=`, in front of a command.
fn is_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    let name = name.strip_suffix('+').unwrap_or(name);
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether `name` is one of the interpreters, also as `python3.12`.
fn is_interpreter(name: &str) -> bool {
    let name = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    INTERPRETERS.contains(&name)
}

/// Whether the command `name` takes one of its arguments for more than text.
fn reads_more(name: &str, words: &[Word]) -> bool {
    let has = |flag: &&str| words.iter().any(|word| word.text.starts_with(flag));
    READS_MORE.contains(&name)
        || READS_MORE_WITH
            .iter()
            .any(|(command, flags)| *command == name && flags.iter().any(|flag| has(flag)))
}

/// Whether a flag can be the one that has code after it: `-c`, `-ec`, `-e`, `--eval`.
fn takes_code(word: &str) -> bool {
    if let Some(long) = word.strip_prefix("--") {
        return ["eval", "command", "print", "exec", "run"]
            .iter()
            .any(|flag| long.starts_with(flag));
    }
    word.strip_prefix('-')
        .is_some_and(|flags| flags.contains(['c', 'e', 'E', 'p', 'r']))
}

/// The line with every value in its place, quoted.
///
/// # Errors
///
/// A value that the command would not read as an argument.
pub(crate) fn fill(pieces: &[(Piece, Option<Seen>)]) -> Result<String, String> {
    let mut line = String::new();
    for (at, (piece, seen)) in pieces.iter().enumerate() {
        if let Piece::Text(text) = piece {
            line.push_str(text);
            continue;
        }
        let given = seen.clone().and_then(Seen::joined);
        let begins = line.is_empty() || line.ends_with(char::is_whitespace);
        let ends = match pieces.get(at + 1) {
            Some((Piece::Text(next), _)) => next.starts_with(|c: char| {
                c.is_whitespace() || matches!(c, ';' | '|' | '&' | ')' | '>' | '<')
            }),
            Some(_) => false,
            None => true,
        };
        let is_list = given
            .as_ref()
            .is_some_and(|given| matches!(given.value, Value::List(_) | Value::ListOf(_)));
        if is_list && !(begins && ends) {
            return Err(format!(
                "{} is a list, so it has to be an argument by itself",
                named(piece)
            ));
        }
        let entries = given.map(|given| given.value.entries()).unwrap_or_default();
        let mut quoted = Vec::new();
        for entry in entries {
            // A number below zero is no option.
            if begins && entry.starts_with('-') && !is_number(&entry[1..]) {
                return Err(format!(
                    "{} begins with `-`, and the command would read it as an option",
                    named(piece)
                ));
            }
            if entry.contains('\0') {
                return Err(format!("{} has a zero byte", named(piece)));
            }
            quoted.push(quote(&entry));
        }
        line.push_str(&quoted.join(" "));
        if line.len() > LINE_MAX {
            return Err(format!(
                "the command has more than {} KiB with its values",
                LINE_MAX / 1024
            ));
        }
    }
    Ok(line)
}

/// Whether `text` is digits, with a point and an exponent at most. `inf` and `nan` are words.
fn is_number(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_digit())
        && text
            .chars()
            .all(|c| c.is_ascii_digit() || "+-.eE".contains(c))
        && text.parse::<f64>().is_ok()
}

/// A name as the file has it.
pub(crate) fn named(piece: &Piece) -> String {
    match piece {
        Piece::Text(text) => text.clone(),
        Piece::Name(name) => format!("{{{{{name}}}}}"),
        Piece::Result { reference, all } => {
            let all = if *all { "all " } else { "" };
            format!("{{{{{all}{reference}}}}}")
        }
    }
}

/// `text` as one word of the shell.
pub(crate) fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests;

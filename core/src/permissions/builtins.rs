//! Commands of the shell itself that change what the rest of a line means, or
//! run more than they show.

use super::line::{Text, Word};
use super::options::{Grammar, all};
use super::runs::{are_plain_letters, is_plain_setting, is_plain_shopt};
use super::walk::{Scope, Walker, is_name};

const NAME: &str = "it names a variable that is not plain";

const READ: Grammar = Grammar {
    flags: "ers",
    valued: "adinNptu",
    ..Grammar::NONE
};
const MAPFILE: Grammar = Grammar {
    flags: "t",
    valued: "CcdnOsu",
    ..Grammar::NONE
};

/// Every command bash has of its own.
pub(super) const BUILTINS: [&str; 61] = [
    ".",
    ":",
    "[",
    "alias",
    "bg",
    "bind",
    "break",
    "builtin",
    "caller",
    "cd",
    "command",
    "compgen",
    "complete",
    "compopt",
    "continue",
    "declare",
    "dirs",
    "disown",
    "echo",
    "enable",
    "eval",
    "exec",
    "exit",
    "export",
    "false",
    "fc",
    "fg",
    "getopts",
    "hash",
    "help",
    "history",
    "jobs",
    "kill",
    "let",
    "local",
    "logout",
    "mapfile",
    "popd",
    "printf",
    "pushd",
    "pwd",
    "read",
    "readarray",
    "readonly",
    "return",
    "set",
    "shift",
    "shopt",
    "source",
    "suspend",
    "test",
    "times",
    "trap",
    "true",
    "type",
    "typeset",
    "ulimit",
    "umask",
    "unalias",
    "unset",
    "wait",
];

impl Walker<'_> {
    /// Hold a command that is not a wrapper to what it may do to the line.
    pub(super) fn check_builtin(&mut self, name: &str, rest: &[Word], scope: &Scope) {
        match name {
            "alias" => {
                if !rest
                    .iter()
                    .all(|word| word.known().is_some_and(|text| !text.contains('=')))
                {
                    self.fail("it sets an alias");
                }
            }
            "enable" | "bind" | "complete" | "compgen" | "compopt" if !rest.is_empty() => {
                self.fail("it changes the shell's own commands");
            }
            // `-p` says where a name leads from now on.
            "hash" => self.refuse_letter(rest, 'p', "it changes where a command is found"),
            "jobs" => self.refuse_letter(rest, 'x', "it runs a command through the shell's jobs"),
            "source" | "." => {
                if let Some(script) = rest.first() {
                    if script.is_operand() {
                        self.expect_script(script, scope);
                    } else {
                        self.fail("what it reads as a script cannot be told");
                    }
                }
            }
            "set" => self.set_builtin(rest),
            "shopt" => self.shopt(rest),
            "declare" | "typeset" | "local" | "export" | "readonly" => self.declare(name, rest),
            "unset" => {
                for word in rest.iter().filter(|word| !is_flag(word)) {
                    match word.known().filter(|name| is_name(name)) {
                        Some(name) => self.servo_env |= name.starts_with("SERVO_"),
                        None => self.fail(NAME),
                    }
                }
            }
            "read" => self.assigned(rest, &READ, "a"),
            "mapfile" | "readarray" => self.assigned(rest, &MAPFILE, ""),
            "getopts" => {
                let rest = match rest.first() {
                    Some(first) if first.known() == Some("--") => &rest[1..],
                    // It could be the `--`, or several words.
                    Some(first) if !first.is_operand() => {
                        self.fail(NAME);
                        return;
                    }
                    _ => rest,
                };
                if let Some(name) = rest.get(1) {
                    self.assigned_name(name);
                }
            }
            "printf" => self.printf(rest),
            "wait" => {
                let mut words = rest.iter();
                while let Some(word) = words.next() {
                    // The letters before it are options with no value.
                    let names = word.known().is_some_and(|text| {
                        text.starts_with('-') && text.find('p') == Some(text.len() - 1)
                    });
                    if names {
                        match words.next() {
                            Some(name) => self.assigned_name(name),
                            None => return,
                        }
                    } else if word.text != Text::Number && !word.is_operand() && !is_flag(word)
                        || word
                            .known()
                            .is_some_and(|text| text.starts_with('-') && text.contains('p'))
                    {
                        self.fail(NAME);
                    }
                }
            }
            "let" => self.evaluated(rest, scope),
            "test" => self.test(rest),
            "[" => self.test(rest.split_last().map_or(rest, |(_, rest)| rest)),
            _ => {}
        }
    }

    fn refuse_letter(&mut self, rest: &[Word], letter: char, why: &str) {
        let refused = |word: &Word| match word.known() {
            Some(text) => text.starts_with('-') && text.contains(letter),
            None => word.text != Text::Number && !word.is_operand(),
        };
        if rest.iter().any(refused) {
            self.fail(why);
        }
    }

    fn set_builtin(&mut self, rest: &[Word]) {
        const WHY: &str = "it changes how the shell reads a line";
        let mut words = rest.iter().peekable();
        while let Some(word) = words.next() {
            let Some(option) = word.known() else {
                if !word.is_operand() {
                    self.fail(WHY);
                }
                return;
            };
            let Some(letters) = option.strip_prefix(['-', '+']) else {
                return;
            };
            if matches!(option, "-" | "--") {
                return;
            }
            for letter in letters.chars() {
                let plain = if letter == 'o' {
                    match words.next() {
                        Some(name) => name.known().is_some_and(is_plain_setting),
                        None => true,
                    }
                } else {
                    are_plain_letters(letter.encode_utf8(&mut [0; 4]))
                };
                if !plain {
                    self.fail(WHY);
                    return;
                }
            }
        }
    }

    fn shopt(&mut self, rest: &[Word]) {
        let (options, names): (Vec<&Word>, Vec<&Word>) =
            rest.iter().partition(|word| is_flag(word));
        let given = |letter: char| {
            options
                .iter()
                .any(|word| word.known().is_some_and(|text| text.contains(letter)))
        };
        let plain = |word: &&Word| {
            word.known().is_some_and(|name| {
                // Turning one of the shell's own off leaves it as it starts.
                (given('u') && !given('s') && !given('o'))
                    || is_plain_shopt(name)
                    || is_plain_setting(name)
            })
        };
        if !names.iter().all(plain) {
            self.fail("it changes how the shell reads a line");
        }
    }

    fn declare(&mut self, name: &str, rest: &[Word]) {
        for word in rest {
            if let Some(option) = word.known().filter(|text| text.starts_with(['-', '+'])) {
                // One evaluates whatever the variable is set to, and the other is
                // another name for a variable, except to `export`.
                if option.contains('i') || option.contains('n') && name != "export" {
                    self.fail("it declares a variable that bash evaluates");
                }
                continue;
            }
            let servo = self.declared(word);
            self.servo_env |= servo;
        }
    }

    /// Take in the variables a command puts its input in.
    fn assigned(&mut self, rest: &[Word], grammar: &Grammar, named: &str) {
        let Some(read) = all(rest, grammar) else {
            self.fail(NAME);
            return;
        };
        // What it runs for every line it reads.
        if read.has(&["C"]) {
            self.fail("it runs text for each line it reads");
        }
        for given in &read.options {
            if named.contains(given.name.as_str())
                && let Some(name) = &given.value
            {
                self.assigned_name(name);
            }
        }
        for name in read.operands {
            self.assigned_name(name);
        }
    }

    fn assigned_name(&mut self, word: &Word) {
        match word.known().filter(|name| is_name(name)) {
            Some(name) => {
                let servo = self.set(name, false);
                self.servo_env |= servo;
            }
            None => self.fail(NAME),
        }
    }

    fn printf(&mut self, rest: &[Word]) {
        let Some(first) = rest.first() else {
            return;
        };
        match first.known() {
            Some("-v") => {
                if let Some(name) = rest.get(1) {
                    self.assigned_name(name);
                }
            }
            Some(text) if text.starts_with("-v") => self.fail(NAME),
            Some(_) => {}
            // It may be `-v`, when there is something for that to name.
            None if first.is_operand() => {}
            None if rest.len() == 1 && first.is_one() => {}
            None => self.fail(NAME),
        }
    }

    /// `-v` looks at a variable, and evaluates a subscript in its name. So it must
    /// be certain which words are operators and what they are given.
    fn test(&mut self, rest: &[Word]) {
        const OPERATORS: [&str; 20] = [
            "=", "==", "!=", "=~", "<", ">", "-eq", "-ne", "-lt", "-le", "-gt", "-ge", "-ef",
            "-nt", "-ot", "-a", "-o", "(", ")", "!",
        ];
        for (index, word) in rest.iter().enumerate() {
            let next = rest.get(index + 1);
            let before_operator =
                next.is_none_or(|next| next.known().is_some_and(|text| OPERATORS.contains(&text)));
            let certain = match &word.text {
                Text::Known(text) if text == "-v" || text == "-R" => {
                    before_operator || next.and_then(Word::known).is_some_and(is_name)
                }
                Text::Known(_) | Text::Number => true,
                Text::One(lead) => !lead.is_empty() || before_operator,
                Text::Pattern(_) => word.is_operand(),
                Text::Many => false,
            };
            if !certain {
                self.fail("a test may look at a variable whose name is not plain");
            }
        }
    }
}

/// Whether a word is certainly an option.
fn is_flag(word: &Word) -> bool {
    word.known()
        .is_some_and(|text| text.starts_with('-') && text.len() > 1)
}

//! `servo completions`: the script a shell loads, and what the script asks on Tab.
//!
//! The script holds no command and no flag. It hands the words typed so far to
//! `servo completions <shell> -- <word>...`, which answers from the verb table, so
//! an update of Servo brings its own completions along. An answer is one line that
//! says its kind, `words`, `files`, or `dirs`, then a line for each word, with a tab
//! and what it is where the shell shows that. The two halves ship together, so that
//! form is no contract.
//!
//! A shell asks while a person types: whatever goes wrong answers with nothing.

mod about;
mod stored;

pub(crate) use about::is_usage;

use std::ffi::OsString;
use std::path::PathBuf;

use servo_agent_core::ConfigOverride;

use crate::args::{CompletionsArgs, Fail, HelpTopic};
use crate::out::Out;
use crate::takes::{Flag, Given, HELP, Value};
use crate::verbs::{self, Verb};

/// The shells a script is written for, in the order help names them.
pub(crate) const SHELLS: &[&str] = &["zsh", "bash", "fish"];

/// A shell that completes `servo`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shell {
    Zsh,
    Bash,
    Fish,
}

impl Shell {
    pub(crate) fn parse(name: &str) -> Option<Self> {
        match name {
            "zsh" => Some(Self::Zsh),
            "bash" => Some(Self::Bash),
            "fish" => Some(Self::Fish),
            _ => None,
        }
    }

    fn script(self) -> &'static str {
        match self {
            Self::Zsh => include_str!("completions/servo.zsh"),
            Self::Bash => include_str!("completions/servo.bash"),
            Self::Fish => include_str!("completions/servo.fish"),
        }
    }
}

/// Run one `servo completions` form.
pub(crate) fn run(args: CompletionsArgs) -> Result<u8, Fail> {
    let mut out = Out::stdout();
    match args {
        CompletionsArgs::Script(shell) => out.text(shell.script())?,
        CompletionsArgs::Answer { shell, words } => {
            let words: Vec<String> = words
                .into_iter()
                .map(OsString::into_string)
                .collect::<Result<_, _>>()
                .unwrap_or_default();
            let words = match shell {
                Shell::Bash => words.iter().map(|word| unquoted(word)).collect(),
                Shell::Zsh | Shell::Fish => words,
            };
            out.text(printed(shell, &complete(&words)))?;
        }
    }
    Ok(0)
}

/// A word that can stand where the cursor is, and what it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Candidate {
    word: String,
    about: String,
}

impl Candidate {
    fn new(word: impl Into<String>, about: impl Into<String>) -> Self {
        Self {
            word: word.into(),
            about: about.into(),
        }
    }
}

/// What can stand where the cursor is.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Offer {
    /// A path, which the shell completes itself.
    Files,
    Dirs,
    Words(Vec<Candidate>),
}

const NOTHING: Offer = Offer::Words(Vec::new());

fn printed(shell: Shell, offer: &Offer) -> String {
    let words = match offer {
        Offer::Files => return "files\n".to_owned(),
        Offer::Dirs => return "dirs\n".to_owned(),
        Offer::Words(words) => words,
    };
    let mut text = "words\n".to_owned();
    for Candidate { word, about } in words {
        // A line break would end the answer early, and no shell takes such a word.
        if word.is_empty() || word.chars().any(char::is_control) {
            continue;
        }
        text.push_str(word);
        // bash puts whatever it is given on the line.
        if shell != Shell::Bash && !about.is_empty() {
            text.push('\t');
            text.push_str(&about::one_line(about));
        }
        text.push('\n');
    }
    text
}

/// What the words before the cursor settled.
struct Typed {
    verb: &'static Verb,
    /// How many of the verb's own words were given.
    given: usize,
    /// Whether a flag stood after the verb, where no sub-command can follow it.
    flagged: bool,
    /// `--` ended the flags.
    ended: bool,
    /// The line asks for a page, so its words only name a command.
    help: bool,
    context: Context,
}

/// What the line says about where stored things are looked up.
#[derive(Default)]
struct Context {
    cwd: Option<PathBuf>,
    overrides: Vec<ConfigOverride>,
    model: Option<String>,
}

/// What completes the last of `words`, which follow `servo` on the line.
fn complete(words: &[String]) -> Offer {
    let Some((last, before)) = words.split_last() else {
        return NOTHING;
    };
    let mut typed = Typed {
        verb: &verbs::BARE,
        given: 0,
        flagged: false,
        ended: false,
        help: false,
        context: Context::default(),
    };
    let mut before = before.iter().peekable();
    while let Some(word) = before.next() {
        if typed.ended || !is_flag(word) {
            if !typed.word(word) {
                return NOTHING;
            }
            continue;
        }
        if word == "--" {
            typed.ended = true;
            continue;
        }
        let Some((flag, attached)) = typed.flag(word) else {
            return NOTHING;
        };
        let value = match (flag.value, attached) {
            (_, Some(attached)) => Some(attached.to_owned()),
            (Given::Never | Given::Attached(_), None) => None,
            (Given::Optional(_), None) => match before.peek() {
                Some(next) => (!is_flag(next)).then(|| before.next().cloned()).flatten(),
                // The cursor is on the word after the flag, which may be its value.
                None if !is_flag(last) => {
                    return typed.values_of(flag, last, "");
                }
                None => None,
            },
            (Given::Always(_), None) => match before.next() {
                Some(next) => Some(next.clone()),
                None => return typed.values_of(flag, last, ""),
            },
        };
        typed.note(flag, value);
    }
    typed.offer(last)
}

/// Whether `word` is read as a flag: `-` alone is standard input.
fn is_flag(word: &str) -> bool {
    word.len() > 1 && word.starts_with('-')
}

impl Typed {
    fn flags(&self) -> impl Iterator<Item = &'static Flag> {
        let flags = self.verb.takes.flags.iter().chain([&HELP]);
        flags.filter(|_| !self.help)
    }

    /// The flag `word` names, and the value attached to it.
    fn flag<'w>(&self, word: &'w str) -> Option<(&'static Flag, Option<&'w str>)> {
        if word.starts_with("--") {
            let (name, value) = match word.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (word, None),
            };
            let flag = self.flags().find(|flag| flag.names.contains(&name))?;
            return Some((flag, value));
        }
        // Short flags may be run together: the first that takes a value has the rest.
        let mut rest = word.strip_prefix('-')?;
        loop {
            let mut letters = rest.chars();
            let letter = letters.next()?;
            let flag = self
                .flags()
                .find(|flag| flag.names.contains(&format!("-{letter}").as_str()))?;
            rest = letters.as_str();
            if rest.is_empty() {
                return Some((flag, None));
            }
            if flag.value != Given::Never {
                return Some((flag, Some(rest.strip_prefix('=').unwrap_or(rest))));
            }
        }
    }

    /// Take in a flag before the cursor.
    fn note(&mut self, flag: &'static Flag, value: Option<String>) {
        let named = |name| flag.names.contains(&name);
        if named("-c") {
            let parsed = value.and_then(|text| ConfigOverride::parse(&text).ok());
            self.context.overrides.extend(parsed);
            return;
        }
        if named("--cwd") {
            self.context.cwd = value.map(|path| stored::expanded(&path));
            return;
        }
        if named("--model") {
            self.context.model = value;
        }
        self.flagged = true;
    }

    /// Take in a word before the cursor. False when no command reads it there.
    fn word(&mut self, word: &str) -> bool {
        if self.sub_commands() {
            let Some(verb) = verbs::resolve(self.verb.topic, word) else {
                return false;
            };
            self.verb = verb;
            self.help |= verb.takes.words == [Value::Command];
            self.flagged = false;
            return true;
        }
        self.given += 1;
        // Bare `servo` reads no word of its own.
        !self.help && *self.verb != verbs::BARE
    }

    /// Whether the next word names a sub-command: a flag of a listing that runs by
    /// default, or of the session bare `servo` opens, rules that out.
    fn sub_commands(&self) -> bool {
        !self.flagged && verbs::children(self.verb.topic).next().is_some()
    }

    fn offer(&self, last: &str) -> Offer {
        if !self.ended && last.starts_with('-') {
            if let Some((name, value)) = last.split_once('=') {
                return match self.flag(name) {
                    Some((flag, None)) => self.values_of(flag, value, &format!("{name}=")),
                    _ => NOTHING,
                };
            }
            return Offer::Words(self.flag_names(last));
        }
        let offer = if self.sub_commands() {
            Offer::Words(sub_commands(self.verb.topic, last))
        } else {
            let value = self.verb.takes.words.get(self.given).copied();
            self.values(value.unwrap_or(Value::Text), last)
        };
        // With nothing to say about the word itself, a Tab on an empty one shows the
        // flags that may stand there.
        match offer {
            Offer::Words(words) if words.is_empty() && last.is_empty() && !self.ended => {
                Offer::Words(self.flag_names(""))
            }
            offer => offer,
        }
    }

    /// The flags `typed` begins. A short one is offered where there is no long one,
    /// and otherwise only once it is typed whole.
    fn flag_names(&self, typed: &str) -> Vec<Candidate> {
        let mut names = Vec::new();
        for flag in self.flags() {
            let about = self.about(flag);
            for (at, name) in flag.names.iter().enumerate() {
                let shown = name.starts_with("--") || at == 0 || *name == typed;
                if shown && name.starts_with(typed) {
                    names.push(Candidate::new(*name, about.clone()));
                }
            }
        }
        names
    }

    /// What `flag` does. A command that runs a listing by default takes the listing's
    /// flags, and it is the listing's page that describes them.
    fn about(&self, flag: &Flag) -> String {
        if flag.names == HELP.names {
            return "Show this command's help".to_owned();
        }
        let under = verbs::children(self.verb.topic).map(|verb| verb.help);
        [self.verb.help]
            .into_iter()
            .chain(under)
            .map(|page| about::flag(page, flag))
            .find(|about| !about.is_empty())
            .unwrap_or_default()
    }

    /// What completes `typed` as the value of `flag`, each word after `prefix`.
    fn values_of(&self, flag: &Flag, typed: &str, prefix: &str) -> Offer {
        let (Given::Attached(value) | Given::Optional(value) | Given::Always(value)) = flag.value
        else {
            return NOTHING;
        };
        match self.values(value, typed) {
            Offer::Words(mut words) => {
                for candidate in &mut words {
                    candidate.word.insert_str(0, prefix);
                }
                Offer::Words(words)
            }
            paths => paths,
        }
    }

    fn values(&self, value: Value, typed: &str) -> Offer {
        let words = match value {
            Value::Text => return NOTHING,
            Value::File => return Offer::Files,
            Value::Dir => return Offer::Dirs,
            Value::OneOf(words) => words.iter().map(|word| Candidate::new(*word, "")).collect(),
            stored => stored::find(stored, typed, &self.context).unwrap_or_default(),
        };
        Offer::Words(beginning(words, typed))
    }
}

/// The commands under `parent` that `typed` begins. An alias is offered only when no
/// command's own name fits, so that one command is not listed twice.
fn sub_commands(parent: HelpTopic, typed: &str) -> Vec<Candidate> {
    let page = verbs::page(parent).map_or("", |verb| verb.help);
    // `help` opens the root page, so it is no child of it.
    let verbs = || {
        verbs::VERBS
            .iter()
            .filter(move |verb| verb.parent == parent && verbs::is_listed(verb))
    };
    let named = |name: &str, verb: &Verb| Candidate::new(name, about::command(page, verb.name));
    let names = verbs().map(|verb| named(verb.name, verb)).collect();
    let names = beginning(names, typed);
    if !names.is_empty() {
        return names;
    }
    let aliases = verbs()
        .flat_map(|verb| verb.aliases.iter().map(move |alias| named(alias, verb)))
        .collect();
    beginning(aliases, typed)
}

fn beginning(mut words: Vec<Candidate>, typed: &str) -> Vec<Candidate> {
    words.retain(|candidate| candidate.word.starts_with(typed));
    words
}

/// A word as bash hands it over, without its quotes and backslashes.
fn unquoted(word: &str) -> String {
    let mut plain = String::with_capacity(word.len());
    let mut quote = None;
    let mut letters = word.chars();
    while let Some(letter) = letters.next() {
        match (quote, letter) {
            (None, '\'' | '"') => quote = Some(letter),
            (Some(open), _) if letter == open => quote = None,
            (None | Some('"'), '\\') => plain.extend(letters.next()),
            _ => plain.push(letter),
        }
    }
    plain
}

#[cfg(test)]
mod tests;

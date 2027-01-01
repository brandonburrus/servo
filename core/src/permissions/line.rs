//! What a line holds, once it has been read.

use std::path::PathBuf;

use servo_agent_plugin_sdk::PermissionAccess;

/// Where something is in the line, in bytes.
pub(crate) type Span = (usize, usize);

/// The folders a relative path may start from at one point of a line. `None` is
/// one that is known only when the line runs.
pub(crate) type Places = Vec<Option<PathBuf>>;

/// What is known of a word before the line runs.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Text {
    /// Exactly this, with its quotes removed.
    Known(String),
    /// A pattern bash matches against files. What was quoted in it is escaped
    /// with a backslash.
    Pattern(String),
    /// One word nobody knows yet, that starts with this.
    One(String),
    /// One number nobody knows yet.
    Number,
    /// Any number of words, and any words.
    Many,
}

/// One word of a command.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Word {
    pub(crate) text: Text,
    /// Where it is written in the line, when it is there as written.
    pub(crate) at: Option<Span>,
}

impl Word {
    pub(crate) fn new(text: Text, at: Option<Span>) -> Self {
        Self { text, at }
    }

    pub(crate) fn known(&self) -> Option<&str> {
        match &self.text {
            Text::Known(text) => Some(text),
            _ => None,
        }
    }

    /// The text it certainly starts with, when it is certainly not several words
    /// that each start differently. A pattern's words all start as it does.
    pub(crate) fn lead(&self) -> &str {
        match &self.text {
            Text::Known(text) | Text::One(text) => text,
            Text::Pattern(pattern) => {
                &pattern[..pattern.find(['*', '?', '[', '\\']).unwrap_or(pattern.len())]
            }
            Text::Number | Text::Many => "",
        }
    }

    /// Whether no program can take what this comes to for an option.
    pub(crate) fn is_operand(&self) -> bool {
        match &self.text {
            Text::Known(text) => text == "-" || !text.starts_with('-'),
            _ => !self.lead().is_empty() && !self.lead().starts_with('-'),
        }
    }

    /// Whether it is certainly one word, whatever that turns out to be.
    pub(crate) fn is_one(&self) -> bool {
        matches!(self.text, Text::Known(_) | Text::One(_) | Text::Number)
    }
}

/// One command of a line, or one that another command of it starts.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct LineCommand {
    /// Its words, never none, the first of them known.
    pub(crate) words: Vec<Word>,
    pub(crate) places: Places,
    /// Nothing it prints is sent to a file.
    pub(crate) quiet: bool,
    /// A `SERVO_` variable is changed or missing for it.
    pub(crate) servo_env: bool,
    /// What the line itself gives it to read.
    pub(crate) input: LineInput,
}

/// What a command of a line reads from its standard input, as far as the line says.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum LineInput {
    /// The line writes none out for it. A pipe or a file may still have some.
    #[default]
    Unwritten,
    /// A here-document or here-string with nothing left to expand.
    Written(String),
    /// One with something in it that is known only when the line runs.
    Unknown,
}

impl LineInput {
    /// Whether a command that was given `stdin` read nothing but what this says.
    pub(crate) fn is(&self, stdin: &[u8]) -> bool {
        // Bash ends a here-string with a line break of its own.
        fn body(bytes: &[u8]) -> &[u8] {
            bytes.strip_suffix(b"\n").unwrap_or(bytes)
        }
        match self {
            Self::Written(text) => body(text.as_bytes()) == body(stdin),
            Self::Unwritten | Self::Unknown => stdin.is_empty(),
        }
    }
}

impl LineCommand {
    pub(crate) fn name(&self) -> &str {
        self.words.first().and_then(Word::known).unwrap_or_default()
    }

    /// Its words as an entry is matched against them. `None` is one that is known
    /// only when the line runs, and may turn out to be any number of words.
    pub(crate) fn argv(&self) -> Vec<Option<String>> {
        self.words
            .iter()
            .map(|word| word.known().map(str::to_owned))
            .collect()
    }

    pub(crate) fn span(&self) -> Option<Span> {
        let (start, first_end) = self.words.first()?.at?;
        let end = self
            .words
            .iter()
            .filter_map(|word| word.at)
            .map(|(_, end)| end)
            .max()
            .unwrap_or(first_end);
        (start <= end).then_some((start, end))
    }
}

/// A file a line sends something to or takes something from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Redirect {
    pub(crate) target: Word,
    pub(crate) access: PermissionAccess,
    pub(crate) places: Places,
    /// It belongs to no command that could be asked about for it, as in `> file`.
    pub(crate) bare: bool,
}

/// Everything read from a line. It holds what could be read even when some of it
/// could not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Reading {
    pub(crate) commands: Vec<LineCommand>,
    pub(crate) redirects: Vec<Redirect>,
    /// The functions the line defines.
    pub(crate) functions: Vec<String>,
    /// A function that pipes itself into itself, which never ends.
    pub(crate) copies_itself: Option<String>,
    /// The line sets a variable.
    pub(crate) assigns: bool,
    /// Why nobody can say everything the line runs.
    pub(crate) unreadable: Option<String>,
    /// The line runs `nohup` itself.
    pub(crate) nohup: bool,
    /// Something it sends to the background with `&` is not waited for or killed later
    /// in the line.
    pub(crate) left_running: bool,
    /// Where its comments are, those in code that the line passes on included.
    pub(crate) comments: Vec<Span>,
}

impl Reading {
    /// Whether the line leaves a process behind that nothing keeps track of. A line that
    /// could not be read whole may still wait for what it sends to the background.
    pub(crate) fn leaves_a_process(&self) -> bool {
        self.nohup || (self.left_running && self.unreadable.is_none())
    }

    /// `line`, which this was read from, without its comments.
    pub(crate) fn without_comments(&self, line: &str) -> String {
        let mut comments = self.comments.clone();
        comments.sort_unstable();
        let mut kept = String::new();
        let mut from = 0;
        for (start, end) in comments {
            if start >= from
                && let Some(before) = line.get(from..start)
            {
                kept.push_str(before.trim_end_matches([' ', '\t']));
                from = end;
            }
        }
        kept.push_str(line.get(from..).unwrap_or_default());
        kept.trim().to_owned()
    }
}

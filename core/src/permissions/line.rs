//! Reading a line into the commands it runs and the files it names.

/// One command in a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LineCommand {
    /// Its words with quotes removed. `None` is one that is known only when the
    /// line runs, and may turn out to be any number of words.
    pub(crate) words: Vec<Option<String>>,
    /// Where it is in the line, in bytes, when it is there as written.
    pub(crate) span: Option<(usize, usize)>,
}

/// What reading a line came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Reading {
    Read(Vec<LineCommand>),
    /// Nobody can say what the line runs, for the reason given.
    Unreadable(String),
}

/// Read `line`.
pub(crate) fn read(line: &str) -> Reading {
    let mut commands = Vec::new();
    let mut start = 0;
    for piece in line.split_inclusive(['&', ';', '|', '\n']) {
        let end = start + piece.len();
        let text = piece.trim_end_matches(['&', ';', '|', '\n']);
        let lead = text.len() - text.trim_start().len();
        let text = text.trim();
        if text.contains([
            '$', '`', '(', ')', '{', '}', '<', '>', '"', '\'', '\\', '=', '#',
        ]) {
            return Reading::Unreadable("it uses more of the shell than is read here".to_owned());
        }
        if !text.is_empty() {
            commands.push(LineCommand {
                words: text
                    .split_whitespace()
                    .map(|word| Some(word.to_owned()))
                    .collect(),
                span: Some((start + lead, start + lead + text.len())),
            });
        }
        start = end;
    }
    Reading::Read(commands)
}

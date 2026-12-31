//! `read`: the files that an agent without a shell can look into.
//!
//! Long output is saved in the session's `outputs/`, and a skill names the files beside it.
//! Without a shell nothing else opens them, and this opens nothing else.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use servo_agent_sdk::{Command, CommandEffect, CommandIo, CommandSpec, Error, Invocation, Result};
use tokio::io::AsyncWriteExt as _;

pub(super) const NAME: &str = "read";

const SUMMARY: &str = "Read a file of a skill, or long output that was saved";

const HELP: &str = "\
read <file> [--from <byte> | --line <line>]

Prints a part of a file, and how to go on where there is more. A file is one of a skill, by its
whole path, or saved output, such as outputs/bash-1.txt. No other file can be read.";

/// The session's folder for output that was too long to show.
const OUTPUTS: &str = "outputs";

/// The most bytes printed at once. A call shows that much without cutting it again.
const PART: usize = 12_000;

pub(super) struct Read {
    skills: Vec<PathBuf>,
}

impl Read {
    pub(super) fn new(skills: Vec<PathBuf>) -> Self {
        Self { skills }
    }

    fn print(&self, invocation: &Invocation) -> std::result::Result<String, String> {
        let (file, from) = asked(&invocation.argv)?;
        let session = invocation
            .session
            .as_ref()
            .and_then(|session| session.dir());
        let path = self.find(file, session.as_deref())?;
        let bytes = std::fs::read(&path).map_err(|error| format!("{file}: {error}"))?;
        let from = match from {
            From::Byte(at) => at,
            From::Line(line) => start_of(file, &bytes, line)?,
        };
        part(file, &bytes, from)
    }

    /// Where `file` really is, when that is inside one of the folders.
    fn find(&self, file: &str, session: Option<&Path>) -> std::result::Result<PathBuf, String> {
        let asked = Path::new(file);
        let asked = match session {
            Some(session) if asked.is_relative() => session.join(asked),
            _ => asked.to_path_buf(),
        };
        let real = std::fs::canonicalize(&asked).ok();
        let outputs = session.map(|session| session.join(OUTPUTS));
        let mut folders = self.skills.iter().chain(&outputs);
        real.filter(|real| {
            let holds = |folder: &PathBuf| {
                std::fs::canonicalize(folder).is_ok_and(|folder| real.starts_with(folder))
            };
            real.is_file() && folders.any(holds)
        })
        // The same for one that is somewhere else, so that nobody learns what is there.
        .ok_or_else(|| format!("{file} is no file of a skill and no saved output"))
    }
}

/// Where in a file to begin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum From {
    Byte(usize),
    /// Counted from 1.
    Line(usize),
}

/// The byte that `line` of `file` begins with.
fn start_of(file: &str, bytes: &[u8], line: usize) -> std::result::Result<usize, String> {
    let before = line.checked_sub(1).ok_or("lines are counted from 1")?;
    if before == 0 {
        return Ok(0);
    }
    let ends = bytes.iter().enumerate().filter(|(_, byte)| **byte == b'\n');
    let start = ends.map(|(at, _)| at + 1).nth(before - 1);
    start
        .filter(|start| *start < bytes.len())
        .ok_or_else(|| format!("{file} has no line {line}"))
}

/// The file and the place in it that `argv` names.
fn asked(argv: &[String]) -> std::result::Result<(&str, From), String> {
    let words: Vec<&str> = argv.iter().map(String::as_str).collect();
    match words.as_slice() {
        [file] if !file.starts_with("--") => Ok((file, From::Byte(0))),
        [file, "--from", from] | ["--from", from, file] => {
            let from = from
                .parse()
                .map_err(|_| format!("--from takes a number of bytes, not {from}"))?;
            Ok((file, From::Byte(from)))
        }
        [file, "--line", line] | ["--line", line, file] => {
            let line = line
                .parse()
                .map_err(|_| format!("--line takes a number, not {line}"))?;
            Ok((file, From::Line(line)))
        }
        _ => Err("it takes one file, and --from with a byte or --line with a line".to_owned()),
    }
}

/// What `file` holds after the first `from` bytes, up to the most that is shown.
fn part(file: &str, bytes: &[u8], from: usize) -> std::result::Result<String, String> {
    if bytes.contains(&0) {
        return Err(format!("{file} is not text"));
    }
    if from > 0 && from >= bytes.len() {
        return Err(format!("{file} has {} bytes", bytes.len()));
    }
    let rest = &bytes[from.min(bytes.len())..];
    if rest.len() <= PART {
        return Ok(ended(&String::from_utf8_lossy(rest)));
    }
    let shown = &rest[..PART];
    // Up to the end of a line, or of a character when the line is longer than a part.
    let end = shown
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map(|at| at + 1)
        .or_else(|| {
            (1..=PART)
                .rev()
                .find(|at| rest[*at] & 0b1100_0000 != 0b1000_0000)
        })
        .unwrap_or(PART);
    let next = from + end;
    let text = ended(&String::from_utf8_lossy(&rest[..end]));
    let whole = bytes.len();
    Ok(format!(
        "{text}[bytes {from} to {next} of {whole}. Go on with: read {file} --from {next}]\n"
    ))
}

fn ended(text: &str) -> String {
    match text.is_empty() || text.ends_with('\n') {
        true => text.to_owned(),
        false => format!("{text}\n"),
    }
}

#[async_trait]
impl Command for Read {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new(NAME, SUMMARY, HELP)
    }

    fn has_network(&self) -> bool {
        false
    }

    async fn effect(&self, _argv: &[String]) -> CommandEffect {
        CommandEffect::Session
    }

    fn honors_read_only(&self) -> bool {
        true
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let written = match self.print(&invocation) {
            Ok(text) => io.stdout().write_all(text.as_bytes()).await.map(|()| 0),
            Err(problem) => {
                let problem = format!("error: {problem}\n");
                let written = io.stderr().write_all(problem.as_bytes()).await;
                written.map(|()| 1)
            }
        };
        written.map_err(|error| Error::Other(format!("could not write the output: {error}")))
    }
}

#[cfg(test)]
mod tests;

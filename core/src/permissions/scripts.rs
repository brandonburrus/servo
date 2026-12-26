//! What else a line names that helps to judge it: the scripts it runs and the hosts
//! it talks to.

use std::path::PathBuf;

use super::line::{LineCommand, Reading, Word};
use super::links::plain;

/// Programs that run the file they are given.
const RUNNERS: [&str; 17] = [
    ".", "bash", "bun", "dash", "deno", "ksh", "lua", "node", "perl", "php", "python", "python3",
    "ruby", "sh", "source", "ts-node", "zsh",
];

/// The files the commands of a line run as scripts. None of them has been looked at.
pub(super) fn run_by(reading: &Reading) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for command in &reading.commands {
        let Some(script) = script(command) else {
            continue;
        };
        for place in command.places.iter().flatten() {
            let file = plain(&place.join(script));
            if !files.contains(&file) {
                files.push(file);
            }
        }
    }
    files
}

fn script(command: &LineCommand) -> Option<&str> {
    let name = command.name();
    let program = name.rsplit('/').next().unwrap_or(name);
    if !RUNNERS.contains(&program) {
        // One run by its path. Whether it is text is seen when it is read.
        return name.contains('/').then_some(name);
    }
    let mut words = command.words[1..].iter().filter(|word| {
        // The verb of `deno run x` and `bun run x`.
        !(matches!(program, "deno" | "bun") && word.known() == Some("run"))
    });
    let first = words.find(|word| word.is_operand())?.known()?;
    // Code given on the line, or a module found by its name.
    let given = command
        .words
        .iter()
        .filter_map(Word::known)
        .take_while(|word| *word != first)
        .any(|word| matches!(word, "-c" | "-e" | "-m" | "-p" | "--eval" | "--print"));
    (!given).then_some(first)
}

/// The hosts in the addresses a line spells out, such as `https://example.com/x`.
pub(super) fn hosts(reading: &Reading) -> Vec<String> {
    let mut hosts = Vec::new();
    for word in reading.commands.iter().flat_map(|command| &command.words) {
        let text = word.lead();
        for (at, _) in text.match_indices("://") {
            let rest = &text[at + 3..];
            let end = rest.find(|c: char| matches!(c, '/' | '?' | '#') || c.is_whitespace());
            // One the shell completes when the line runs is not known yet.
            if end.is_none() && word.known().is_none() {
                continue;
            }
            let end = end.unwrap_or(rest.len());
            let host = rest[..end].rsplit('@').next().unwrap_or_default();
            if !host.is_empty() && !hosts.iter().any(|known| known == host) {
                hosts.push(host.to_owned());
            }
        }
    }
    hosts
}

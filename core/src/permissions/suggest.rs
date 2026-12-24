//! The glob a question about a command offers to remember.

use servo_agent_sdk::CommandGlob;

/// Commands whose first argument is a file, a text, or another command, and not
/// a subcommand.
const PLAIN: [&str; 62] = [
    ".", "[", "awk", "bash", "builtin", "cat", "cd", "chmod", "chown", "command", "cp", "curl",
    "cut", "date", "dd", "diff", "dirname", "du", "echo", "env", "eval", "exec", "export", "file",
    "find", "grep", "gzip", "head", "install", "jq", "kill", "ln", "ls", "mkdir", "mv", "nice",
    "node", "nohup", "open", "perl", "printf", "python", "python3", "rg", "rm", "rmdir", "rsync",
    "ruby", "sed", "sh", "sort", "source", "ssh", "stat", "sudo", "tail", "tee", "time", "touch",
    "wc", "which", "xargs",
];

/// Package runners, where the word after `run` is what matters.
const RUNNERS: [&str; 4] = ["bun", "npm", "pnpm", "yarn"];

/// A glob for a command: its name and its subcommand, or its name alone. `None`
/// when no glob names it. `name` is how the command is named in it.
pub(super) fn suggested(name: &str, words: &[Option<String>]) -> Option<String> {
    let program = name.rsplit('/').next().unwrap_or(name);
    let mut parts = vec![name];
    if !PLAIN.contains(&program) {
        let most = if RUNNERS.contains(&program) && word(words, 1) == Some("run") {
            2
        } else {
            1
        };
        parts.extend((1..=most).map_while(|at| word(words, at).filter(|it| is_subcommand(it))));
    }
    if parts[0].contains('*') || parts[0].contains(char::is_whitespace) {
        return None;
    }
    let glob = parts.join(" ");
    // Something odd in the name can still make a glob that does not name it.
    CommandGlob::parse(&glob)
        .is_ok_and(|glob| glob.covers(words))
        .then_some(glob)
}

fn word(words: &[Option<String>], at: usize) -> Option<&str> {
    words.get(at)?.as_deref()
}

/// Whether a word reads as the name of an action, and not as an option, a path,
/// or a number.
fn is_subcommand(word: &str) -> bool {
    word.starts_with(|first: char| first.is_ascii_alphabetic())
        && word
            .chars()
            .all(|letter| letter.is_ascii_alphanumeric() || "-_:".contains(letter))
}

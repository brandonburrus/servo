//! A command that the owner wants to run each time, and the hook that runs it.
//!
//! The model only picks it from a list that code made: the commands that ran and passed in the
//! session, or those that the project has. So none comes from its own words. A hook gets no shell, so the command has to be plain words.

use servo_agent_plugin_sdk::{CommandHook, display_safe};

use crate::jobs::NO_STEPS;
use crate::text::Text;
use crate::weaken::{masked, runs_as_somebody, turns_off};

/// When a suggested hook runs.
pub(crate) const EVENT: &str = "turn_end";
/// The most bytes of commands that a call picks from.
pub(crate) const ROOM: usize = 4 * 1024;
/// The longest command, in characters.
const LONGEST: usize = 200;
/// What reaches past the files of the project, or gets a program first.
const REACHES: &[&str] = &[
    "git", "gh", "glab", "rm", "curl", "wget", "ssh", "scp", "rsync", "npx", "bunx", "uvx", "pnpx",
    "dlx", "export", "source", "eval", "exec", "set",
];

/// The hook that runs `line`, or why none can.
pub(crate) fn hook_of(line: &str) -> Result<CommandHook, String> {
    let is_plain = |c: char| c.is_alphanumeric() || " ./_:@%+,=-".contains(c);
    if line.chars().count() > LONGEST || display_safe(line) != line || !line.chars().all(is_plain) {
        return Err(
            "No shell reads the command of a hook, so it can only have plain words, without \
             quotes, variables, or a second command."
                .to_owned(),
        );
    }
    let mut words = line.split_whitespace().map(str::to_owned);
    let program = words.next().unwrap_or_default();
    let is_named = !program.contains('/') && program.starts_with(char::is_alphanumeric);
    if program.contains('=') || !(is_named || program.starts_with('/')) {
        return Err(
            "The command of a hook starts with the name of a program or its whole path.".to_owned(),
        );
    }
    Ok(CommandHook::new(EVENT, program, words.collect()))
}

/// Whether a hook that runs `line` may be suggested, as far as its words tell.
pub(crate) fn may_run(line: &str) -> bool {
    let Ok(hook) = hook_of(line) else {
        return false;
    };
    let program = hook.command.rsplit('/').next().unwrap_or_default();
    !NO_STEPS.contains(&program)
        && !REACHES.contains(&program)
        && !runs_as_somebody(program)
        && !program.starts_with("mcp-")
        && masked(line) == line
        && turns_off(line, "").is_none()
}

/// The commands in `text` that passed and that a hook could run, the latest first.
pub(crate) fn candidates(text: &Text) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut room = ROOM;
    let commands: Vec<_> = text.commands_after(0).collect();
    for command in commands.into_iter().rev() {
        let line = command
            .line
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if command.passed == Some(true) && may_run(&line) && !found.contains(&line) {
            let Some(left) = room.checked_sub(line.len()) else {
                break;
            };
            room = left;
            found.push(line);
        }
    }
    found
}

#[cfg(test)]
mod tests;

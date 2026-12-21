//! What the surface says after it stops drawing: the two-line failure shape and
//! the line naming where the session went.
//!
//! `Error:` is red and `Hint:` is dim, the way the command line says them: a
//! failure is one block, and the fix steps back behind the problem. A command a
//! reader is meant to type takes the accent, the same cyan the surface gives a
//! `$`. The escapes are written here rather than shared with the binary because a
//! frontend owns its own exit messages, and `servo-agent-sdk` is the plugin
//! contract, not a toolkit both sides draw from; the one line both sides print is
//! one function on each side so no site can spell it differently.

use std::ffi::OsStr;
use std::fmt::Display;
use std::io::IsTerminal;
use std::sync::OnceLock;

const RED: &str = "\x1b[31m";
const DIM: &str = "\x1b[2m";
const CYAN: &str = "\x1b[36m";
const RESET: &str = "\x1b[0m";

/// The problem line: `Error:` and the text, red on a terminal that takes color.
pub(crate) fn error(text: impl Display) -> String {
    line("Error: ", RED, &text)
}

/// The fix line: `Hint:` and the text, dim on a terminal that takes color.
pub(crate) fn hint(text: impl Display) -> String {
    line("Hint: ", DIM, &text)
}

/// The parting line: `Resume with:` and the command to type, the command and the
/// id it carries in the accent, because the one thing a reader has to copy should
/// not be the least marked thing on the line.
pub(crate) fn resume(id: impl Display) -> String {
    naming("Resume with: ", format_args!("servo session resume {id}"))
}

/// A line that ends by naming a command to type: the prose stays plain and the
/// command takes the accent. The shape rather than the sentence, so a second line
/// that names something to run cannot spell the accent differently.
pub(crate) fn naming(words: &str, command: impl Display) -> String {
    render_naming(words, &command, color_on())
}

fn render_naming(words: &str, command: &dyn Display, color_on: bool) -> String {
    match color_on {
        true => format!("{words}{CYAN}{command}{RESET}"),
        false => format!("{words}{command}"),
    }
}

fn line(label: &str, color: &str, text: &dyn Display) -> String {
    render(label, color, text, color_on())
}

fn render(label: &str, color: &str, text: &dyn Display, color_on: bool) -> String {
    match color_on {
        true => format!("{color}{label}{text}{RESET}"),
        false => format!("{label}{text}"),
    }
}

/// Whether color belongs on stderr, read once: a process's terminal does not
/// change under it.
fn color_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        // A test binary's stderr is the harness's, and an escape in a rendered
        // line an assertion reads would make the test depend on where it ran.
        if cfg!(test) {
            return false;
        }
        if std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty()) {
            return false;
        }
        if std::env::var_os("TERM").is_some_and(|term| term.as_os_str() == OsStr::new("dumb")) {
            return false;
        }
        std::io::stderr().is_terminal()
    })
}

#[cfg(test)]
mod tests;

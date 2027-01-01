//! What the surface says after it stops drawing: the two-line failure shape and
//! the line naming where the session went.
//!
//! The colours are the roles of the palette the surface drew with: `Error:` is
//! the alert role and `Hint:` the dim one, the way the command line says them: a
//! failure is one block, and the fix steps back behind the problem. A command a
//! reader is meant to type takes the accent. The command line paints its own
//! lines from the same palette; a frontend owns its own exit messages, so the
//! one line both sides print is one function on each side.

use std::ffi::OsStr;
use std::fmt::Display;
use std::io::IsTerminal;
use std::sync::OnceLock;

use servo_agent_plugin_sdk::palette::{Palette, Role};
use servo_agent_plugin_sdk::{Machine, SessionId};

use crate::view::plain_feedback;

const RESET: &str = "\x1b[0m";

/// The problem line: `Error:` and the text as plain prose.
pub(crate) fn error(palette: &Palette, text: impl Display) -> String {
    let text = plain_feedback(&text.to_string());
    render(&on_stderr(palette), Role::Alert, "Error: ", &text)
}

/// The fix line: `Hint:` and the text as plain prose.
pub(crate) fn hint(palette: &Palette, text: impl Display) -> String {
    let text = plain_feedback(&text.to_string());
    render(&on_stderr(palette), Role::Dim, "Hint: ", &text)
}

/// The parting line: `Resume with:` and the command to type, the command and the
/// id it carries in the accent, because the one thing a reader has to copy should
/// not be the least marked thing on the line.
pub(crate) fn resume(palette: &Palette, id: &SessionId, machine: Option<&Machine>) -> String {
    naming(palette, "Resume with: ", resumes(id, machine))
}

/// The command that opens the session `id` again, which is on `machine` if it is not on this
/// one.
fn resumes(id: &SessionId, machine: Option<&Machine>) -> String {
    machine.map_or_else(
        || format!("servo session resume {id}"),
        |machine| machine.comes_back(id),
    )
}

/// The parting line for a session that goes on: `words`, how to come back to it, and the
/// command to type, marked as [`resume`] marks it.
pub(crate) fn come_back(
    palette: &Palette,
    words: &str,
    id: &SessionId,
    machine: Option<&Machine>,
) -> String {
    let words = format!("{words} Come back with: ");
    naming(palette, &words, resumes(id, machine))
}

/// A line that ends by naming a command to type: the prose stays plain and the
/// command takes the accent. The shape rather than the sentence, so a second line
/// that names something to run cannot spell the accent differently.
pub(crate) fn naming(palette: &Palette, words: &str, command: impl Display) -> String {
    render_naming(&on_stderr(palette), words, &command)
}

fn render_naming(palette: &Palette, words: &str, command: &dyn Display) -> String {
    format!("{words}{}", painted(palette, Role::Accent, command))
}

fn render(palette: &Palette, role: Role, label: &str, text: &dyn Display) -> String {
    painted(palette, role, &format_args!("{label}{text}"))
}

fn painted(palette: &Palette, role: Role, text: &dyn Display) -> String {
    let open = palette.ansi(role);
    if open.is_empty() {
        text.to_string()
    } else {
        format!("{open}{text}{RESET}")
    }
}

/// `palette` as stderr takes it: plain unless it is a terminal that takes color.
fn on_stderr(palette: &Palette) -> Palette {
    palette.clone().with_colour(color_on())
}

/// Whether color belongs on stderr, read once: a process's terminal does not
/// change under it. `NO_COLOR` is the palette's to honour.
fn color_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        // A test binary's stderr is the harness's, and an escape in a rendered
        // line an assertion reads would make the test depend on where it ran.
        if cfg!(test) {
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

//! The two-line failure shape, as the surface says it after it stops drawing.
//!
//! `error:` is red and `hint:` is dim, the way the command line says them: a
//! failure is one block, and the fix steps back behind the problem. The escapes
//! are written here rather than shared with the binary because a frontend owns
//! its own exit messages, and `servo-plugin-api` is the plugin contract, not a
//! toolkit both sides draw from.

use std::ffi::OsStr;
use std::fmt::Display;
use std::io::IsTerminal;
use std::sync::OnceLock;

const RED: &str = "\x1b[31m";
const DIM: &str = "\x1b[2m";
const RESET: &str = "\x1b[0m";

/// The problem line: `error:` and the text, red on a terminal that takes color.
pub(crate) fn error(text: impl Display) -> String {
    line("error: ", RED, &text)
}

/// The fix line: `hint:` and the text, dim on a terminal that takes color.
pub(crate) fn hint(text: impl Display) -> String {
    line("hint: ", DIM, &text)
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
mod tests {
    use super::*;

    /// The hint starts a line of its own at the margin: an indent here is the
    /// shape this surface stopped saying.
    #[test]
    fn a_line_is_the_label_and_the_text() {
        assert_eq!(
            render("error: ", RED, &"no session", false),
            "error: no session"
        );
        assert_eq!(render("hint: ", DIM, &"pass -m", false), "hint: pass -m");
    }

    #[test]
    fn color_wraps_the_whole_line_and_resets_after_it() {
        assert_eq!(
            render("error: ", RED, &"no session", true),
            "\x1b[31merror: no session\x1b[0m"
        );
        assert_eq!(
            render("hint: ", DIM, &"pass -m", true),
            "\x1b[2mhint: pass -m\x1b[0m"
        );
    }
}

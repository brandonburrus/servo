//! The color of the two-line error shape.
//!
//! `error:` is red and `hint:` is dim, so a failure reads as one block and the
//! fix steps back behind the problem. Color is decided once, from the stream
//! every one of these lines goes to: a pipe, `NO_COLOR`, or a `dumb` terminal
//! gets the plain text it can parse.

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
        // `NO_COLOR` is the cross-tool convention: set to anything, and the
        // escapes are off — the person's terminal may be the terminal, but their
        // terminal does not want them.
        if std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty()) {
            return false;
        }
        // `dumb` is a terminal only in name: it prints the escapes as text.
        if std::env::var_os("TERM").is_some_and(|term| term.as_os_str() == OsStr::new("dumb")) {
            return false;
        }
        std::io::stderr().is_terminal()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_the_label_and_the_text() {
        assert_eq!(
            render("error: ", RED, &"no model", false),
            "error: no model"
        );
        assert_eq!(render("hint: ", DIM, &"pass -m", false), "hint: pass -m");
    }

    #[test]
    fn color_wraps_the_whole_line_and_resets_after_it() {
        assert_eq!(
            render("error: ", RED, &"no model", true),
            "\x1b[31merror: no model\x1b[0m"
        );
        assert_eq!(
            render("hint: ", DIM, &"pass -m", true),
            "\x1b[2mhint: pass -m\x1b[0m"
        );
    }
}

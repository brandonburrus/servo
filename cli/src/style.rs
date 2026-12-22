//! The colour of what the command line says on its way in and out.
//!
//! Every hue is a role of the palette the surface draws with, so `Error:`,
//! `warning:`, and a run's blocks come from one theme, with its sixteen-colour
//! fallback. `Error:` is the alert role and `Hint:` the dim one, so a failure
//! reads as one block and the fix steps back behind the problem. Values a reader
//! may need to identify or type — commands, flags, keys, secret names — take the
//! accent. Source prose marks one with backticks; rendering turns each into an
//! accented span inside any outer tone and strips the ticks when colour is off,
//! so a pipe, `NO_COLOR`, or a `dumb` terminal gets plain text and never the
//! markup. The decision is per stream: stderr for failures and hints, stdout for
//! values a command prints.

use std::ffi::OsStr;
use std::fmt::Display;
use std::io::IsTerminal;
use std::sync::OnceLock;

use servo_agent_sdk::palette::{Palette, Role, Theme};

const RESET: &str = "\x1b[0m";

static THEME: OnceLock<Theme> = OnceLock::new();

/// Say everything from here on in `theme`, the one the loaded config names. The
/// first call wins: a process speaks for one workspace.
pub(crate) fn adopt(theme: &Theme) {
    let _ = THEME.set(theme.clone());
}

/// The theme of the words: the adopted one, else the terminal's own colours,
/// which suit either background while no config has said which it is.
fn theme_of_words(adopted: Option<&Theme>) -> Theme {
    adopted
        .cloned()
        .or_else(|| Theme::builtin("ansi"))
        .unwrap_or_default()
}

/// The problem line: `Error:` and the text.
pub(crate) fn error(text: impl Display) -> String {
    words(color_on()).error(text)
}

/// The fix line: `Hint:` and the text.
pub(crate) fn hint(text: impl Display) -> String {
    words(color_on()).hint(text)
}

/// Text written to stdout, with inline values coloured for stdout's terminal.
pub(crate) fn stdout(text: impl Display) -> String {
    words(stdout_color_on()).values(text)
}

/// Text written to stderr, with inline values coloured for stderr's terminal.
pub(crate) fn stderr(text: impl Display) -> String {
    words(color_on()).values(text)
}

fn words(colour: bool) -> Ink {
    Ink::new(&theme_of_words(THEME.get()), colour)
}

/// The roles one stream is written in. A stream that takes no colour gets every
/// line plain; glyphs and indentation carry the structure either way.
pub(crate) struct Ink {
    palette: Palette,
}

impl Ink {
    /// `theme` on a stream that does or does not take colour. `NO_COLOR` is the
    /// palette's to honour.
    pub(crate) fn new(theme: &Theme, colour: bool) -> Self {
        Self::of(Palette::for_terminal(theme.clone()).with_colour(colour))
    }

    pub(crate) fn of(palette: Palette) -> Self {
        Self { palette }
    }

    pub(crate) fn error(&self, text: impl Display) -> String {
        self.paint_inline(Role::Alert, &format!("Error: {text}"))
    }

    pub(crate) fn hint(&self, text: impl Display) -> String {
        self.paint_inline(Role::Dim, &format!("Hint: {text}"))
    }

    /// Prose with no tone of its own: only its inline values are painted.
    pub(crate) fn values(&self, text: impl Display) -> String {
        self.spans(None, &text.to_string())
    }

    pub(crate) fn paint(&self, role: Role, text: &str) -> String {
        self.span(Some(role), &servo_agent_sdk::display_safe(text))
    }

    /// Paint prose whose inline values are marked with backticks. Each value
    /// takes the accent, and the prose after it takes the outer tone again.
    pub(crate) fn paint_inline(&self, role: Role, text: &str) -> String {
        self.spans(Some(role), text)
    }

    /// One prefixed line of a block, painted in one piece so the tone survives
    /// the indent. An empty line keeps a bare prefix, so a blank line of output
    /// still reads as part of the block.
    pub(crate) fn line(&self, role: Role, prefix: &str, body: &str) -> String {
        let body = body.trim_end_matches('\r');
        let text = if body.is_empty() {
            prefix.trim_end().to_owned()
        } else {
            format!("{prefix}{body}")
        };
        self.paint(role, &text)
    }

    fn spans(&self, base: Option<Role>, text: &str) -> String {
        let text = servo_agent_sdk::display_safe(text);
        if self.palette.plain() {
            return text.replace('`', "");
        }
        text.split('`')
            .enumerate()
            .filter(|(_, part)| !part.is_empty())
            .map(|(index, part)| {
                let value = index % 2 == 1;
                self.span(if value { Some(Role::Accent) } else { base }, part)
            })
            .collect()
    }

    fn span(&self, role: Option<Role>, text: &str) -> String {
        let open = role.map_or_else(String::new, |role| self.palette.ansi(role));
        if open.is_empty() {
            text.to_owned()
        } else {
            format!("{open}{text}{RESET}")
        }
    }
}

/// Whether color belongs on stderr, read once: a process's terminal does not
/// change under it.
fn color_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| stream_color_on(std::io::stderr()))
}

/// Whether color belongs on stdout, read once and separately from stderr: a
/// caller may redirect one without the other.
fn stdout_color_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| stream_color_on(std::io::stdout()))
}

/// Whether `stream` is a terminal that takes color.
pub(crate) fn stream_color_on(stream: impl IsTerminal) -> bool {
    // A test binary's streams are the harness's, and an escape in a rendered
    // line an assertion reads would make the test depend on where it ran.
    if cfg!(test) {
        return false;
    }
    // `dumb` is a terminal only in name: it prints the escapes as text.
    if std::env::var_os("TERM").is_some_and(|term| term.as_os_str() == OsStr::new("dumb")) {
        return false;
    }
    stream.is_terminal()
}

#[cfg(test)]
mod tests;

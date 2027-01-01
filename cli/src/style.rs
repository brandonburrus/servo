//! The colour of what the command line says on its way in and out.
//!
//! Every hue is a role of the palette the surface draws with, so `Error:`,
//! `warning:`, and a run's blocks come from one theme, with its sixteen-colour
//! fallback. `Error:` is the alert role and `Hint:` the dim one, so a failure
//! reads as one block and the fix steps back behind the problem. Failures,
//! warnings, and hints are plain text: backticks are dropped, never inline
//! markup, so a message reads the same with colour as without it. Stdout help and
//! reports still turn backticked values into accented spans, and strip the ticks
//! when colour is off, so a pipe, `NO_COLOR`, or a `dumb` terminal gets plain
//! text. The decision is per stream: stderr for failures and feedback, stdout for
//! values and help a command prints.

mod page;

use std::borrow::Cow;
use std::ffi::OsStr;
use std::fmt::Display;
use std::io::{IsTerminal, Write as _};
use std::sync::{Mutex, OnceLock, PoisonError};

use servo_agent_plugin_sdk::palette::{Palette, Role, Theme};

const RESET: &str = "\x1b[0m";

/// Takes a line that is said, and answers whether it could.
type Through = Box<dyn Fn(&str) -> bool + Send>;

static THROUGH: Mutex<Option<Through>> = Mutex::new(None);

/// Have `through` say every line from here on, or stderr again with none. What is drawn on
/// a terminal and taken back again would leave a line said beside it in the wrong place.
pub(crate) fn say_through(through: Option<Through>) {
    *THROUGH.lock().unwrap_or_else(PoisonError::into_inner) = through;
}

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

/// Print `line` to stderr, on the way out. The window can be gone by then, which makes
/// `eprintln!` panic and the process end with that in place of its own exit code.
///
/// While a run draws on the terminal, its writer has to say it ([`say_through`]).
pub(crate) fn say(line: impl Display) {
    let through = THROUGH.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(through) = &*through
        && through(&line.to_string())
    {
        return;
    }
    drop(through);
    let _ = writeln!(std::io::stderr(), "{line}");
}

/// `text` as whoever reads it here takes a path: a person with `~` for their home folder,
/// and a model, whose command this is, whole.
pub(crate) fn paths(text: &str) -> Cow<'_, str> {
    static MODEL: OnceLock<bool> = OnceLock::new();
    match MODEL.get_or_init(|| std::env::var_os("SERVO_BASH").is_some()) {
        true => Cow::Borrowed(text),
        false => servo_agent_plugin_sdk::tilde_said(text),
    }
}

/// The problem line: `Error:` and the text.
pub(crate) fn error(text: impl Display) -> String {
    words(color_on()).error(paths(&text.to_string()))
}

/// The fix line: `Hint:` and the text.
pub(crate) fn hint(text: impl Display) -> String {
    words(color_on()).hint(paths(&text.to_string()))
}

/// Text written to stdout, with inline values coloured for stdout's terminal.
pub(crate) fn stdout(text: impl Display) -> String {
    words(stdout_color_on()).values(paths(&text.to_string()))
}

/// A help page written to stdout, coloured for its terminal.
pub(crate) fn help(page: &str) -> String {
    words(stdout_color_on()).page(page)
}

/// Feedback written to stderr, kept plain for stderr's terminal.
pub(crate) fn stderr(text: impl Display) -> String {
    words(color_on()).plain(None, paths(&text.to_string()))
}

/// Feedback written to stderr that has a command or a name to copy, so its backticks stay.
pub(crate) fn literal(text: impl Display) -> String {
    servo_agent_plugin_sdk::display_safe(&paths(&text.to_string())).into_owned()
}

/// The roles stdout is written in, for a report that paints its own lines.
pub(crate) fn stdout_ink() -> Ink {
    words(stdout_color_on())
}

/// The same for what is said beside it.
pub(crate) fn stderr_ink() -> Ink {
    words(color_on())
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

    /// No colour at all, for text that something else paints.
    pub(crate) fn plain_text() -> Self {
        Self::of(Palette::none())
    }

    pub(crate) fn of(palette: Palette) -> Self {
        Self { palette }
    }

    pub(crate) fn error(&self, text: impl Display) -> String {
        self.plain(Some(Role::Alert), format_args!("Error: {text}"))
    }

    pub(crate) fn hint(&self, text: impl Display) -> String {
        self.plain(Some(Role::Dim), format_args!("Hint: {text}"))
    }

    /// Plain feedback in one role: controls dropped and backticks left literal
    /// prose rather than parsed as inline markup.
    pub(crate) fn feedback(&self, role: Role, text: impl Display) -> String {
        self.plain(Some(role), text)
    }

    /// Prose with no tone of its own: only its inline values are painted.
    pub(crate) fn values(&self, text: impl Display) -> String {
        self.spans(None, &text.to_string())
    }

    pub(crate) fn paint(&self, role: Role, text: &str) -> String {
        self.span(Some(role), &servo_agent_plugin_sdk::display_safe(text))
    }

    fn plain(&self, role: Option<Role>, text: impl Display) -> String {
        let text = text.to_string();
        let safe = servo_agent_plugin_sdk::display_safe(&text);
        self.span(role, &safe.replace('`', ""))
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
        let text = servo_agent_plugin_sdk::display_safe(text);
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

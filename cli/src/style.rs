//! The color of what the command line says on its way in and out.
//!
//! `Error:` is red and `Hint:` is dim, so a failure reads as one block and the
//! fix steps back behind the problem. Values a reader may need to identify or
//! type — commands, flags, keys, secret names — take the accent tone, the same
//! cyan the surface gives a `$` and inline code. Source prose marks one with
//! backticks; rendering turns each into a cyan span inside any outer tone and
//! strips the ticks when color is off, so a pipe, `NO_COLOR`, or a `dumb`
//! terminal gets plain text and never the markup. The decision is per stream:
//! stderr for failures and hints, stdout for values a command prints.

use std::ffi::OsStr;
use std::fmt::Display;
use std::io::IsTerminal;
use std::sync::OnceLock;

const RED: &str = "\x1b[31m";
const DIM: &str = "\x1b[2m";
const CYAN: &str = "\x1b[36m";
const RESET: &str = "\x1b[0m";

/// The problem line: `Error:` and the text in red, with inline values in the
/// accent, on a terminal that takes color.
pub(crate) fn error(text: impl Display) -> String {
    line("Error: ", RED, &text)
}

/// The fix line: `Hint:` and the text dim, with inline values in the accent, on
/// a terminal that takes color.
pub(crate) fn hint(text: impl Display) -> String {
    line("Hint: ", DIM, &text)
}

/// Text written to stdout, with inline values colored for stdout's terminal.
pub(crate) fn stdout(text: impl Display) -> String {
    inline(&text.to_string(), None, stdout_color_on())
}

/// Text written to stderr, with inline values colored for stderr's terminal.
pub(crate) fn stderr(text: impl Display) -> String {
    inline(&text.to_string(), None, color_on())
}

/// The line that names where the session went: `Resume with:` and the command to
/// type, the command in the accent.
pub(crate) fn resume(id: impl Display) -> String {
    naming("Resume with: ", format_args!("servo session resume {id}"))
}

/// A line that ends by naming a command to type: the prose stays plain and the
/// command takes the accent, so the one thing a reader has to copy is not the
/// least marked thing on the line.
pub(crate) fn naming(words: &str, command: impl Display) -> String {
    render_naming(words, &command, color_on())
}

fn render_naming(words: &str, command: &dyn Display, color_on: bool) -> String {
    let words = servo_agent_sdk::display_safe(words);
    let command_text = command.to_string();
    let command = servo_agent_sdk::display_safe(&command_text);
    match color_on {
        true => format!("{words}{CYAN}{command}{RESET}"),
        false => format!("{words}{command}"),
    }
}

fn line(label: &str, color: &str, text: &dyn Display) -> String {
    render(label, color, text, color_on())
}

fn render(label: &str, color: &str, text: &dyn Display, color_on: bool) -> String {
    inline(&format!("{label}{text}"), Some(color), color_on)
}

/// Render inline value markup: every backticked span becomes cyan, and when
/// color is off the ticks disappear rather than reaching the reader. An outer
/// tone is restored after each value so a value inside an error stays inside
/// the red block and the reset does not drop the block's color early.
fn inline(text: &str, base: Option<&str>, color_on: bool) -> String {
    let text = servo_agent_sdk::display_safe(text);
    if !color_on {
        return text.replace('`', "");
    }
    let mut rendered = String::with_capacity(text.len());
    let mut base_pending = false;
    if let Some(base) = base {
        rendered.push_str(base);
    }
    let mut value = false;
    for (index, part) in text.split('`').enumerate() {
        if index > 0 {
            value = !value;
        }
        if !value {
            if let Some(base) = base
                && base_pending
                && !part.is_empty()
            {
                rendered.push_str(base);
                base_pending = false;
            }
            rendered.push_str(part);
            continue;
        }
        if base.is_some() {
            rendered.push_str(RESET);
            base_pending = true;
        }
        rendered.push_str(CYAN);
        rendered.push_str(part);
        rendered.push_str(RESET);
    }
    if base.is_some() && !base_pending {
        rendered.push_str(RESET);
    }
    rendered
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

fn stream_color_on(stream: impl IsTerminal) -> bool {
    // A test binary's streams are the harness's, and an escape in a rendered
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
    stream.is_terminal()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rendered_lines_drop_controls_and_bidi_before_styling() {
        let error = render("Error: ", RED, &"bad \u{202e}\u{1b}[31mred", true);
        assert_eq!(error, format!("{RED}Error: bad red{RESET}"));
        let naming = render_naming(
            "Resume with: ",
            &"servo \u{202e}\u{1b}]0;owned\u{7}run",
            true,
        );
        assert_eq!(naming, format!("Resume with: {CYAN}servo run{RESET}"));
        assert_eq!(
            inline("bad `\u{202e}x` \u{1b}[31mred", None, false),
            "bad x red"
        );
    }

    #[test]
    fn a_line_is_the_label_and_the_text() {
        assert_eq!(
            render("Error: ", RED, &"no model", false),
            "Error: no model"
        );
        assert_eq!(render("Hint: ", DIM, &"pass -m", false), "Hint: pass -m");
    }

    /// The command takes the accent and the words around it do not, so the line
    /// reads as a sentence with something in it to type. Stripped of the escapes
    /// it is the plain sentence, and the id is inside the same span as the
    /// command rather than dimmer than it.
    #[test]
    fn a_line_that_names_a_command_marks_the_command_only() {
        let plain = render_naming("Resume with: ", &"servo session resume 01H", false);
        assert_eq!(plain, "Resume with: servo session resume 01H");
        let styled = render_naming("Resume with: ", &"servo session resume 01H", true);
        assert_eq!(
            styled,
            "Resume with: \x1b[36mservo session resume 01H\x1b[0m"
        );
        let stripped: String = styled
            .chars()
            .scan(false, |escaped, c| match (c, *escaped) {
                ('\x1b', _) => {
                    *escaped = true;
                    Some(None)
                }
                (_, true) if c == 'm' => {
                    *escaped = false;
                    Some(None)
                }
                (_, true) => Some(None),
                (c, false) => Some(Some(c)),
            })
            .flatten()
            .collect();
        assert_eq!(stripped, plain);
    }

    #[test]
    fn color_wraps_the_whole_line_and_resets_after_it() {
        assert_eq!(
            render("Error: ", RED, &"no model", true),
            "\x1b[31mError: no model\x1b[0m"
        );
        assert_eq!(
            render("Hint: ", DIM, &"pass -m", true),
            "\x1b[2mHint: pass -m\x1b[0m"
        );
    }

    #[test]
    fn inline_values_are_cyan_without_backticks() {
        assert_eq!(
            inline("Stored secret `provider/openai`.", None, true),
            "Stored secret \x1b[36mprovider/openai\x1b[0m."
        );
        assert_eq!(
            inline("Stored secret `provider/openai`.", None, false),
            "Stored secret provider/openai."
        );
        assert_eq!(
            inline("`a` and `b` are set", None, true),
            "\x1b[36ma\x1b[0m and \x1b[36mb\x1b[0m are set"
        );
    }

    #[test]
    fn an_inline_value_inside_an_outer_tone_restores_the_tone() {
        assert_eq!(
            render("Error: ", RED, &"no `secrets` plugin", true),
            "\x1b[31mError: no \x1b[0m\x1b[36msecrets\x1b[0m\x1b[31m plugin\x1b[0m"
        );
        assert_eq!(
            render("Hint: ", DIM, &"run `servo --help`", true),
            "\x1b[2mHint: run \x1b[0m\x1b[36mservo --help\x1b[0m"
        );
        assert_eq!(
            render("Error: ", RED, &"`a` then `b`", true),
            "\x1b[31mError: \x1b[0m\x1b[36ma\x1b[0m\x1b[31m then \x1b[0m\x1b[36mb\x1b[0m"
        );
        assert_eq!(
            render("Error: ", RED, &"no `secrets` plugin", false),
            "Error: no secrets plugin"
        );
    }
}

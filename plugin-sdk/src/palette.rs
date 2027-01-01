//! The surface's colours resolved for one terminal.
//!
//! Drawing asks for a [`Role`] and gets a [`Paint`] back. When the terminal
//! advertises 24-bit colour the theme's exact tones are used; otherwise each role
//! falls back to the sixteen slots it belongs to. With no colour at all
//! (`NO_COLOR`, or a stream that is not a terminal) every role is an attribute.

use std::env;
use std::ffi::OsStr;

pub use crate::protocol::Role;
pub use crate::theme::{Code, Ground, Paint, Rgb, Theme, Tone, hex, is_theme_name, parse_hex};

/// How much of a [tint](Palette::tint) is the role's tone, in percent.
const TINT: u16 = 15;

/// The same for the part of a tinted row that is [marked](Palette::tint_marked).
const TINT_MARKED: u16 = 34;

/// Whether `NO_COLOR`, as the environment holds it, turns colour off.
fn asks_for_no_colour(value: Option<&OsStr>) -> bool {
    value.is_some_and(|value| !value.is_empty())
}

/// The surface's colours, resolved once for the terminal it is drawn on.
#[derive(Clone, Debug)]
pub struct Palette {
    theme: Theme,
    slots: bool,
    plain: bool,
}

impl Palette {
    /// The palette `theme` gets on the terminal this process is talking to.
    ///
    /// `COLORTERM` is the only reliable word a terminal gives about 24-bit
    /// colour, so the exact tones are used only when it says so. Which way round
    /// the terminal's background is cannot be asked without a reply we can read
    /// without a poll syscall, so the theme is the person's answer to that
    /// question.
    #[must_use]
    pub fn for_terminal(theme: Theme) -> Self {
        let truecolor = env::var("COLORTERM")
            .is_ok_and(|value| matches!(value.as_str(), "truecolor" | "24bit"));
        let plain = asks_for_no_colour(env::var_os("NO_COLOR").as_deref());
        Self::new(theme, truecolor, plain)
    }

    /// What tones can be mixed with where nothing is filled, or `None` where they are not
    /// exact colors: on a terminal without 24-bit color, or with none at all.
    #[must_use]
    pub fn ground(&self) -> Option<Rgb> {
        (!self.plain && !self.slots).then(|| self.page())
    }

    /// The page of the theme. One without a page of its own was still made for one of these.
    fn page(&self) -> Rgb {
        self.theme.page().unwrap_or(match self.theme.ground() {
            Ground::Dark => (0x17, 0x15, 0x1c),
            Ground::Paper => (0xff, 0xff, 0xff),
        })
    }

    /// The palette `theme` gets on a terminal that answers both questions.
    #[must_use]
    pub fn new(theme: Theme, truecolor: bool, plain: bool) -> Self {
        Self {
            slots: !truecolor || theme.slots_only,
            theme,
            plain,
        }
    }

    /// The palette with no hue at all: attributes and glyphs only.
    ///
    /// What a stream that is not a terminal gets, and what `NO_COLOR` asks for.
    #[must_use]
    pub fn none() -> Self {
        Self {
            theme: Theme::dark(),
            slots: true,
            plain: true,
        }
    }

    /// The theme this palette resolves.
    #[must_use]
    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Whether nothing is coloured, which is the question a caller asks before
    /// writing an escape at all.
    #[must_use]
    pub fn plain(&self) -> bool {
        self.plain
    }

    /// The same palette with colour turned off, for a stream that is not a
    /// terminal.
    ///
    /// The tones and the slot floor are kept: only the question of whether a hue
    /// reaches the reader changes, and `NO_COLOR` is already a no in either case.
    #[must_use]
    pub fn with_colour(self, colour: bool) -> Self {
        Self {
            plain: self.plain || !colour,
            ..self
        }
    }

    /// The escape that opens a role, for a stream that is written rather than
    /// drawn.
    ///
    /// `servo run` prints lines instead of cells, so it has no buffer to style:
    /// the same palette goes out as the sequence a terminal understands, and an
    /// empty string means this stream gets no hue at all. A fill has nothing to
    /// fill on a stream, so it writes nothing.
    #[must_use]
    pub fn ansi(&self, role: Role) -> String {
        if self.plain {
            return String::new();
        }
        match self.paint(role) {
            Paint::Foreground(Tone::Rgb(r, g, b)) => format!("\x1b[38;2;{r};{g};{b}m"),
            Paint::Foreground(tone) => match sgr(tone) {
                Some(code) => format!("\x1b[{code}m"),
                None => String::new(),
            },
            Paint::Background(_) | Paint::Reversed | Paint::Plain => String::new(),
        }
    }

    /// How a role is painted.
    ///
    /// A fill is a background on a terminal that has the colours for one and an
    /// attribute everywhere else: the 16 slots have no band to give, so a turn is
    /// marked by its `◆` alone, and a selected row by being reversed. The page
    /// degrades to nothing at all, because reversing a whole screen is not a
    /// fallback anyone would want: the terminal's own background shows.
    #[must_use]
    pub fn paint(&self, role: Role) -> Paint {
        if self.plain {
            return match role {
                Role::Selected => Paint::Reversed,
                _ => Paint::Plain,
            };
        }
        match role {
            Role::Page if self.slots => Paint::Plain,
            Role::Band if self.slots => Paint::Plain,
            Role::Selected if self.slots => Paint::Reversed,
            Role::Page | Role::Band | Role::Selected => match self.theme.role(role) {
                Some((r, g, b)) => Paint::Background(Tone::Rgb(r, g, b)),
                None => Paint::Plain,
            },
            role => Paint::Foreground(self.tone(role)),
        }
    }

    /// A quiet fill in the hue of `role`, for a row that has text of any color on it.
    ///
    /// It is the page with a little of the role's tone in it, so it follows the theme. Only
    /// a terminal with exact tones has one: any of the 16 slots would be loud enough to
    /// drown the text.
    #[must_use]
    pub fn tint(&self, role: Role) -> Paint {
        self.mixed(role, TINT)
    }

    /// The stronger [tint](Self::tint) of the words in such a row that make the difference.
    #[must_use]
    pub fn tint_marked(&self, role: Role) -> Paint {
        self.mixed(role, TINT_MARKED)
    }

    /// The page with `share` percent of the role's tone in it.
    fn mixed(&self, role: Role, share: u16) -> Paint {
        let tone = match role {
            Role::Page | Role::Band | Role::Selected => None,
            role => self.theme.role(role),
        };
        let Some(tone) = tone.filter(|_| !self.plain && !self.slots) else {
            return Paint::Plain;
        };
        let page = self.page();
        let mixed = |page: u8, tone: u8| {
            ((u16::from(page) * (100 - share) + u16::from(tone) * share) / 100) as u8
        };
        Paint::Background(Tone::Rgb(
            mixed(page.0, tone.0),
            mixed(page.1, tone.1),
            mixed(page.2, tone.2),
        ))
    }

    /// How a token group in a snippet is painted: a foreground, or nothing when
    /// there is no colour to give.
    #[must_use]
    pub fn code(&self, group: Code) -> Paint {
        if self.plain {
            return Paint::Plain;
        }
        Paint::Foreground(if self.slots {
            self.code_slot(group)
        } else {
            let (r, g, b) = self.theme.code(group);
            Tone::Rgb(r, g, b)
        })
    }

    /// The tone a role is written in, before the absence of colour is applied.
    fn tone(&self, role: Role) -> Tone {
        if !self.slots {
            return match self.theme.role(role) {
                Some((r, g, b)) => Tone::Rgb(r, g, b),
                None => Tone::Reset,
            };
        }
        // The 16 slots are the terminal's, and they are named for a dark
        // background. The ink flips for paper; the hues keep their names, because
        // a user's yellow is their yellow on either background. A theme that
        // follows the terminal does not guess the background at all: its prose is
        // whatever the terminal's default ink is.
        match role {
            Role::Prose if self.theme.slots_only => Tone::Reset,
            Role::Prose if self.theme.ground == Ground::Paper => Tone::Black,
            Role::Prose => Tone::White,
            Role::Dim => Tone::Gray,
            Role::Faint => Tone::DarkGray,
            Role::Accent => Tone::Cyan,
            Role::User => Tone::Green,
            Role::Queued => Tone::Yellow,
            Role::Steer => Tone::LightBlue,
            Role::Alert => Tone::LightRed,
            Role::Warn => Tone::LightYellow,
            Role::Heading => Tone::LightGreen,
            Role::Key => Tone::LightGreen,
            Role::Paste | Role::Session => Tone::LightMagenta,
            Role::Agent | Role::ClaudeCode | Role::Codex | Role::Workflow | Role::GithubMerged => {
                Tone::Magenta
            }
            Role::GithubOpen => Tone::Green,
            Role::GithubClosed => Tone::Red,
            Role::Shell => Tone::Yellow,
            Role::Band | Role::Selected | Role::Page => Tone::Reset,
        }
    }

    /// The slot a snippet's token group falls back to.
    ///
    /// The groups keep the hue family they have in the editor: strings red,
    /// functions blue, types and regexes cyan, comments green. Prose is the
    /// terminal's default for a theme that follows it and flips for paper
    /// otherwise, for the same reason the `Prose` role does.
    fn code_slot(&self, group: Code) -> Tone {
        match group {
            Code::Keyword => Tone::Magenta,
            Code::String => Tone::Red,
            Code::Function => Tone::LightBlue,
            Code::Variable => Tone::LightGreen,
            Code::Comment => Tone::Green,
            Code::Delimiter => Tone::Gray,
            Code::Type | Code::Regex => Tone::Cyan,
            Code::Constant => Tone::LightMagenta,
            Code::Special => Tone::Blue,
            Code::PreProc => Tone::DarkGray,
            Code::Error => Tone::LightRed,
            Code::Title => Tone::LightGreen,
            Code::Normal if self.theme.slots_only => Tone::Reset,
            Code::Normal if self.theme.ground == Ground::Paper => Tone::Black,
            Code::Normal => Tone::White,
        }
    }
}

/// The SGR code of one of the sixteen slots.
///
/// The named colours are the slot numbers a terminal has always had, in the two
/// bands it has always had them in. An exact tone and the terminal's default have
/// no slot code: the first is written as a colour triple, and the second is not
/// written at all.
fn sgr(tone: Tone) -> Option<u8> {
    Some(match tone {
        Tone::Black => 30,
        Tone::Red => 31,
        Tone::Green => 32,
        Tone::Yellow => 33,
        Tone::Blue => 34,
        Tone::Magenta => 35,
        Tone::Cyan => 36,
        Tone::Gray => 37,
        Tone::DarkGray => 90,
        Tone::LightRed => 91,
        Tone::LightGreen => 92,
        Tone::LightYellow => 93,
        Tone::LightBlue => 94,
        Tone::LightMagenta => 95,
        Tone::LightCyan => 96,
        Tone::White => 97,
        Tone::Rgb(..) | Tone::Reset => return None,
    })
}

impl Default for Palette {
    fn default() -> Self {
        Self::for_terminal(Theme::dark())
    }
}

#[cfg(test)]
mod tests;

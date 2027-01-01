//! How a palette role becomes a ratatui style.
//!
//! The palette itself is in `servo-agent-plugin-sdk` and knows nothing about a drawing
//! library: it says what a role is painted with — a tone in the foreground, a
//! tone in the background, the reverse attribute, or nothing — and this is where
//! the terminal surface turns that into the `Style` the buffer takes. Every
//! drawing module goes through [`PaletteStyle::style`], so no call site picks a
//! colour of its own.

use ratatui::style::{Color, Modifier, Style};
use servo_agent_plugin_sdk::palette::{Code, Paint, Palette, Role, Tone};

/// Drawing a role with a [`Palette`].
pub(crate) trait PaletteStyle {
    /// The style a role is drawn with, on this surface.
    fn style(&self, role: Role) -> Style;

    /// The style a token group of a snippet is drawn with: its hue, and nothing
    /// else, because whether a group is italic is the group's and not the theme's.
    fn code_style(&self, group: Code) -> Style;

    /// The quiet fill of a row that `role` stands for, and nothing where the terminal has
    /// no exact tones.
    fn tint_style(&self, role: Role) -> Style;

    /// The stronger fill of the words in such a row that make the difference.
    fn tint_marked_style(&self, role: Role) -> Style;

    /// What a frame is laid with before anything is drawn on it: the page, and
    /// the theme's prose ink over it, so text that names no colour of its own
    /// reads against the page the theme chose. The terminal's own ink was chosen
    /// for the terminal's own background, so where no page is painted both stay
    /// the terminal's.
    fn page_style(&self) -> Style;

    /// What is laid over a word that a search looked for.
    fn match_style(&self) -> Style {
        self.style(Role::Accent).add_modifier(Modifier::BOLD)
    }
}

impl PaletteStyle for Palette {
    fn style(&self, role: Role) -> Style {
        painted(self.paint(role))
    }

    fn code_style(&self, group: Code) -> Style {
        painted(self.code(group))
    }

    fn tint_style(&self, role: Role) -> Style {
        painted(self.tint(role))
    }

    fn tint_marked_style(&self, role: Role) -> Style {
        painted(self.tint_marked(role))
    }

    fn page_style(&self) -> Style {
        match self.paint(Role::Page) {
            Paint::Background(tone) => Style::new().bg(colour(tone)).patch(self.style(Role::Prose)),
            _ => Style::new(),
        }
    }
}

fn painted(paint: Paint) -> Style {
    match paint {
        Paint::Foreground(tone) => Style::new().fg(colour(tone)),
        Paint::Background(tone) => Style::new().bg(colour(tone)),
        Paint::Reversed => Style::new().add_modifier(Modifier::REVERSED),
        Paint::Plain => Style::new(),
    }
}

/// The ratatui colour a tone names.
fn colour(tone: Tone) -> Color {
    match tone {
        Tone::Rgb(r, g, b) => Color::Rgb(r, g, b),
        Tone::Black => Color::Black,
        Tone::Red => Color::Red,
        Tone::Green => Color::Green,
        Tone::Yellow => Color::Yellow,
        Tone::Blue => Color::Blue,
        Tone::Magenta => Color::Magenta,
        Tone::Cyan => Color::Cyan,
        Tone::Gray => Color::Gray,
        Tone::DarkGray => Color::DarkGray,
        Tone::LightRed => Color::LightRed,
        Tone::LightGreen => Color::LightGreen,
        Tone::LightYellow => Color::LightYellow,
        Tone::LightBlue => Color::LightBlue,
        Tone::LightMagenta => Color::LightMagenta,
        Tone::LightCyan => Color::LightCyan,
        Tone::White => Color::White,
        Tone::Reset => Color::Reset,
    }
}

#[cfg(test)]
mod tests;

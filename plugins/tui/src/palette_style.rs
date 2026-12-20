//! How a palette role becomes a ratatui style.
//!
//! The palette itself is in `servo-agent-sdk` and knows nothing about a drawing
//! library: it says what a role is painted with — a tone in the foreground, a
//! tone in the background, the reverse attribute, or nothing — and this is where
//! the terminal surface turns that into the `Style` the buffer takes. Every
//! drawing module goes through [`PaletteStyle::style`], so no call site picks a
//! colour of its own.

use ratatui::style::{Color, Modifier, Style};
use servo_agent_sdk::palette::{Code, Paint, Palette, Role, Tone};

/// Drawing a role with a [`Palette`].
pub(crate) trait PaletteStyle {
    /// The style a role is drawn with, on this surface.
    fn style(&self, role: Role) -> Style;

    /// The style a token group of a snippet is drawn with: its hue, and nothing
    /// else, because whether a group is italic is the group's and not the theme's.
    fn code_style(&self, group: Code) -> Style;

    /// What a frame is laid with before anything is drawn on it: the page, and
    /// the theme's prose ink over it, so text that names no colour of its own
    /// reads against the page the theme chose. The terminal's own ink was chosen
    /// for the terminal's own background, so where no page is painted both stay
    /// the terminal's.
    fn page_style(&self) -> Style;
}

impl PaletteStyle for Palette {
    fn style(&self, role: Role) -> Style {
        painted(self.paint(role))
    }

    fn code_style(&self, group: Code) -> Style {
        painted(self.code(group))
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
mod tests {
    use super::*;

    /// A terminal that has sixteen colours gets sixteen colours: a role with a
    /// slot asks for it, and one without degrades to an attribute rather than to
    /// a hue from somewhere else.
    #[test]
    fn the_slots_are_asked_for_by_role_and_the_fills_degrade() {
        let slots = Palette::new(servo_agent_sdk::palette::Theme::dark(), false, false);
        assert_eq!(slots.style(Role::Accent).fg, Some(Color::Cyan));
        assert_eq!(slots.style(Role::User).fg, Some(Color::Green));
        assert_eq!(slots.style(Role::Steer).fg, Some(Color::LightBlue));
        assert_eq!(slots.style(Role::Prose).fg, Some(Color::White));
        assert_eq!(
            slots.style(Role::Band),
            Style::new(),
            "no slot is a band, so a turn is marked by its diamond alone"
        );
        assert_eq!(
            slots.style(Role::Selected),
            Style::new().add_modifier(Modifier::REVERSED)
        );
        let paper = Palette::new(
            servo_agent_sdk::palette::Theme::builtin("light").expect("a built-in"),
            false,
            false,
        );
        assert_eq!(paper.style(Role::Prose).fg, Some(Color::Black));
        let exact = Palette::new(servo_agent_sdk::palette::Theme::dark(), true, false);
        assert_eq!(
            exact.style(Role::Band).bg,
            Some(Color::Rgb(0x26, 0x22, 0x2d))
        );
    }

    /// With no colour the glyphs carry everything, so nothing is written in one,
    /// and the selected row is still marked by attribute alone.
    #[test]
    fn without_colour_no_role_asks_for_a_hue() {
        for palette in [
            Palette::none(),
            Palette::new(servo_agent_sdk::palette::Theme::dark(), true, true),
        ] {
            let style = palette.style(Role::Accent);
            assert_eq!(style.fg, None, "the accent is coloured with no colour");
            assert_eq!(style.bg, None, "the accent fills with no colour");
            assert_eq!(
                palette.style(Role::Selected).add_modifier,
                Modifier::REVERSED,
                "the selected row is still marked, by attribute alone"
            );
        }
    }
}

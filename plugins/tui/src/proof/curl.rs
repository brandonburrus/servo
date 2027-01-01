//! The curly line under a doubtful word.
//!
//! No terminal library draws one, so a cell carries which line it has as the color of its
//! underline until the frame is drawn, and the sequences go around its character then. A
//! terminal that is not known to have curly lines gets a straight one.

use std::num::NonZeroU16;

use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::style::{Color, Modifier, Style};
use servo_agent_plugin_sdk::palette::{Palette, Role};
use unicode_width::UnicodeWidthStr;

use super::Doubt;
use crate::notify::{Between, Known};
use crate::palette_style::PaletteStyle;

/// The tags. A link has a color of 24 bits there, so these are none.
const UNKNOWN: Color = Color::LightRed;
const MISSPELLED: Color = Color::Gray;

pub(super) fn tagged(style: Style, doubt: Doubt) -> Style {
    style.underline_color(match doubt {
        Doubt::Unknown => UNKNOWN,
        Doubt::Misspelled => MISSPELLED,
    })
}

/// Whether the terminal draws curly lines in a color of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Curls(pub(crate) bool);

impl Curls {
    /// Those of the terminal this process runs in.
    pub(crate) fn here() -> Self {
        let read = |name| std::env::var(name).unwrap_or_default();
        Self::of(Known::here(), &read("TERM"), &read("TERM_PROGRAM"))
    }

    fn of(known: Known, term: &str, program: &str) -> Self {
        let between = Between::of(|name| match name {
            "TERM" => term.to_owned(),
            "TERM_PROGRAM" => program.to_owned(),
            _ => std::env::var(name).unwrap_or_default(),
        });
        let multiplexed = matches!(between, Some(Between::Tmux | Between::Screen));
        let named = program == "vscode" || matches!(term, "alacritty" | "foot");
        Self(!multiplexed && (known != Known::Other || named))
    }
}

/// Draw the line under every tagged cell of a drawn frame.
pub(crate) fn curl(buffer: &mut Buffer, palette: &Palette, curls: Curls) {
    let color = |role| match palette.style(role).fg {
        Some(Color::Rgb(red, green, blue)) => format!("\u{1b}[58:2::{red}:{green}:{blue}m"),
        Some(Color::Indexed(at)) => format!("\u{1b}[58:5:{at}m"),
        // It has the color of the word.
        _ => String::new(),
    };
    let mut colors = None;
    for cell in &mut buffer.content {
        let tag = cell.underline_color;
        if tag != UNKNOWN && tag != MISSPELLED {
            continue;
        }
        cell.underline_color = Color::Reset;
        if !curls.0 {
            cell.modifier.insert(Modifier::UNDERLINED);
            continue;
        }
        // The straight line that a link or a heading has there would end the curly one.
        cell.modifier.remove(Modifier::UNDERLINED);
        let width = u16::try_from(cell.symbol().width()).ok();
        let Some(width) = width.and_then(NonZeroU16::new) else {
            continue;
        };
        let (unknown, misspelled) =
            colors.get_or_insert_with(|| (color(Role::Alert), color(Role::Dim)));
        let color = if tag == UNKNOWN { unknown } else { misspelled };
        let drawn = format!("\u{1b}[4:3m{color}{}\u{1b}[4:0m\u{1b}[59m", cell.symbol());
        cell.set_symbol(&drawn)
            .set_diff_option(CellDiffOption::ForcedWidth(width));
    }
}

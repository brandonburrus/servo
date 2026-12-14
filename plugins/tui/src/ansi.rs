//! A command's colours drawn as colours.
//!
//! Servo does not run commands in a terminal, so the sequences a program writes
//! to colour its output reach the surface as text: `\x1b[32;1m` in front of a line
//! is what a terminal would have turned green, and drawn as it arrives it is six
//! glyphs of machinery on a row that meant `ok`. A terminal is not needed to honour
//! it — only the table a terminal keeps, which is what this is: the current
//! attribute state, advanced one sequence at a time, and the text between them in
//! the style that is set.
//!
//! The model is not shown any of this. It reads the words ([`servo_agent_sdk::
//! without_escapes`]), and the colour is the reader's, so it is applied here where
//! the reader is.

use ratatui::style::{Color, Modifier, Style};

/// The longest parameter list a sequence may carry before it is not a sequence.
///
/// A real one is `38;2;255;255;255` long, and the cap keeps a stray `\x1b[` from
/// swallowing the rest of a line while it looks for an ending.
const MOST_PARAMS: usize = 32;

/// What a command has said about how its output is drawn so far.
///
/// The state outlives a line: a program that sets a colour, prints ten lines and
/// resets it at the end expects all ten in that colour, and the lines are drawn
/// one at a time.
pub(crate) struct Painter {
    /// The style text is drawn in until the program says otherwise, so that a reset
    /// returns to the surface's own weight rather than to the terminal's default.
    base: Style,
    style: Style,
}

impl Painter {
    /// A painter for text drawn in `base` until a sequence changes it.
    pub(crate) fn new(base: Style) -> Self {
        Self { base, style: base }
    }

    /// `line` as characters and the style each is drawn in, with every sequence
    /// acted on rather than returned.
    pub(crate) fn paint(&mut self, line: &str) -> Vec<(char, Style)> {
        let mut out = Vec::with_capacity(line.len());
        let mut chars = line.chars();
        while let Some(c) = chars.next() {
            match c {
                '\u{1b}' => match chars.next() {
                    Some('[') => {
                        let mut params = String::new();
                        for c in chars.by_ref() {
                            if ('\u{40}'..='\u{7e}').contains(&c) {
                                // `m` is the one that says how text is drawn; a
                                // cursor move or an erase is not text and is
                                // dropped either way.
                                if c == 'm' {
                                    self.sgr(&params);
                                }
                                break;
                            }
                            if params.len() < MOST_PARAMS {
                                params.push(c);
                            }
                        }
                    }
                    // A string the terminal writes elsewhere — a window title, a
                    // device reply — ended by `BEL` or by `ESC \`.
                    Some(']' | 'P' | 'X' | '^' | '_') => {
                        while let Some(c) = chars.next() {
                            if c == '\u{7}' {
                                break;
                            }
                            if c == '\u{1b}' {
                                chars.next();
                                break;
                            }
                        }
                    }
                    // Any other sequence is the escape and what it introduces.
                    Some(_) | None => {}
                },
                '\r' | '\u{0}' => {}
                c if c.is_control() && c != '\t' => {}
                c => out.push((c, self.style)),
            }
        }
        out
    }

    /// Act on one `ESC [ … m` sequence.
    fn sgr(&mut self, params: &str) {
        let mut numbers = params
            .split(';')
            .map(|part| part.parse::<u16>().unwrap_or(0))
            .collect::<Vec<_>>();
        if numbers.is_empty() {
            numbers.push(0);
        }
        let mut at = 0;
        while at < numbers.len() {
            match numbers[at] {
                0 => self.style = self.base,
                1 => self.style = self.style.add_modifier(Modifier::BOLD),
                2 => self.style = self.style.add_modifier(Modifier::DIM),
                3 => self.style = self.style.add_modifier(Modifier::ITALIC),
                4 => self.style = self.style.add_modifier(Modifier::UNDERLINED),
                7 => self.style = self.style.add_modifier(Modifier::REVERSED),
                21 | 22 => {
                    self.style = self.style.remove_modifier(Modifier::BOLD | Modifier::DIM);
                }
                23 => self.style = self.style.remove_modifier(Modifier::ITALIC),
                24 => self.style = self.style.remove_modifier(Modifier::UNDERLINED),
                27 => self.style = self.style.remove_modifier(Modifier::REVERSED),
                30..=37 => self.foreground(Color::Indexed((numbers[at] - 30) as u8)),
                39 => self.style.fg = self.base.fg,
                40..=47 => self.background(Color::Indexed((numbers[at] - 40) as u8)),
                49 => self.style.bg = self.base.bg,
                90..=97 => self.foreground(Color::Indexed((numbers[at] - 90 + 8) as u8)),
                100..=107 => self.background(Color::Indexed((numbers[at] - 100 + 8) as u8)),
                // Extended colour: `38;5;n` picks one of the terminal's 256, and
                // `38;2;r;g;b` names one outright. Both say what comes with them,
                // so the parameters that follow are read here rather than acted on
                // as separate attributes.
                38 | 48 => {
                    let (colour, used) = extended(&numbers[at + 1..]);
                    if let Some(colour) = colour {
                        if numbers[at] == 38 {
                            self.foreground(colour);
                        } else {
                            self.background(colour);
                        }
                    }
                    at += used;
                }
                _ => {}
            }
            at += 1;
        }
    }

    fn foreground(&mut self, colour: Color) {
        self.style.fg = Some(colour);
    }

    fn background(&mut self, colour: Color) {
        self.style.bg = Some(colour);
    }
}

/// The colour an extended sequence names, and how many parameters it used.
fn extended(params: &[u16]) -> (Option<Color>, usize) {
    match params {
        [5, n, ..] => (Some(Color::Indexed(*n as u8)), 2),
        [2, r, g, b, ..] => (Some(Color::Rgb(*r as u8, *g as u8, *b as u8)), 4),
        [_, n, ..] => (Some(Color::Indexed(*n as u8)), 2),
        _ => (None, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::Painter;
    use ratatui::style::{Color, Modifier, Style};

    fn base() -> Style {
        Style::new()
            .fg(Color::Indexed(8))
            .add_modifier(Modifier::DIM)
    }

    fn text(painted: &[(char, Style)]) -> String {
        painted.iter().map(|(c, _)| *c).collect()
    }

    #[test]
    fn text_with_no_sequences_is_drawn_in_the_base_style() {
        let mut painter = Painter::new(base());
        let painted = painter.paint("plain text");
        assert_eq!(text(&painted), "plain text");
        assert!(painted.iter().all(|(_, style)| *style == base()));
    }

    /// The whole point: `ok` is green and the sequence that said so is not on the
    /// row.
    #[test]
    fn a_colour_is_drawn_rather_than_written() {
        let mut painter = Painter::new(base());
        let painted = painter.paint("\u{1b}[32;1mok\u{1b}[0mfail");
        assert_eq!(text(&painted), "okfail");
        let green = painted[0].1;
        assert_eq!(green.fg, Some(Color::Indexed(2)));
        assert!(green.add_modifier.contains(Modifier::BOLD));
        assert!(
            green.add_modifier.contains(Modifier::DIM),
            "the base is kept"
        );
        assert_eq!(painted[3].1, base(), "the reset is back to the surface");
    }

    /// A program sets a colour, prints, and resets at the end, so a line drawn on
    /// its own has to know what the lines before it said.
    #[test]
    fn a_colour_carries_from_one_line_to_the_next() {
        let mut painter = Painter::new(base());
        let first = painter.paint("\u{1b}[31mred");
        let second = painter.paint("still red\u{1b}[m");
        let third = painter.paint("plain");
        assert_eq!(first[0].1.fg, Some(Color::Indexed(1)));
        assert_eq!(second[0].1.fg, Some(Color::Indexed(1)));
        assert_eq!(third[0].1, base());
    }

    #[test]
    fn a_256_colour_and_a_true_colour_are_read_whole() {
        let mut painter = Painter::new(base());
        let indexed = painter.paint("\u{1b}[38;5;208morange\u{1b}[m");
        assert_eq!(indexed[0].1.fg, Some(Color::Indexed(208)));
        let rgb = painter.paint("\u{1b}[38;2;1;2;3mx\u{1b}[m");
        assert_eq!(rgb[0].1.fg, Some(Color::Rgb(1, 2, 3)));
        assert_eq!(text(&indexed), "orange");
    }

    /// A cursor move or an erase is not text: acting on it is beyond a block of
    /// output, and drawing it is worse than dropping it.
    #[test]
    fn a_sequence_that_does_not_describe_text_is_dropped() {
        let mut painter = Painter::new(base());
        let painted = painter.paint("\u{1b}[2K\u{1b}[1Akept");
        assert_eq!(text(&painted), "kept");
        assert_eq!(painted[0].1, base());
        assert_eq!(text(&painter.paint("cut\u{1b}[32")), "cut");
    }

    #[test]
    fn a_carriage_return_is_not_a_character() {
        let mut painter = Painter::new(base());
        assert_eq!(text(&painter.paint("one\rtwo")), "onetwo");
        assert_eq!(text(&painter.paint("tab\tkept")), "tab\tkept");
    }
}

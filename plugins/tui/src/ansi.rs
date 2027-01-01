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
//! The model is not shown any of this. It reads the words ([`servo_agent_plugin_sdk::
//! without_escapes`]), and the colour is the reader's, so it is applied here where
//! the reader is.

use ratatui::style::{Color, Modifier, Style};
use servo_agent_plugin_sdk::palette::Rgb;

/// A colour closer to a painted page than this is all but invisible on it, such
/// as black on a dark page. Anything that merely reads poorly is left as the
/// program chose it: its colours carry meaning.
const UNREADABLE: f64 = 1.5;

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
    /// Set for a surface that is not colour, which has to read the sequences it
    /// cannot draw anyway: the words are the output there, and the colour is not.
    plain: bool,
    /// The page the theme paints under the text, when it paints one.
    page: Option<Rgb>,
}

impl Painter {
    /// A painter for text drawn in `base` until a sequence changes it, or in `base`
    /// alone when `plain`: a surface without colour keeps the weight a program asked
    /// for and none of the hues it cannot show.
    pub(crate) fn new(base: Style, plain: bool) -> Self {
        Self {
            base,
            style: base,
            plain,
            page: None,
        }
    }

    /// The same painter for text drawn over the page a theme paints.
    pub(crate) fn on_page(mut self, page: Option<Rgb>) -> Self {
        self.page = page;
        self
    }

    /// The style the next character is drawn in: the one the program set, except
    /// that a colour all but the same as the painted page, on text with no
    /// background of its own, takes the surface's ink. The program chose it for
    /// its terminal's background, and the page under it is the theme's.
    fn shown(&self) -> Style {
        let mut style = self.style;
        if let Some(page) = self.page
            && style.bg == self.base.bg
            && style
                .fg
                .and_then(rgb)
                .is_some_and(|ink| contrast(ink, page) < UNREADABLE)
        {
            style.fg = self.base.fg;
        }
        style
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
                        // The whole parameter run, however long: a true-colour
                        // pair is 33 bytes, and cutting it off parses the
                        // background as a parameter that means something else.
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
                            params.push(c);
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
                    // A sequence with intermediate bytes, which sit between the
                    // escape and the byte that ends it: `ESC ( B` picks a character
                    // set, and the whole four bytes are one thing.
                    Some(c) if ('\u{20}'..='\u{2f}').contains(&c) => {
                        for c in chars.by_ref() {
                            if !('\u{20}'..='\u{2f}').contains(&c) {
                                break;
                            }
                        }
                    }
                    // Any other sequence is the escape and what it introduces.
                    Some(_) | None => {}
                },
                '\r' | '\u{0}' => {}
                '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {}
                c if c.is_control() && c != '\t' => {}
                c => out.push((c, self.shown())),
            }
        }
        out
    }

    /// Act on one `ESC [ … m` sequence.
    fn sgr(&mut self, params: &str) {
        let Some(numbers) = numbers(params) else {
            return;
        };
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
        if self.plain {
            // The weight a program asked for still shows; the colour does not,
            // because a plain surface has none to show it in.
            self.style.fg = self.base.fg;
            self.style.bg = self.base.bg;
        }
    }

    fn foreground(&mut self, colour: Color) {
        self.style.fg = Some(colour);
    }

    fn background(&mut self, colour: Color) {
        self.style.bg = Some(colour);
    }
}

/// The parameters of a sequence that says how text is drawn, or `None` for one that
/// says something else, such as a key mode, which also ends in `m`.
fn numbers(params: &str) -> Option<Vec<u16>> {
    let number = |part: &str| match part {
        "" => Some(0),
        part => part.parse::<u16>().ok(),
    };
    let mut numbers = Vec::new();
    for part in params.split(';') {
        let Some((first, rest)) = part.split_once(':') else {
            numbers.push(number(part)?);
            continue;
        };
        // The form with colons, which keeps what belongs to one parameter together.
        let rest = rest.split(':').map(number).collect::<Option<Vec<_>>>()?;
        match (number(first)?, rest.as_slice()) {
            (4, [0, ..]) => numbers.push(24),
            (4, _) => numbers.push(4),
            (colour @ (38 | 48), [5, n]) => numbers.extend([colour, 5, *n]),
            // A colour space can stand before the three.
            (colour @ (38 | 48), [2, r, g, b] | [2, _, r, g, b]) => {
                numbers.extend([colour, 2, *r, *g, *b]);
            }
            _ => {}
        }
    }
    Some(numbers)
}

/// The colour an extended sequence names, and how many parameters it used. One that is
/// cut short or names no colour takes the rest with it, so none of it is read as an
/// attribute.
fn extended(params: &[u16]) -> (Option<Color>, usize) {
    let byte = |value: &u16| u8::try_from(*value).ok();
    match params {
        [5, n, ..] => (byte(n).map(Color::Indexed), 2),
        [2, r, g, b, ..] => {
            let colour = byte(r).zip(byte(g)).zip(byte(b));
            (colour.map(|((r, g), b)| Color::Rgb(r, g, b)), 4)
        }
        _ => (None, params.len()),
    }
}

/// The sRGB a colour is drawn as, for the colours whose value is known: exact
/// ones, and the 256-colour table at xterm's defaults. A terminal may map its
/// first sixteen elsewhere, so for those this is the usual value, not a promise.
fn rgb(colour: Color) -> Option<Rgb> {
    const SIXTEEN: [Rgb; 16] = [
        (0, 0, 0),
        (205, 0, 0),
        (0, 205, 0),
        (205, 205, 0),
        (0, 0, 238),
        (205, 0, 205),
        (0, 205, 205),
        (229, 229, 229),
        (127, 127, 127),
        (255, 0, 0),
        (0, 255, 0),
        (255, 255, 0),
        (92, 92, 255),
        (255, 0, 255),
        (0, 255, 255),
        (255, 255, 255),
    ];
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    Some(match colour {
        Color::Rgb(r, g, b) => (r, g, b),
        Color::Indexed(n @ 0..=15) => SIXTEEN[usize::from(n)],
        Color::Indexed(n @ 16..=231) => {
            let cube = n - 16;
            (
                LEVELS[usize::from(cube / 36)],
                LEVELS[usize::from(cube / 6 % 6)],
                LEVELS[usize::from(cube % 6)],
            )
        }
        Color::Indexed(n) => {
            let grey = 8 + 10 * (n - 232);
            (grey, grey, grey)
        }
        _ => return None,
    })
}

/// The WCAG contrast ratio of two colours.
fn contrast(one: Rgb, other: Rgb) -> f64 {
    fn luminance((r, g, b): Rgb) -> f64 {
        let channel = |v: u8| {
            let v = f64::from(v) / 255.0;
            if v <= 0.039_28 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
    }
    let (a, b) = (luminance(one), luminance(other));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
mod tests;

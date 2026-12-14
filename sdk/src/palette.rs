//! The surface's colours, as jobs rather than as colour codes.
//!
//! One table decides every hue the surface can spend. Drawing asks for a role and
//! gets a [`Paint`] back, so no call site can reach past the palette and pick a
//! colour of its own: if a hue is on the screen, it was decided here.
//!
//! The ink is the terminal's, mostly. `#201d26` is the background we draw on and
//! nothing paints it. When the terminal says it has 24-bit colour the tokens are
//! exact; otherwise each role falls back to the 16 slots it belongs to, and where
//! a slot cannot carry the job at all — a fill, the selected row — the role
//! degrades to an attribute instead of to a different hue. With no colour at all
//! (`NO_COLOR`, or a stream that is not a terminal) every role is an attribute and
//! the glyphs carry every distinction on their own.
//!
//! The tones are the neonchalk editor's: a code block and the surface around it
//! are two views of one palette rather than two schemes that happen to meet.
//!
//! Nothing here knows about a drawing library. [`Paint`] names a tone and the
//! slot it goes in — the foreground, the background, or the reverse attribute —
//! and each surface turns that into whatever its own renderer draws with. The
//! terminal frontend has that adapter in `palette_style.rs`; a line written to
//! stderr has [`Palette::ansi`].

use std::env;

/// A job a colour does on the surface.
///
/// The list is closed on purpose. A new hue means a new job, and a new job means
/// a decision, not a call site that wanted one more shade of grey.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    /// What the model said, and what you typed.
    Prose,
    /// Metadata: a state word, the command under a `$`, a verb in a hint.
    Dim,
    /// Metadata fainter than [`Role::Dim`]: a separator, a count.
    Faint,
    /// The accent: `$`, the spinner, inline code.
    Accent,
    /// Your own words: the `◆` in front of a turn.
    User,
    /// Work that is waiting: the queued `◆` and the heading over it.
    Queued,
    /// The act: the `→` that steers.
    Steer,
    /// A failure: the `!` of a problem that stopped what was asked.
    Alert,
    /// A warning: a stopped tool, a retry, a `!` the surface carried on past.
    Warn,
    /// A heading in a reply.
    Heading,
    /// The band behind a turn. A fill, with no ink of its own.
    Band,
    /// The row the completion list has under its cursor. A fill.
    Selected,
}

/// One colour, named the way a terminal has always named them.
///
/// An exact token is an sRGB triple. The named variants are the sixteen slots a
/// terminal has always had, which a role falls back to when the terminal cannot
/// take an exact tone; [`Tone::Reset`] is the terminal's own default, which is
/// never written as an escape.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    /// An exact 24-bit tone.
    Rgb(u8, u8, u8),
    Black,
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
    Gray,
    DarkGray,
    LightRed,
    LightGreen,
    LightYellow,
    LightBlue,
    LightMagenta,
    LightCyan,
    White,
    /// Whatever the terminal draws by default.
    Reset,
}

/// How one role lands on the surface.
///
/// A tone in a slot, or the attribute a fill degrades to when there is no slot to
/// fill. A drawing surface maps this to its own style; a written stream maps it
/// to escapes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Paint {
    /// The words themselves.
    Foreground(Tone),
    /// The region behind them.
    Background(Tone),
    /// The selected row, on a terminal with no fill to give.
    Reversed,
    /// Nothing: a glyph on the terminal's own background.
    Plain,
}

/// The colours one role is written in, per background.
#[derive(Clone, Copy, Debug)]
struct Tones {
    prose: Tone,
    dim: Tone,
    faint: Tone,
    accent: Tone,
    user: Tone,
    queued: Tone,
    steer: Tone,
    alert: Tone,
    warn: Tone,
    heading: Tone,
    band: Tone,
    selected: Tone,
}

/// The neonchalk roles on the editor's own background.
const DARK: Tones = Tones {
    prose: Tone::Rgb(0xe8, 0xe8, 0xe8),
    dim: Tone::Rgb(0xba, 0xba, 0xba),
    faint: Tone::Rgb(0x75, 0x75, 0x75),
    accent: Tone::Rgb(0x49, 0xc0, 0xb6),
    user: Tone::Rgb(0x82, 0xcb, 0x4d),
    queued: Tone::Rgb(0xff, 0x8c, 0x00),
    steer: Tone::Rgb(0x02, 0xa7, 0xff),
    alert: Tone::Rgb(0xff, 0x50, 0x50),
    warn: Tone::Rgb(0xe0, 0xb0, 0x50),
    heading: Tone::Rgb(0x70, 0xb9, 0x50),
    // The band groups a turn; it is not a surface competing with the words on it.
    // Half a step off the page is all it takes to read as one region, and the
    // smaller step is what keeps dim metadata legible on it.
    band: Tone::Rgb(0x26, 0x22, 0x2d),
    selected: Tone::Rgb(0x33, 0x2d, 0x3f),
};

/// The same roles re-derived for paper, because an ink that reads on
/// `#201d26` does not read on `#fdf6e3`.
///
/// The two greens and the orange are the brief's; the rest are the dark tones
/// mixed toward the paper until each holds 4.5:1 against it.
const PAPER: Tones = Tones {
    prose: Tone::Rgb(0x20, 0x1d, 0x26),
    dim: Tone::Rgb(0x5f, 0x5a, 0x66),
    faint: Tone::Rgb(0x6f, 0x6a, 0x63),
    accent: Tone::Rgb(0x17, 0x75, 0x6c),
    user: Tone::Rgb(0x2f, 0x6e, 0x1c),
    queued: Tone::Rgb(0xa8, 0x47, 0x00),
    steer: Tone::Rgb(0x0d, 0x5f, 0x8f),
    alert: Tone::Rgb(0xb3, 0x26, 0x1e),
    warn: Tone::Rgb(0x7d, 0x5c, 0x0a),
    heading: Tone::Rgb(0x44, 0x6c, 0x1d),
    band: Tone::Rgb(0xf7, 0xf1, 0xe1),
    selected: Tone::Rgb(0xef, 0xe5, 0xcd),
};

/// The surface's colours, resolved once for the terminal it is drawn on.
#[derive(Clone, Debug)]
pub struct Palette {
    tones: Tones,
    slots: bool,
    plain: bool,
    paper: bool,
}

impl Palette {
    /// The palette for the terminal this process is talking to.
    ///
    /// `COLORTERM` is the only reliable word a terminal gives about 24-bit
    /// colour. Which way round the background is cannot be asked without a
    /// reply we can read without a poll syscall, so `SERVO_THEME=light` says so
    /// and dark is the assumption: a surface that guessed paper on a dark
    /// terminal would be unreadable, and the other way round is merely dimmer.
    pub fn detect() -> Self {
        let truecolor = env::var("COLORTERM")
            .is_ok_and(|value| matches!(value.as_str(), "truecolor" | "24bit"));
        let paper = env::var("SERVO_THEME").is_ok_and(|value| value.eq_ignore_ascii_case("light"));
        let plain = env::var_os("NO_COLOR").is_some();
        Self::new(truecolor, paper, plain)
    }

    /// The palette a terminal that answers all three questions would get.
    pub fn new(truecolor: bool, paper: bool, plain: bool) -> Self {
        Self {
            tones: if paper { PAPER } else { DARK },
            slots: !truecolor,
            plain,
            paper,
        }
    }

    /// The palette with no hue at all: attributes and glyphs only.
    ///
    /// What a stream that is not a terminal gets, and what `NO_COLOR` asks for.
    pub fn none() -> Self {
        Self {
            tones: DARK,
            slots: true,
            plain: true,
            paper: false,
        }
    }

    /// Whether nothing is coloured, which is the question a caller asks before
    /// writing an escape at all.
    pub fn plain(&self) -> bool {
        self.plain
    }

    /// Whether the page is paper, which anything drawing its own hues rather than
    /// a role has to ask.
    pub fn paper(&self) -> bool {
        self.paper
    }

    /// The same palette with colour turned off, for a stream that is not a
    /// terminal.
    ///
    /// The tones and the slot floor are kept: only the question of whether a hue
    /// reaches the reader changes, and `NO_COLOR` is already a no in either case.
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
    /// marked by its `◆` alone, and a selected row by being reversed.
    pub fn paint(&self, role: Role) -> Paint {
        if self.plain {
            return match role {
                Role::Selected => Paint::Reversed,
                _ => Paint::Plain,
            };
        }
        match role {
            Role::Band if self.slots => Paint::Plain,
            Role::Selected if self.slots => Paint::Reversed,
            Role::Band | Role::Selected => Paint::Background(self.tone(role)),
            role => Paint::Foreground(self.tone(role)),
        }
    }

    /// The tone a role is written in, before the slot floor or the absence of
    /// colour is applied.
    fn tone(&self, role: Role) -> Tone {
        let tones = &self.tones;
        let exact = match role {
            Role::Prose => tones.prose,
            Role::Dim => tones.dim,
            Role::Faint => tones.faint,
            Role::Accent => tones.accent,
            Role::User => tones.user,
            Role::Queued => tones.queued,
            Role::Steer => tones.steer,
            Role::Alert => tones.alert,
            Role::Warn => tones.warn,
            Role::Heading => tones.heading,
            Role::Band => tones.band,
            Role::Selected => tones.selected,
        };
        if !self.slots {
            return exact;
        }
        // The 16 slots are the terminal's, and they are named for a dark
        // background. The ink flips for paper; the hues keep their names, because
        // a user's yellow is their yellow on either background.
        match role {
            Role::Prose if self.paper => Tone::Black,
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
            Role::Band | Role::Selected => Tone::Reset,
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
        Self::detect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROLES: [Role; 12] = [
        Role::Prose,
        Role::Dim,
        Role::Faint,
        Role::Accent,
        Role::User,
        Role::Queued,
        Role::Steer,
        Role::Alert,
        Role::Warn,
        Role::Heading,
        Role::Band,
        Role::Selected,
    ];

    /// The relative luminance of an sRGB triple, the way WCAG defines it.
    fn luminance(tone: Tone) -> f64 {
        let Tone::Rgb(r, g, b) = tone else {
            panic!("{tone:?} is not an exact tone");
        };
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

    fn palette_tone(tones: Tones, role: Role, paper: bool) -> Tone {
        Palette {
            tones,
            slots: false,
            plain: false,
            paper,
        }
        .tone(role)
    }

    fn contrast(one: Tone, other: Tone) -> f64 {
        let (a, b) = (luminance(one), luminance(other));
        let (light, dark) = if a > b { (a, b) } else { (b, a) };
        (light + 0.05) / (dark + 0.05)
    }

    /// Every hue the surface spends is legible wherever it is drawn, on both
    /// backgrounds: a word over a turn's band, a row over the fill the selected
    /// row carries, and an error over the page.
    #[test]
    fn every_role_holds_its_contrast_wherever_it_is_drawn() {
        // Faint is a separator or a count and is never a word to read, so it
        // holds the metadata floor rather than the text one.
        // The backgrounds the design targets, which the palette does not paint:
        // the page is the terminal's, and only a band or a selected row is ours.
        const DARK_BG: Tone = Tone::Rgb(0x20, 0x1d, 0x26);
        const PAPER_BG: Tone = Tone::Rgb(0xfd, 0xf6, 0xe3);
        for (scheme, tones, paper, page) in [
            ("dark", DARK, false, DARK_BG),
            ("paper", PAPER, true, PAPER_BG),
        ] {
            for (role, behind) in [
                (Role::Faint, tones.band),
                (Role::Prose, tones.band),
                (Role::Dim, tones.band),
                (Role::Accent, tones.band),
                (Role::User, tones.band),
                (Role::Queued, tones.band),
                (Role::Heading, tones.band),
                (Role::Prose, tones.selected),
                (Role::Dim, tones.selected),
                (Role::Steer, page),
                (Role::Alert, page),
                (Role::Warn, page),
                (Role::Prose, page),
                (Role::Dim, page),
            ] {
                let ratio = contrast(palette_tone(tones, role, paper), behind);
                let floor = if role == Role::Faint { 3.0 } else { 4.4 };
                assert!(
                    ratio >= floor,
                    "{scheme} {role:?} is {ratio:.2}:1 on {behind:?}"
                );
            }
        }
    }

    /// The one green is your own words and the one blue is the act: a role that
    /// changed hue between two call sites would be two signals meaning one thing.
    #[test]
    fn no_hue_does_two_jobs() {
        let palette = Palette::new(true, false, false);
        let tones: Vec<Tone> = ROLES.iter().map(|role| palette.tone(*role)).collect();
        for (at, role) in ROLES.iter().enumerate() {
            for other in &tones[at + 1..] {
                assert_ne!(tones[at], *other, "{role:?} shares a tone with another job");
            }
        }
    }

    /// A terminal that has sixteen colours gets sixteen colours: a role with a
    /// slot asks for it, and one without degrades to an attribute rather than to
    /// a hue from somewhere else.
    #[test]
    fn the_slots_are_asked_for_by_role_and_the_fills_degrade() {
        let slots = Palette::new(false, false, false);
        assert_eq!(slots.paint(Role::Accent), Paint::Foreground(Tone::Cyan));
        assert_eq!(slots.paint(Role::User), Paint::Foreground(Tone::Green));
        assert_eq!(slots.paint(Role::Steer), Paint::Foreground(Tone::LightBlue));
        assert_eq!(slots.paint(Role::Prose), Paint::Foreground(Tone::White));
        assert_eq!(
            slots.paint(Role::Band),
            Paint::Plain,
            "no slot is a band, so a turn is marked by its diamond alone"
        );
        assert_eq!(slots.paint(Role::Selected), Paint::Reversed);
        let paper = Palette::new(false, true, false);
        assert_eq!(paper.paint(Role::Prose), Paint::Foreground(Tone::Black));
        let exact = Palette::new(true, false, false);
        assert_eq!(exact.paint(Role::Band), Paint::Background(DARK.band));
    }

    /// A stream that is not a terminal loses the hue and nothing else: the tones
    /// and the slot floor stay, and the no it was given is never undone.
    #[test]
    fn a_stream_without_colour_keeps_the_tones_and_only_loses_the_hue() {
        let exact = Palette::new(true, false, false);
        let muted = exact.clone().with_colour(false);
        assert!(muted.plain(), "a written stream gets no hue");
        assert!(!muted.paper(), "the background did not change");
        assert!(!exact.plain(), "colour was on to begin with");
        assert_eq!(muted.paint(Role::Accent), Paint::Plain);
        assert!(
            muted.with_colour(true).plain(),
            "a no is not undone by being asked again"
        );
        // A palette that was plain to begin with stays plain: `NO_COLOR` is a no
        // whichever way the stream is written.
        assert!(Palette::none().with_colour(true).plain());
    }

    /// The escape a written stream puts in front of a role is the same role the
    /// drawn surface spends, either as an exact triple or as one of the sixteen
    /// slots, and a fill with no slot to give writes nothing at all.
    #[test]
    fn a_written_stream_names_the_same_role_in_an_escape() {
        let exact = Palette::new(true, false, false);
        assert_eq!(exact.ansi(Role::Accent), "\x1b[38;2;73;192;182m");
        assert_eq!(exact.ansi(Role::Alert), "\x1b[38;2;255;80;80m");
        assert_eq!(Palette::none().ansi(Role::Accent), "");
        let slots = Palette::new(false, false, false);
        for (role, escape) in [
            (Role::Prose, "\x1b[97m"),
            (Role::Dim, "\x1b[37m"),
            (Role::Faint, "\x1b[90m"),
            (Role::Accent, "\x1b[36m"),
            (Role::User, "\x1b[32m"),
            (Role::Queued, "\x1b[33m"),
            (Role::Steer, "\x1b[94m"),
            (Role::Alert, "\x1b[91m"),
            (Role::Warn, "\x1b[93m"),
            (Role::Heading, "\x1b[92m"),
        ] {
            assert_eq!(slots.ansi(role), escape, "{role:?}");
        }
        // A band and a selected row are fills, and a written stream has no cell
        // to fill: neither an exact tone nor the terminal's default is an escape
        // anyone writes.
        for palette in [slots.clone(), exact.clone()] {
            assert_eq!(palette.ansi(Role::Band), "");
            assert_eq!(palette.ansi(Role::Selected), "");
        }
        // Paper flips the ink and keeps the twelve hues: a paper prose is black.
        assert_eq!(
            Palette::new(false, true, false).ansi(Role::Prose),
            "\x1b[30m"
        );
    }

    /// The palette a caller does not choose is the one the terminal is asked for.
    #[test]
    fn a_default_palette_is_detected_rather_than_guessed() {
        let (default, asked) = (Palette::default(), Palette::detect());
        assert_eq!(default.plain(), asked.plain());
        assert_eq!(default.paper(), asked.paper());
        assert_eq!(
            default.paint(Role::Accent),
            asked.paint(Role::Accent),
            "the same terminal gets the same accent"
        );
    }

    /// With no colour the glyphs carry everything, so nothing is painted in one.
    #[test]
    fn without_colour_no_role_asks_for_a_hue() {
        for palette in [Palette::none(), Palette::new(true, false, true)] {
            assert!(palette.plain());
            for role in ROLES {
                let expected = match role {
                    Role::Selected => Paint::Reversed,
                    _ => Paint::Plain,
                };
                assert_eq!(palette.paint(role), expected, "{role:?} with no colour");
            }
        }
    }
}

//! The surface's colours, as jobs rather than as colour codes.
//!
//! One table decides every hue the surface can spend. Drawing asks for a role and
//! gets a [`Paint`] back, so no call site can reach past the palette and pick a
//! colour of its own: if a hue is on the screen, it was decided here.
//!
//! The table is a [`Theme`]: sixteen role tones, fourteen code tones for the
//! highlighted snippets in a reply, and optionally the page the surface draws
//! on. A [`Palette`] is a theme resolved for one terminal. When the terminal says
//! it has 24-bit colour the tones are exact; otherwise each role falls back to
//! the 16 slots it belongs to, and where a slot cannot carry the job at all (a
//! fill, the selected row) the role degrades to an attribute instead of to a
//! different hue. With no colour at all (`NO_COLOR`, or a stream that is not a
//! terminal) every role is an attribute and the glyphs carry every distinction on
//! their own.
//!
//! Five themes are built in: `dark` and `light` are the neonchalk editor's tones
//! on the two backgrounds it was drawn for, the two `-high-contrast` themes hold
//! 7:1, and `ansi` never asks for an exact tone at all. A user theme is one of
//! those with some tones replaced, built with the `with_*` methods.
//!
//! Nothing here knows about a drawing library. [`Paint`] names a tone and the
//! slot it goes in (the foreground, the background, or the reverse attribute) and
//! each surface turns that into whatever its own renderer draws with. The
//! terminal frontend has that adapter in `palette_style.rs`; a line written to
//! stderr has [`Palette::ansi`].

use std::env;

mod themes;

/// An exact sRGB colour.
pub type Rgb = (u8, u8, u8);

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
    /// A key in a binding or a shortcut: the keys, without the `+` between them.
    Key,
    /// A file mention: the `@` and the path it names.
    Mention,
    /// Text held as a paste rather than typed in.
    Paste,
    /// The field in shell mode, and the control that runs a `!` command.
    Shell,
    /// The band behind a turn. A fill, with no ink of its own.
    Band,
    /// The row the completion list has under its cursor. A fill.
    Selected,
    /// The page the whole surface is drawn on. A fill, and the only role a theme
    /// may leave without a tone: then the terminal's own background shows.
    Page,
}

impl Role {
    /// Every role.
    pub const ALL: [Role; 17] = [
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
        Role::Key,
        Role::Mention,
        Role::Paste,
        Role::Shell,
        Role::Band,
        Role::Selected,
        Role::Page,
    ];

    /// The roles every theme gives a tone, which is every role but
    /// [`Role::Page`].
    pub const TONED: [Role; 16] = [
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
        Role::Key,
        Role::Mention,
        Role::Paste,
        Role::Shell,
        Role::Band,
        Role::Selected,
    ];

    /// The role's name as a theme file spells it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Role::Prose => "prose",
            Role::Dim => "dim",
            Role::Faint => "faint",
            Role::Accent => "accent",
            Role::User => "user",
            Role::Queued => "queued",
            Role::Steer => "steer",
            Role::Alert => "alert",
            Role::Warn => "warn",
            Role::Heading => "heading",
            Role::Key => "key",
            Role::Mention => "mention",
            Role::Paste => "paste",
            Role::Shell => "shell",
            Role::Band => "band",
            Role::Selected => "selected",
            Role::Page => "page",
        }
    }

    /// The position of a toned role in a theme's table.
    fn slot(self) -> Option<usize> {
        Role::TONED.iter().position(|toned| *toned == self)
    }
}

/// A token group in a highlighted snippet, as the author's editor colours it.
///
/// A snippet in a reply is a snapshot of the editor the code would be written
/// in, so it has tones of its own rather than borrowing the surface's roles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    /// A control or storage word, weighted italic.
    Keyword,
    /// A literal string, delimiters included.
    String,
    /// A call or declaration: a function, method, macro, or JSX tag.
    Function,
    /// A name the code introduces or reads: variables, fields, attributes.
    Variable,
    /// A comment, including the marker that opens it.
    Comment,
    /// Punctuation and operators.
    Delimiter,
    /// A type, primitive, builtin or constant-name special.
    Type,
    /// A number or a boolean literal.
    Constant,
    /// A regular expression body, cyan in the tree-sitter captures.
    Regex,
    /// The scheme's violet, spent on TypeScript's special punctuation.
    Special,
    /// An annotation or decorator, grey in the tree-sitter captures.
    PreProc,
    /// Anything the grammar flags as wrong.
    Error,
    /// A section name in a document, and a syntax's own headings.
    Title,
    /// The prose tone: a token the scheme has no opinion about.
    Normal,
}

impl Code {
    /// Every group.
    pub const ALL: [Code; 14] = [
        Code::Keyword,
        Code::String,
        Code::Function,
        Code::Variable,
        Code::Comment,
        Code::Delimiter,
        Code::Type,
        Code::Constant,
        Code::Regex,
        Code::Special,
        Code::PreProc,
        Code::Error,
        Code::Title,
        Code::Normal,
    ];

    /// The group's name as a theme file spells it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Code::Keyword => "keyword",
            Code::String => "string",
            Code::Function => "function",
            Code::Variable => "variable",
            Code::Comment => "comment",
            Code::Delimiter => "delimiter",
            Code::Type => "type",
            Code::Constant => "constant",
            Code::Regex => "regex",
            Code::Special => "special",
            Code::PreProc => "preproc",
            Code::Error => "error",
            Code::Title => "title",
            Code::Normal => "normal",
        }
    }

    /// Whether the group is drawn in italics, which is an attribute and so
    /// survives every palette, the plain one included.
    #[must_use]
    pub fn italic(self) -> bool {
        self == Code::Keyword
    }

    fn slot(self) -> usize {
        Code::ALL
            .iter()
            .position(|group| *group == self)
            .expect("every group is in the list")
    }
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

/// Which background a theme's ink was chosen for.
///
/// The 16 slots are the terminal's, and they are named for a dark background, so
/// a theme made for paper needs its prose slot flipped to black. It decides
/// nothing else: the hues keep their names, because a user's yellow is their
/// yellow on either background.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ground {
    /// Light ink on a dark page.
    Dark,
    /// Dark ink on a light page.
    Paper,
}

/// Every tone the surface can spend, under one name.
///
/// A built-in theme is one of the tables in `themes.rs`. A user theme is a
/// built-in with some tones replaced, so it carries the base's ink, its page,
/// and the tones it did not touch: a role added later reaches every user theme
/// without the file changing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theme {
    name: String,
    ground: Ground,
    slots_only: bool,
    page: Option<Rgb>,
    roles: [Rgb; 16],
    code: [Rgb; 14],
}

impl Theme {
    /// The names of the built-in themes, in the order a listing shows them.
    pub const BUILTIN: [&'static str; 5] = [
        "dark",
        "light",
        "dark-high-contrast",
        "light-high-contrast",
        "ansi",
    ];

    fn from_table(table: &themes::Table) -> Self {
        Self {
            name: table.name.to_owned(),
            ground: table.ground,
            slots_only: table.slots_only,
            page: table.page,
            roles: table.roles,
            code: table.code,
        }
    }

    /// The built-in theme called `name`, if there is one.
    #[must_use]
    pub fn builtin(name: &str) -> Option<Self> {
        let table = match name {
            "dark" => &themes::DARK,
            "light" => &themes::LIGHT,
            "dark-high-contrast" => &themes::DARK_HIGH_CONTRAST,
            "light-high-contrast" => &themes::LIGHT_HIGH_CONTRAST,
            "ansi" => &themes::ANSI,
            _ => return None,
        };
        Some(Self::from_table(table))
    }

    /// The default theme: the neonchalk scheme on a dark page.
    #[must_use]
    pub fn dark() -> Self {
        Self::from_table(&themes::DARK)
    }

    /// The theme's name: the stem of its file, or a built-in's own name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Which background the theme's ink was chosen for.
    #[must_use]
    pub fn ground(&self) -> Ground {
        self.ground
    }

    /// Whether the theme asks the terminal for its own sixteen colours on every
    /// terminal, so the exact tones in its tables are never drawn.
    #[must_use]
    pub fn slots_only(&self) -> bool {
        self.slots_only
    }

    /// The page the theme paints, or `None` when the terminal's own background
    /// shows.
    #[must_use]
    pub fn page(&self) -> Option<Rgb> {
        self.page
    }

    /// The exact tone of a role. [`Role::Page`] has one only when the theme paints
    /// a page.
    #[must_use]
    pub fn role(&self, role: Role) -> Option<Rgb> {
        match role.slot() {
            Some(at) => Some(self.roles[at]),
            None => self.page,
        }
    }

    /// The exact tone of a code group.
    #[must_use]
    pub fn code(&self, group: Code) -> Rgb {
        self.code[group.slot()]
    }

    /// The same theme under another name.
    #[must_use]
    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// The same theme with one role's tone replaced. [`Role::Page`] starts
    /// painting a page.
    #[must_use]
    pub fn with_role(mut self, role: Role, tone: Rgb) -> Self {
        match role.slot() {
            Some(at) => self.roles[at] = tone,
            None => self.page = Some(tone),
        }
        self
    }

    /// The same theme with one code group's tone replaced.
    #[must_use]
    pub fn with_code(mut self, group: Code, tone: Rgb) -> Self {
        self.code[group.slot()] = tone;
        self
    }

    /// The same theme with its page left to the terminal.
    #[must_use]
    pub fn without_page(mut self) -> Self {
        self.page = None;
        self
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::dark()
    }
}

/// Whether `name` can be a theme's name: the stem of a file in the themes
/// directory.
///
/// Lower-case words joined by `-` or `_`, at most 64 characters, so a name can
/// never carry a path.
#[must_use]
pub fn is_theme_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_lowercase() || first.is_ascii_digit())
        && name.len() <= 64
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// An sRGB colour from `#rrggbb`, which is the one spelling a theme file takes.
#[must_use]
pub fn parse_hex(text: &str) -> Option<Rgb> {
    let digits = text.strip_prefix('#')?;
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(digits, 16).ok()?;
    Some(((value >> 16) as u8, (value >> 8) as u8, value as u8))
}

/// The `#rrggbb` spelling of a colour.
#[must_use]
pub fn hex((r, g, b): Rgb) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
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
        let plain = env::var_os("NO_COLOR").is_some();
        Self::new(theme, truecolor, plain)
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
            Role::Mention => Tone::Blue,
            Role::Paste => Tone::Magenta,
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
mod tests {
    use super::*;

    fn theme(name: &str) -> Theme {
        Theme::builtin(name).unwrap_or_else(|| panic!("{name} is a built-in theme"))
    }

    /// The relative luminance of an sRGB triple, the way WCAG defines it.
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

    fn contrast(one: Rgb, other: Rgb) -> f64 {
        let (a, b) = (luminance(one), luminance(other));
        let (light, dark) = if a > b { (a, b) } else { (b, a) };
        (light + 0.05) / (dark + 0.05)
    }

    /// The tone a role is painted in on a terminal with 24-bit colour.
    fn exact(theme: &Theme, role: Role) -> Rgb {
        theme.role(role).expect("this role has a tone")
    }

    /// Every hue the surface spends is legible wherever it is drawn, on both
    /// default backgrounds: a word over a turn's band, a row over the fill the
    /// selected row carries, and an error over the page.
    #[test]
    fn every_role_holds_its_contrast_wherever_it_is_drawn() {
        for name in ["dark", "light"] {
            let theme = theme(name);
            let page = exact(&theme, Role::Page);
            let (band, selected) = (exact(&theme, Role::Band), exact(&theme, Role::Selected));
            // Faint is a separator or a count and is never a word to read, so it
            // holds the metadata floor rather than the text one. The page is the
            // one the palette paints, so the roles are checked against it.
            for (role, behind) in [
                (Role::Faint, band),
                (Role::Prose, band),
                (Role::Dim, band),
                (Role::Accent, band),
                (Role::User, band),
                (Role::Queued, band),
                (Role::Heading, band),
                (Role::Prose, selected),
                (Role::Dim, selected),
                (Role::Steer, page),
                (Role::Alert, page),
                (Role::Warn, page),
                (Role::Prose, page),
                (Role::Dim, page),
            ] {
                let ratio = contrast(exact(&theme, role), behind);
                let floor = if role == Role::Faint { 3.0 } else { 4.4 };
                assert!(
                    ratio >= floor,
                    "{name} {role:?} is {ratio:.2}:1 on {behind:?}"
                );
            }
        }
    }

    /// The high-contrast themes hold 7:1 for every word, on every surface a word
    /// can land on, and 4.5:1 for the metadata that is not one.
    #[test]
    fn the_high_contrast_themes_hold_seven_to_one_everywhere() {
        for name in ["dark-high-contrast", "light-high-contrast"] {
            let theme = theme(name);
            let page = exact(&theme, Role::Page);
            let fills = [
                page,
                exact(&theme, Role::Band),
                exact(&theme, Role::Selected),
            ];
            for role in Role::TONED {
                if matches!(role, Role::Band | Role::Selected) {
                    continue;
                }
                let floor = if role == Role::Faint { 4.5 } else { 7.0 };
                for behind in fills {
                    let ratio = contrast(exact(&theme, role), behind);
                    assert!(
                        ratio >= floor,
                        "{name} {role:?} is {ratio:.2}:1 on {behind:?}"
                    );
                }
            }
            for group in Code::ALL {
                let ratio = contrast(theme.code(group), page);
                assert!(ratio >= 7.0, "{name} {group:?} is {ratio:.2}:1");
            }
        }
    }

    /// A snippet on paper reads, the prose tone first: an unhighlighted line
    /// taking the dark scheme's near-white would be a snippet nobody can see
    /// against the page it is drawn on. The dark scheme is the editor's own and
    /// is not held to a floor: this is a second view of one scheme, not a second
    /// scheme.
    #[test]
    fn every_code_tone_on_paper_holds_its_contrast() {
        let theme = theme("light");
        let page = exact(&theme, Role::Page);
        for group in Code::ALL {
            let ratio = contrast(theme.code(group), page);
            assert!(ratio >= 4.5, "{group:?} holds {ratio:.2}:1");
        }
    }

    /// The paper code tones are the dark scheme's with their luminance scaled
    /// down until each clears 4.6:1 against the page, and a tone that already
    /// reads is left exactly as it is. The table is the recorded output of that
    /// rule, so a change to either shows up here.
    #[test]
    fn the_light_code_tones_are_the_dark_ones_brought_down_to_read() {
        fn linear(value: u8) -> f64 {
            let value = f64::from(value) / 255.0;
            if value <= 0.039_28 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        }
        fn srgb(value: f64) -> u8 {
            let value = if value <= 0.003_130_8 {
                value * 12.92
            } else {
                1.055 * value.powf(1.0 / 2.4) - 0.055
            };
            (value * 255.0).round().clamp(0.0, 255.0) as u8
        }
        let (dark, light) = (theme("dark"), theme("light"));
        let page = exact(&light, Role::Page);
        let limit = (luminance(page) + 0.05) / 4.6 - 0.05;
        for group in Code::ALL {
            let from = dark.code(group);
            let y = luminance(from);
            let expected = if y <= limit {
                from
            } else {
                let scale = limit / y;
                (
                    srgb(linear(from.0) * scale),
                    srgb(linear(from.1) * scale),
                    srgb(linear(from.2) * scale),
                )
            };
            assert_eq!(light.code(group), expected, "{group:?}");
        }
    }

    /// The one green is your own words and the one blue is the act: a role that
    /// changed hue between two call sites would be two signals meaning one thing.
    #[test]
    fn no_hue_does_two_jobs() {
        for name in Theme::BUILTIN {
            let theme = theme(name);
            let palette = Palette::new(theme.clone(), true, false);
            // `ansi` has no exact tones to compare: its slots are checked below.
            if theme.slots_only() {
                continue;
            }
            let tones: Vec<Tone> = Role::ALL.iter().map(|role| palette.tone(*role)).collect();
            for (at, role) in Role::ALL.iter().enumerate() {
                for other in &tones[at + 1..] {
                    assert_ne!(
                        tones[at], *other,
                        "{name}: {role:?} shares a tone with another job"
                    );
                }
            }
        }
    }

    /// A terminal that has sixteen colours gets sixteen colours: a role with a
    /// slot asks for it, and one without degrades to an attribute rather than to
    /// a hue from somewhere else.
    #[test]
    fn the_slots_are_asked_for_by_role_and_the_fills_degrade() {
        let slots = Palette::new(Theme::dark(), false, false);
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
        assert_eq!(
            slots.paint(Role::Page),
            Paint::Plain,
            "no slot is a page, so the terminal's own background shows"
        );
        let paper = Palette::new(theme("light"), false, false);
        assert_eq!(paper.paint(Role::Prose), Paint::Foreground(Tone::Black));
        let exact = Palette::new(Theme::dark(), true, false);
        assert_eq!(
            exact.paint(Role::Band),
            Paint::Background(Tone::Rgb(0x26, 0x22, 0x2d))
        );
    }

    /// The page is painted where the terminal can take an exact tone and the
    /// theme has one, and nowhere else: a theme that never paints the page, and
    /// a terminal with sixteen colours, both leave the terminal's own background.
    #[test]
    fn the_page_is_painted_only_where_there_is_a_page_and_a_tone_to_paint_it() {
        for (name, page) in [
            ("dark", Tone::Rgb(0x20, 0x1d, 0x26)),
            ("light", Tone::Rgb(0xfd, 0xf6, 0xe3)),
            ("dark-high-contrast", Tone::Rgb(0, 0, 0)),
            ("light-high-contrast", Tone::Rgb(0xff, 0xff, 0xff)),
        ] {
            let exact = Palette::new(theme(name), true, false);
            assert_eq!(exact.paint(Role::Page), Paint::Background(page), "{name}");
            let slots = Palette::new(theme(name), false, false);
            assert_eq!(
                slots.paint(Role::Page),
                Paint::Plain,
                "{name} on 16 colours"
            );
            let plain = Palette::new(theme(name), true, true);
            assert_eq!(
                plain.paint(Role::Page),
                Paint::Plain,
                "{name} with no colour"
            );
        }
        let ansi = Palette::new(theme("ansi"), true, false);
        assert_eq!(ansi.paint(Role::Page), Paint::Plain, "ansi never paints");
        let bare = Palette::new(Theme::dark().without_page(), true, false);
        assert_eq!(bare.paint(Role::Page), Paint::Plain, "a theme with no page");
    }

    /// `ansi` asks for slots on a terminal that could take every exact tone, and
    /// leaves the prose to the terminal's own ink instead of guessing which way
    /// round its background is.
    #[test]
    fn the_ansi_theme_asks_the_terminal_for_every_hue() {
        let palette = Palette::new(theme("ansi"), true, false);
        assert_eq!(palette.paint(Role::Accent), Paint::Foreground(Tone::Cyan));
        assert_eq!(palette.paint(Role::Prose), Paint::Foreground(Tone::Reset));
        assert_eq!(palette.paint(Role::Band), Paint::Plain);
        assert_eq!(palette.paint(Role::Selected), Paint::Reversed);
        assert_eq!(
            palette.code(Code::Keyword),
            Paint::Foreground(Tone::Magenta)
        );
        assert_eq!(palette.code(Code::Normal), Paint::Foreground(Tone::Reset));
        assert_eq!(
            palette.ansi(Role::Prose),
            "",
            "the default ink is not written"
        );
        assert_eq!(palette.ansi(Role::Accent), "\x1b[36m");
    }

    /// A snippet on a terminal with sixteen colours is drawn in the slots its
    /// groups belong to, not in exact tones the terminal would have to guess at.
    #[test]
    fn a_snippet_falls_back_to_the_slots_on_a_terminal_without_24_bit_colour() {
        let slots = Palette::new(Theme::dark(), false, false);
        for (group, tone) in [
            (Code::Keyword, Tone::Magenta),
            (Code::String, Tone::Red),
            (Code::Function, Tone::LightBlue),
            (Code::Variable, Tone::LightGreen),
            (Code::Comment, Tone::Green),
            (Code::Delimiter, Tone::Gray),
            (Code::Type, Tone::Cyan),
            (Code::Constant, Tone::LightMagenta),
            (Code::Regex, Tone::Cyan),
            (Code::Special, Tone::Blue),
            (Code::PreProc, Tone::DarkGray),
            (Code::Error, Tone::LightRed),
            (Code::Title, Tone::LightGreen),
            (Code::Normal, Tone::White),
        ] {
            assert_eq!(slots.code(group), Paint::Foreground(tone), "{group:?}");
        }
        let paper = Palette::new(theme("light"), false, false);
        assert_eq!(paper.code(Code::Normal), Paint::Foreground(Tone::Black));
        let exact = Palette::new(Theme::dark(), true, false);
        assert_eq!(
            exact.code(Code::Keyword),
            Paint::Foreground(Tone::Rgb(0xda, 0x0c, 0xaa))
        );
        assert_eq!(Palette::none().code(Code::Keyword), Paint::Plain);
    }

    /// A stream that is not a terminal loses the hue and nothing else: the tones
    /// and the slot floor stay, and the no it was given is never undone.
    #[test]
    fn a_stream_without_colour_keeps_the_tones_and_only_loses_the_hue() {
        let exact = Palette::new(Theme::dark(), true, false);
        let muted = exact.clone().with_colour(false);
        assert!(muted.plain(), "a written stream gets no hue");
        assert_eq!(muted.theme(), exact.theme(), "the theme did not change");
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
        let exact = Palette::new(Theme::dark(), true, false);
        assert_eq!(exact.ansi(Role::Accent), "\x1b[38;2;73;192;182m");
        assert_eq!(exact.ansi(Role::Alert), "\x1b[38;2;255;80;80m");
        assert_eq!(Palette::none().ansi(Role::Accent), "");
        let slots = Palette::new(Theme::dark(), false, false);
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
        // A band, a selected row and a page are fills, and a written stream has no
        // cell to fill: neither an exact tone nor the terminal's default is an
        // escape anyone writes.
        for palette in [slots.clone(), exact.clone()] {
            for fill in [Role::Band, Role::Selected, Role::Page] {
                assert_eq!(palette.ansi(fill), "", "{fill:?}");
            }
        }
        // Paper flips the ink and keeps the hues: a paper prose is black.
        assert_eq!(
            Palette::new(theme("light"), false, false).ansi(Role::Prose),
            "\x1b[30m"
        );
    }

    /// The palette a caller does not choose is the default theme as the terminal
    /// is asked for it.
    #[test]
    fn a_default_palette_is_the_dark_theme_on_the_terminal_it_is_asked_of() {
        let (default, asked) = (Palette::default(), Palette::for_terminal(Theme::dark()));
        assert_eq!(default.theme().name(), "dark");
        assert_eq!(default.plain(), asked.plain());
        assert_eq!(
            default.paint(Role::Accent),
            asked.paint(Role::Accent),
            "the same terminal gets the same accent"
        );
    }

    /// With no colour the glyphs carry everything, so nothing is painted in one.
    #[test]
    fn without_colour_no_role_asks_for_a_hue() {
        for palette in [
            Palette::none(),
            Palette::new(Theme::dark(), true, true),
            Palette::new(theme("light-high-contrast"), true, true),
        ] {
            assert!(palette.plain());
            for role in Role::ALL {
                let expected = match role {
                    Role::Selected => Paint::Reversed,
                    _ => Paint::Plain,
                };
                assert_eq!(palette.paint(role), expected, "{role:?} with no colour");
            }
            for group in Code::ALL {
                assert_eq!(
                    palette.code(group),
                    Paint::Plain,
                    "{group:?} with no colour"
                );
            }
        }
    }

    /// Every built-in resolves by its name, and a name nobody ships resolves to
    /// nothing rather than to a default.
    #[test]
    fn every_built_in_is_found_by_its_own_name() {
        for name in Theme::BUILTIN {
            assert_eq!(theme(name).name(), name);
            assert!(is_theme_name(name), "{name} is a valid theme name");
        }
        assert!(Theme::builtin("solarized").is_none());
        assert!(Theme::builtin("Dark").is_none(), "names are case-sensitive");
        assert_eq!(Theme::dark(), theme("dark"));
    }

    /// A user theme is a built-in with tones replaced: what it did not touch is
    /// the base's, down to the ink the slot floor flips on.
    #[test]
    fn a_user_theme_replaces_tones_and_keeps_the_rest() {
        let made = theme("light")
            .named("dusk")
            .with_role(Role::Accent, (1, 2, 3))
            .with_role(Role::Page, (4, 5, 6))
            .with_code(Code::Keyword, (7, 8, 9));
        assert_eq!(made.name(), "dusk");
        assert_eq!(made.role(Role::Accent), Some((1, 2, 3)));
        assert_eq!(made.page(), Some((4, 5, 6)));
        assert_eq!(made.code(Code::Keyword), (7, 8, 9));
        assert_eq!(made.role(Role::Prose), theme("light").role(Role::Prose));
        assert_eq!(made.code(Code::String), theme("light").code(Code::String));
        assert_eq!(made.ground(), Ground::Paper);
        let bare = made.clone().without_page();
        assert_eq!(bare.page(), None);
        assert_eq!(bare.role(Role::Page), None);
    }

    /// A name is the stem of a file and nothing else: it cannot name a path, a
    /// hidden file, or an empty stem.
    #[test]
    fn a_theme_name_can_never_carry_a_path() {
        for good in ["dark", "dusk-2", "my_theme", "0day", &"a".repeat(64)] {
            assert!(is_theme_name(good), "{good}");
        }
        for bad in [
            "",
            "Dark",
            "-dark",
            "_dark",
            "a b",
            "a/b",
            "../x",
            ".hidden",
            "dark.json",
            "é",
            &"a".repeat(65),
        ] {
            assert!(!is_theme_name(bad), "{bad:?}");
        }
    }

    /// The one colour spelling a theme file takes is six hex digits behind a
    /// `#`, and it round-trips.
    #[test]
    fn a_colour_is_six_hex_digits_behind_a_hash() {
        assert_eq!(parse_hex("#49c0b6"), Some((0x49, 0xc0, 0xb6)));
        assert_eq!(parse_hex("#49C0B6"), Some((0x49, 0xc0, 0xb6)));
        assert_eq!(hex((0x49, 0xc0, 0xb6)), "#49c0b6");
        assert_eq!(hex((0, 0, 0)), "#000000");
        for bad in ["49c0b6", "#49c0b", "#49c0b6f", "#49c0bg", "#fff", "", "#"] {
            assert_eq!(parse_hex(bad), None, "{bad:?}");
        }
    }

    /// Names and groups round-trip through the spellings a theme file uses, and
    /// no two share one.
    #[test]
    fn role_and_group_names_are_unique() {
        let roles: std::collections::BTreeSet<_> = Role::ALL.iter().map(|r| r.name()).collect();
        assert_eq!(roles.len(), Role::ALL.len());
        let groups: std::collections::BTreeSet<_> = Code::ALL.iter().map(|g| g.name()).collect();
        assert_eq!(groups.len(), Code::ALL.len());
        assert_eq!(Role::TONED.len() + 1, Role::ALL.len());
        // A surface that keeps one style per group indexes by the discriminant, so
        // the order of the list is part of the contract.
        for (at, group) in Code::ALL.iter().enumerate() {
            assert_eq!(*group as usize, at, "{group:?}");
        }
        assert!(Code::Keyword.italic());
        assert!(Code::ALL.iter().filter(|group| group.italic()).count() == 1);
    }
}

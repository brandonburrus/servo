//! The surface's colours, as jobs rather than as colour codes.
//!
//! One table decides every hue the surface can spend. Drawing asks for a role and
//! gets a [`Paint`] back, so no call site can reach past the palette and pick a
//! colour of its own: if a hue is on the screen, it was decided here.
//!
//! The table is a [`Theme`]: twelve role tones, fourteen code tones for the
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
    pub const ALL: [Role; 13] = [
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
        Role::Page,
    ];

    /// The roles every theme gives a tone, which is every role but
    /// [`Role::Page`].
    pub const TONED: [Role; 12] = [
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
    roles: [Rgb; 12],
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

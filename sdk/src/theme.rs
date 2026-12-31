//! The semantic colour table: roles, tones, and themes as data.
//!
//! A [`Theme`] names tones for the surface's roles and code groups without
//! knowing anything about a terminal. [`crate::palette::Palette`] resolves one
//! for the terminal it is drawn on.

use std::sync::Arc;

use crate::protocol::AgentProgram;

mod themes;

/// An exact sRGB colour.
pub type Rgb = (u8, u8, u8);

/// A job a colour does on the surface.
///
/// The list is closed on purpose. A new hue means a new job, and a new job means
/// a decision, not a call site that wanted one more shade of grey.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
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
    /// Text held as a paste rather than typed in.
    Paste,
    /// What somebody else does or decides: the name of an agent and the mark of its work,
    /// the reviewer, and on a page what another level sets.
    Agent,
    /// Claude Code, as an agent of Servo.
    ClaudeCode,
    /// Codex, as an agent of Servo.
    Codex,
    /// Everything that is a workflow: its name, and the mark of each line about it.
    Workflow,
    /// Another session of the owner's: the `&` in front of its name.
    Session,
    /// What is open on GitHub: the number of an issue or a pull request.
    GithubOpen,
    /// What is merged on GitHub, or closed because it is done.
    GithubMerged,
    /// A pull request that was closed on GitHub and not merged.
    GithubClosed,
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
    pub const ALL: [Role; 24] = [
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
        Role::Paste,
        Role::Agent,
        Role::ClaudeCode,
        Role::Codex,
        Role::Workflow,
        Role::Session,
        Role::GithubOpen,
        Role::GithubMerged,
        Role::GithubClosed,
        Role::Shell,
        Role::Band,
        Role::Selected,
        Role::Page,
    ];

    /// The roles every theme gives a tone, which is every role but
    /// [`Role::Page`].
    pub const TONED: [Role; 23] = [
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
        Role::Paste,
        Role::Agent,
        Role::ClaudeCode,
        Role::Codex,
        Role::Workflow,
        Role::Session,
        Role::GithubOpen,
        Role::GithubMerged,
        Role::GithubClosed,
        Role::Shell,
        Role::Band,
        Role::Selected,
    ];

    /// The role of an agent by what it was started from, where the other programs that can be
    /// agents have one of their own.
    #[must_use]
    pub fn of_agent(name: &str) -> Self {
        match AgentProgram::named(name) {
            Some(AgentProgram::ClaudeCode) => Role::ClaudeCode,
            Some(AgentProgram::Codex) => Role::Codex,
            None => Role::Agent,
        }
    }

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
            Role::Paste => "paste",
            Role::Agent => "agent",
            Role::ClaudeCode => "claude_code",
            Role::Codex => "codex",
            Role::Workflow => "workflow",
            Role::Session => "session",
            Role::GithubOpen => "github_open",
            Role::GithubMerged => "github_merged",
            Role::GithubClosed => "github_closed",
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
    pub(crate) ground: Ground,
    pub(crate) slots_only: bool,
    page: Option<Rgb>,
    roles: [Rgb; 23],
    code: [Rgb; 14],
    /// The themes for a dark page and for a light one, when this one follows the terminal's.
    pair: Option<Arc<[Theme; 2]>>,
}

impl Theme {
    /// The names of the built-in themes, in the order a listing shows them.
    pub const BUILTIN: [&'static str; 6] = [
        "auto",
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
            pair: None,
        }
    }

    /// `auto`: `dark` on a terminal with a dark page and `light` on one with a light page.
    ///
    /// Until [`on`](Self::on) says which it is, it has the tones of `dark`.
    #[must_use]
    pub fn following(dark: Self, light: Self) -> Self {
        let pair = Arc::new([dark.clone(), light]);
        Self {
            name: "auto".to_owned(),
            pair: Some(pair),
            ..dark
        }
    }

    /// Whether the theme depends on the terminal's page.
    #[must_use]
    pub fn follows_page(&self) -> bool {
        self.pair.is_some()
    }

    /// The theme as it is on a page of `ground`, or with the terminal's own colors while
    /// that is not known. One that does not follow the page stays as it is.
    #[must_use]
    pub fn on(&self, ground: Option<Ground>) -> Self {
        let Some(pair) = &self.pair else {
            return self.clone();
        };
        let shown = match ground {
            Some(Ground::Dark) => pair[0].clone(),
            Some(Ground::Paper) => pair[1].clone(),
            None => Self::from_table(&themes::ANSI),
        };
        Self {
            name: self.name.clone(),
            pair: self.pair.clone(),
            ..shown
        }
    }

    /// The built-in theme called `name`, if there is one.
    #[must_use]
    pub fn builtin(name: &str) -> Option<Self> {
        let table = match name {
            "auto" => {
                let light = Self::from_table(&themes::LIGHT);
                return Some(Self::following(Self::dark(), light));
            }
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

//! The roles that text is colored by.

use crate::AgentProgram;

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
    #[doc(hidden)]
    #[must_use]
    pub fn slot(self) -> Option<usize> {
        Role::TONED.iter().position(|toned| *toned == self)
    }
}

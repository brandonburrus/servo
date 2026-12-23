//! What a line is held against: entries, a mode, and the owner's answers.

use servo_agent_sdk::{
    CommandGlob, PathGlob, PermissionAccess, PermissionKind, PermissionMode, PermissionModeSource,
    PermissionPattern, PermissionVerdict, Result,
};

use crate::config::{CommandRule, GuardedFile, PermissionsConfig};

/// Something the owner allowed for this session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Allowed {
    Command(CommandGlob),
    File(PathGlob, PermissionAccess),
}

impl Allowed {
    /// Read what a log or an answer spells.
    pub(crate) fn read(pattern: &PermissionPattern) -> Result<Self> {
        match (pattern.kind, pattern.access) {
            (PermissionKind::Command, _) => CommandGlob::parse(&pattern.pattern).map(Self::Command),
            (PermissionKind::File, Some(access)) => {
                PathGlob::parse(&pattern.pattern).map(|glob| Self::File(glob, access))
            }
            _ => Err(servo_agent_sdk::Error::Invalid(
                "a remembered file says whether it was read or written".to_owned(),
            )),
        }
    }

    pub(crate) fn pattern(&self) -> PermissionPattern {
        match self {
            Self::Command(glob) => PermissionPattern::command(glob.as_str()),
            Self::File(glob, access) => PermissionPattern::file(glob.as_str(), *access),
        }
    }
}

/// Everything that decides a line, as it stands at one moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Policy {
    pub(crate) mode: PermissionMode,
    pub(crate) mode_source: PermissionModeSource,
    pub(crate) project_mode: Option<(PermissionMode, String)>,
    pub(crate) commands: Vec<CommandRule>,
    pub(crate) files: Vec<GuardedFile>,
    pub(crate) read_only_commands: bool,
    pub(crate) answers: Vec<Allowed>,
}

impl Default for Policy {
    fn default() -> Self {
        Self::of(&PermissionsConfig::default())
    }
}

impl Policy {
    /// The policy a config asks for, before the owner has answered anything.
    pub(crate) fn of(config: &PermissionsConfig) -> Self {
        Self {
            mode: config.mode,
            mode_source: config.mode_source.clone(),
            project_mode: config.project_mode.clone(),
            commands: config.commands.clone(),
            files: config.files.clone(),
            read_only_commands: config.read_only_commands,
            answers: Vec::new(),
        }
    }

    /// Whether anything could be refused or asked about. Until something can, a
    /// line is not read at all, so a session that sets no permissions runs as it
    /// would without the check.
    pub(crate) fn in_use(&self) -> bool {
        self.mode != PermissionMode::All
            || !self.files.is_empty()
            || self
                .commands
                .iter()
                .any(|rule| rule.verdict != PermissionVerdict::Allow)
    }

    /// Whether an entry could ask about or refuse something, which is when a
    /// line that cannot be read has to be asked about even in `all`.
    pub(crate) fn guards(&self) -> bool {
        self.commands
            .iter()
            .map(|rule| rule.verdict)
            .chain(self.files.iter().map(|file| file.rule.verdict))
            .any(|verdict| verdict != PermissionVerdict::Allow)
    }
}

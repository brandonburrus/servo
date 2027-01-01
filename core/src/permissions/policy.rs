//! What a line is held against: entries, a mode, and the owner's answers.

use servo_agent_plugin_sdk::{
    Allowance, AllowedBy, CommandGlob, FileRule, PathGlob, PermissionAccess, PermissionEntry,
    PermissionKind, PermissionMode, PermissionModeSource, PermissionPattern, PermissionVerdict,
    Result,
};

use super::inherit::Inherited;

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
            _ => Err(servo_agent_plugin_sdk::Error::Invalid(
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

/// Whether `glob` has no wildcard in its command and first argument.
fn spelled_out(glob: &CommandGlob) -> bool {
    let mut written = glob.as_str().split(' ');
    let mut next = || written.next().is_some_and(|word| !word.contains('*'));
    next() && next()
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

    /// The policy of a run another session's command started: that session's,
    /// with this run's own restrictions added.
    ///
    /// Its config can hold an `allow`, or a mode, that the calling session does
    /// not have, because the owner can be stricter there. Only what narrows is
    /// taken, and of the modes only a project's: the owner's own is already in
    /// what the calling session answers with.
    pub(crate) fn under(parent: &Inherited, config: &PermissionsConfig) -> Result<Self> {
        let own = Self::of(config);
        let mut policy = Self {
            mode: parent.mode,
            mode_source: PermissionModeSource::Parent,
            project_mode: own.project_mode,
            commands: Vec::new(),
            files: Vec::new(),
            read_only_commands: parent.read_only_commands && own.read_only_commands,
            answers: Vec::new(),
        };
        if let Some((mode, source)) = &policy.project_mode
            && *mode > policy.mode
        {
            policy.mode = *mode;
            policy.mode_source = PermissionModeSource::Config(source.clone());
        }
        for entry in &parent.entries {
            match Allowed::read(&entry.pattern)? {
                Allowed::Command(glob) => policy.commands.push(CommandRule {
                    glob,
                    verdict: entry.verdict,
                    source: entry.source.clone(),
                    from_project: entry.from_project,
                }),
                Allowed::File(pattern, access) => policy.files.push(GuardedFile {
                    rule: FileRule::new(pattern, access, entry.verdict),
                    source: entry.source.clone(),
                }),
            }
        }
        for answer in &parent.answers {
            policy.answers.push(Allowed::read(answer)?);
        }
        let narrows = |verdict| verdict != PermissionVerdict::Allow;
        for rule in own.commands {
            if narrows(rule.verdict) && !policy.commands.contains(&rule) {
                policy.commands.push(rule);
            }
        }
        for file in own.files {
            if narrows(file.rule.verdict) && !policy.files.contains(&file) {
                policy.files.push(file);
            }
        }
        Ok(policy)
    }

    /// Every entry, as it is reported.
    pub(crate) fn entries(&self) -> Vec<PermissionEntry> {
        let commands = self.commands.iter().map(|rule| {
            PermissionEntry::new(
                PermissionPattern::command(rule.glob.as_str()),
                rule.verdict,
                rule.source.clone(),
            )
        });
        let files = self.files.iter().map(|file| {
            PermissionEntry::new(
                PermissionPattern::file(file.rule.pattern.as_str(), file.rule.access),
                file.rule.verdict,
                file.source.clone(),
            )
        });
        commands.chain(files).collect()
    }

    /// The files a sandbox guards while a command runs.
    pub(crate) fn file_rules(&self) -> Vec<FileRule> {
        self.files
            .iter()
            .map(|file| file.rule.clone())
            .filter(|rule| rule.verdict != PermissionVerdict::Allow)
            .collect()
    }

    /// The file that sets the mode, when one does.
    pub(crate) fn mode_file(&self) -> Option<String> {
        match &self.mode_source {
            PermissionModeSource::Config(file) => Some(file.clone()),
            _ => None,
        }
    }

    /// `by` as what let a line run while this is the policy.
    pub(crate) fn allowance(&self, by: AllowedBy) -> Allowance {
        let allowance = Allowance::new(by, self.mode);
        match by {
            AllowedBy::Mode => allowance.with_source(self.mode_file()),
            _ => allowance,
        }
    }

    /// Whether the config could have anything refused or asked about. Until it can, a
    /// line is only read for the commands that Servo always refuses, and one that
    /// cannot be read runs.
    pub(crate) fn in_use(&self) -> bool {
        self.mode != PermissionMode::All
            || !self.files.is_empty()
            || self
                .commands
                .iter()
                .any(|rule| rule.verdict != PermissionVerdict::Allow)
    }

    /// Whether the work that `argv` begins may begin. It is asked about unless an entry,
    /// or an answer for the session, allows it and spells out its command and first
    /// argument.
    pub(crate) fn start(&self, argv: &[String]) -> PermissionVerdict {
        let words: Vec<Option<String>> = argv.iter().cloned().map(Some).collect();
        let says = |verdict| {
            self.commands
                .iter()
                .any(|rule| rule.verdict == verdict && rule.glob.covers(&words))
        };
        if says(PermissionVerdict::Deny) {
            return PermissionVerdict::Deny;
        }
        let answered = || {
            self.answers.iter().any(|answer| match answer {
                Allowed::Command(glob) => spelled_out(glob) && glob.covers(&words),
                Allowed::File(..) => false,
            })
        };
        if !says(PermissionVerdict::Ask) && self.allows_by_name(argv) || answered() {
            PermissionVerdict::Allow
        } else {
            PermissionVerdict::Ask
        }
    }

    /// Whether an `allow` entry covers `argv` and spells out its command and first
    /// argument, with no wildcard in either.
    ///
    /// An entry like `mcp-*` is written to stop questions. It does not also say that
    /// the owner looked at one tool and vouches for it. An answer given for the
    /// session does not count either: it was about a session that may write.
    pub(crate) fn allows_by_name(&self, argv: &[String]) -> bool {
        let words: Vec<Option<String>> = argv.iter().cloned().map(Some).collect();
        self.commands.iter().any(|rule| {
            rule.verdict == PermissionVerdict::Allow
                && spelled_out(&rule.glob)
                && rule.glob.covers(&words)
        })
    }

    /// Whether an entry asks about a file, which a command can then run into
    /// without failing.
    pub(crate) fn asks_about_files(&self) -> bool {
        self.files
            .iter()
            .any(|file| file.rule.verdict == PermissionVerdict::Ask)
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

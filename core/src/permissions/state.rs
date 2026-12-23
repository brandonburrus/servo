//! The policy a session and everything it started share, as the owner changes it.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use servo_agent_sdk::{
    CommittedPayload, Event, EventPayload, PermissionEntry, PermissionKind, PermissionMode,
    PermissionModeSource, PermissionPattern, PermissionReport, PermissionVerdict, Result,
};

use super::policy::{Allowed, Policy};
use crate::config::{CommandRule, PermissionsConfig};
use crate::events::Emitter;
use crate::plugins::RedactionBoundary;
use crate::session::Identity;

/// What a log says the owner chose for the session it belongs to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Remembered {
    mode: Option<PermissionMode>,
    answers: Vec<Allowed>,
}

impl Remembered {
    /// Fold a log.
    ///
    /// Answers copied into a fork belong to the session they were given in, so
    /// they are left out. The mode is kept: forking a `manual` session must not
    /// loosen it.
    pub(crate) fn from_events(events: &[Event]) -> Self {
        let copied_through = events
            .iter()
            .find_map(|event| match &event.payload {
                EventPayload::SessionCreated { forked_from, .. } => {
                    Some(forked_from.as_ref().map_or(0, |from| from.seq))
                }
                _ => None,
            })
            .unwrap_or_default();
        let mut remembered = Self::default();
        for event in events {
            let own = event.seq().is_some_and(|seq| seq > copied_through);
            match &event.payload {
                EventPayload::PermissionModeChanged { mode } => remembered.mode = Some(*mode),
                EventPayload::PermissionRemembered {
                    kind,
                    pattern,
                    access,
                } if own => {
                    let pattern = match (kind, access) {
                        (PermissionKind::File, Some(access)) => {
                            PermissionPattern::file(pattern.clone(), *access)
                        }
                        _ => PermissionPattern::command(pattern.clone()),
                    };
                    // One that cannot be read allows nothing.
                    if let Ok(allowed) = Allowed::read(&pattern)
                        && !remembered.answers.contains(&allowed)
                    {
                        remembered.answers.push(allowed);
                    }
                }
                EventPayload::PermissionForgotten { pattern, .. } if own => match pattern {
                    None => remembered.answers.clear(),
                    Some(pattern) => remembered
                        .answers
                        .retain(|answer| answer.pattern().pattern != *pattern),
                },
                _ => {}
            }
        }
        remembered
    }

    pub(crate) fn mode(&self) -> Option<PermissionMode> {
        self.mode
    }
}

/// Where the owner's choices are recorded: the log of the session a surface has
/// open, whichever of its agents asked.
#[derive(Clone)]
struct Journal {
    emitter: Emitter,
    identity: Identity,
    redaction: RedactionBoundary,
}

struct State {
    /// What config asks for. A reload replaces it.
    configured: Policy,
    /// Entries the owner added with "always", in force until the next reload
    /// reads them back from the file they were written to.
    added: Vec<CommandRule>,
    chosen: Option<PermissionMode>,
    /// The mode was chosen before the session had a log to record it in.
    unrecorded: bool,
    answers: Vec<Allowed>,
    journal: Option<Journal>,
    /// All of the above as one, rebuilt when any of it changes.
    policy: Arc<Policy>,
}

/// What decides the commands of a session and of every session it started.
///
/// They hold the same one, so a mode the owner picks and an answer they give
/// apply to an agent that is already running from its next command.
pub struct Permissions {
    state: Mutex<State>,
    /// Whether a question nobody can answer ends the run.
    ends_run: AtomicBool,
}

impl fmt::Debug for Permissions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Permissions")
            .field("policy", &self.policy())
            .finish()
    }
}

impl Default for Permissions {
    fn default() -> Self {
        Self::new(&PermissionsConfig::default())
    }
}

impl Permissions {
    /// What `config` asks for, before the owner has chosen anything.
    #[must_use]
    pub fn new(config: &PermissionsConfig) -> Self {
        let configured = Policy::of(config);
        Self {
            state: Mutex::new(State {
                policy: Arc::new(configured.clone()),
                configured,
                added: Vec::new(),
                chosen: None,
                unrecorded: false,
                answers: Vec::new(),
                journal: None,
            }),
            ends_run: AtomicBool::new(false),
        }
    }

    /// End the run at the first question nobody can answer, in place of refusing
    /// the command and going on.
    pub fn end_run_on_ask(&self) {
        self.ends_run.store(true, Ordering::Relaxed);
    }

    pub(crate) fn ends_run(&self) -> bool {
        self.ends_run.load(Ordering::Relaxed)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The policy as it stands.
    pub(crate) fn policy(&self) -> Arc<Policy> {
        Arc::clone(&self.state().policy)
    }

    /// Record the owner's choices in this session's log from now on.
    pub(crate) fn record_in(
        &self,
        emitter: Emitter,
        identity: Identity,
        redaction: RedactionBoundary,
    ) {
        self.state().journal = Some(Journal {
            emitter,
            identity,
            redaction,
        });
    }

    /// Take up what the session's log says the owner chose.
    pub(crate) fn restore(&self, remembered: Remembered) {
        let mut state = self.state();
        state.chosen = remembered.mode;
        state.answers = remembered.answers;
        state.rebuild();
    }

    /// Take what a reloaded config asks for.
    pub fn configure(&self, config: &PermissionsConfig) {
        let mut state = self.state();
        state.configured = Policy::of(config);
        state.added.clear();
        state.rebuild();
    }

    /// Choose the mode for this session, and record it.
    pub fn choose(&self, mode: PermissionMode) -> Result<()> {
        let mut state = self.state();
        if state.chosen == Some(mode) {
            return Ok(());
        }
        state.chosen = Some(mode);
        state.unrecorded = true;
        state.rebuild();
        state.record_mode()
    }

    /// Record a mode that was chosen before the session had a log.
    pub(crate) fn settle(&self) {
        // The caller stops on a log that cannot be written, whoever found out.
        let _ = self.state().record_mode();
    }

    /// Keep `patterns` for the rest of the session, and record them.
    pub(crate) fn remember(&self, patterns: &[PermissionPattern]) -> Result<()> {
        let mut state = self.state();
        for pattern in patterns {
            let allowed = Allowed::read(pattern)?;
            if state.answers.contains(&allowed) {
                continue;
            }
            state.answers.push(allowed);
            state.commit(CommittedPayload::PermissionRemembered {
                kind: pattern.kind,
                pattern: state.redacted(&pattern.pattern),
                access: pattern.access,
            })?;
        }
        state.rebuild();
        Ok(())
    }

    /// Allow what the owner has just written to config, without a reload.
    pub(crate) fn add_entries(&self, patterns: &[PermissionPattern]) -> Result<()> {
        let mut state = self.state();
        for pattern in patterns {
            let Allowed::Command(glob) = Allowed::read(pattern)? else {
                continue;
            };
            state.added.push(CommandRule {
                glob,
                verdict: PermissionVerdict::Allow,
                source: None,
            });
        }
        state.rebuild();
        Ok(())
    }

    /// Take back the answers spelled `pattern`, or all of them. Says how many
    /// there were.
    pub(crate) fn forget(&self, pattern: Option<&str>) -> Result<usize> {
        let mut state = self.state();
        let before = state.answers.len();
        let gone: Vec<PermissionPattern> = match pattern {
            None => std::mem::take(&mut state.answers)
                .iter()
                .map(Allowed::pattern)
                .collect(),
            Some(pattern) => {
                let wanted = pattern.split_whitespace().collect::<Vec<_>>().join(" ");
                let (gone, kept) = std::mem::take(&mut state.answers)
                    .into_iter()
                    .partition::<Vec<_>, _>(|answer| {
                        let spelled = answer.pattern().pattern;
                        spelled == wanted || spelled == pattern
                    });
                state.answers = kept;
                gone.iter().map(Allowed::pattern).collect()
            }
        };
        if gone.is_empty() {
            return Ok(0);
        }
        state.rebuild();
        if pattern.is_none() {
            state.commit(CommittedPayload::PermissionForgotten {
                kind: None,
                pattern: None,
                access: None,
            })?;
        } else {
            for pattern in &gone {
                state.commit(CommittedPayload::PermissionForgotten {
                    kind: Some(pattern.kind),
                    pattern: Some(state.redacted(&pattern.pattern)),
                    access: pattern.access,
                })?;
            }
        }
        Ok(before - state.answers.len())
    }

    /// What the owner is shown. `files_enforced` says whether a sandbox holds the
    /// file rules while a command runs.
    pub(crate) fn report(&self, files_enforced: bool) -> PermissionReport {
        let policy = self.policy();
        let mut report = PermissionReport::default();
        report.mode = policy.mode;
        report.mode_source = policy.mode_source.clone();
        report.project_mode = policy
            .project_mode
            .clone()
            .filter(|(mode, _)| *mode != policy.mode);
        report.entries = policy
            .commands
            .iter()
            .map(|rule| {
                PermissionEntry::new(
                    PermissionPattern::command(rule.glob.as_str()),
                    rule.verdict,
                    rule.source.clone(),
                )
            })
            .chain(policy.files.iter().map(|file| {
                PermissionEntry::new(
                    PermissionPattern::file(file.rule.pattern.as_str(), file.rule.access),
                    file.rule.verdict,
                    file.source.clone(),
                )
            }))
            .collect();
        report.answers = policy.answers.iter().map(Allowed::pattern).collect();
        report.files_enforced = files_enforced;
        report
    }
}

impl State {
    fn rebuild(&mut self) {
        let mut policy = self.configured.clone();
        if let Some(mode) = self.chosen {
            policy.mode = mode;
            policy.mode_source = PermissionModeSource::Session;
        }
        policy.commands.extend(self.added.iter().cloned());
        policy.answers.clone_from(&self.answers);
        self.policy = Arc::new(policy);
    }

    fn redacted(&self, text: &str) -> String {
        self.journal.as_ref().map_or_else(
            || text.to_owned(),
            |journal| journal.redaction.redact_text(text),
        )
    }

    fn record_mode(&mut self) -> Result<()> {
        let Some(mode) = self.chosen.filter(|_| self.unrecorded) else {
            return Ok(());
        };
        // A record must not land ahead of the one that names the session, so a
        // mode chosen before the first message waits for it.
        if !self
            .journal
            .as_ref()
            .is_some_and(|journal| journal.identity.written())
        {
            return Ok(());
        }
        self.unrecorded = false;
        self.commit(CommittedPayload::PermissionModeChanged { mode })
    }

    fn commit(&self, payload: CommittedPayload) -> Result<()> {
        let Some(journal) = &self.journal else {
            return Ok(());
        };
        journal.emitter.commit(payload);
        match journal.emitter.failure() {
            Some(error) => Err(servo_agent_sdk::Error::Other(format!(
                "the session log could not be written: {error}"
            ))),
            None => Ok(()),
        }
    }
}

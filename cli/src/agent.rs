//! Agents: what the session of one is opened with.
//!
//! An agent is a child session like the one a plugin's `spawn` builds, with three
//! differences. It is watched while it works, so its events are kept for whoever
//! looks. It can be opened again after it ended, held to what was recorded when it
//! was started rather than to what this workspace's config would now give it. And it
//! runs under the sandbox settings of the run, so a config in the directory it works
//! in cannot give it more than the session that started it has.

mod worktree;

pub(crate) use worktree::{Ground, deleting, release};

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use servo_agent_core::{
    AgentOpen, AgentSetup, ChildHost, ChildRequest, DiscardEvents, Emitter, FANOUT_CAPACITY,
    Fanout, HostBlock, LOGGING_WARNING_CODE, LockedDir, OpenSession, OpenedAgent, PluginSet,
    ProjectConfigPolicy, ResumeFindings, SandboxConfig, SessionStore, StoreError, StoredLog,
    TELEMETRY_WARNING_CODE,
};
use servo_agent_plugin_skills::{PLUGIN_ID as SKILLS, preload};
use servo_agent_sdk::{
    AgentWorktree, ChildSpawnSpec, ChildSpec, Command, CommandEffect, CommandFilter, CommandIo,
    CommandSpec, Error, Event, EventPayload, Invocation, PromptLayout, RegisteredCommand,
    Result as PluginResult, SessionId, Warning,
};
use tokio::io::AsyncWriteExt as _;

use crate::app;
use crate::args::Fail;
use crate::blocking::block_on;
use crate::child::{Below, ChildSessions, commit_startup_warnings, new_session};
use crate::plan::{Role, Scope, SessionPlan};
use crate::sessions;
use crate::worktree::UNCOPIED;

/// The sandbox settings of the run, kept current by whatever reloads its config.
pub(crate) type RunSandbox = Arc<Mutex<SandboxConfig>>;

/// Where the skills an agent starts with go: before its instructions, which speak of
/// them as what is above.
const SKILLS_ORDER: i32 = 1;

/// Where an agent's own instructions go: before everything a plugin adds.
const INSTRUCTIONS_ORDER: i32 = 2;

/// Where an agent is told what it is: after everything a plugin adds, right before
/// the closing line.
const ABOUT_ORDER: i32 = 1_000;

/// Where a step is told how to hand back its results: after what it shares with the
/// steps beside it, so that they share the provider's cache of the prompt up to there.
const CLOSING_ORDER: i32 = 1_001;

/// What an agent's prompt has that no other session's does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct AgentPrompt {
    /// What the skills say that its definition has it start with.
    pub(crate) skills: Option<String>,
    /// What its definition says about the job.
    pub(crate) instructions: Option<String>,
    /// What being an agent means for it.
    pub(crate) about: Option<String>,
    /// How it hands back what it found, for a step of a workflow that has to.
    pub(crate) closing: Option<String>,
    /// The whole prompt and what it is made of, for one that keeps its parent's byte for
    /// byte.
    pub(crate) verbatim: Option<(String, Option<PromptLayout>)>,
}

impl AgentPrompt {
    /// The blocks it adds to the prompt of the session.
    pub(crate) fn blocks(&self) -> Vec<HostBlock> {
        [
            ("agent.skills", SKILLS_ORDER, &self.skills),
            ("agent.instructions", INSTRUCTIONS_ORDER, &self.instructions),
            ("agent.about", ABOUT_ORDER, &self.about),
            ("agent.closing", CLOSING_ORDER, &self.closing),
        ]
        .into_iter()
        .filter_map(|(id, order, text)| {
            text.clone().map(|text| HostBlock {
                id: id.to_owned(),
                order,
                text,
            })
        })
        .collect()
    }
}

/// The skills `names` as a block of the prompt of a session with `plugins`, and why each
/// of the others is not in it.
async fn preloaded(plugins: &PluginSet, names: &[String]) -> (Option<String>, Vec<String>) {
    let command = plugins
        .commands()
        .iter()
        .find(|registered| registered.plugin() == SKILLS)
        .map(RegisteredCommand::command);
    let mut loaded = Vec::new();
    let mut missing = Vec::new();
    for name in names {
        let skill = match &command {
            Some(command) => preload(command.as_ref(), name).await,
            None => Err(format!("no skill named {name}")),
        };
        match skill {
            Ok(text) => loaded.push(text),
            Err(problem) => missing.push(problem),
        }
    }
    let block = (!loaded.is_empty()).then(|| {
        format!(
            "These skills are loaded already, so do not load them again.\n\n{}",
            loaded.join("\n\n")
        )
    });
    (block, missing)
}

/// A definition as a whole run is held to it, which starts no agent.
#[derive(Clone, Debug, Default)]
pub(crate) struct RunAs {
    pub(crate) commands: CommandFilter,
    pub(crate) prompt: AgentPrompt,
    /// Why skills it names were not loaded.
    pub(crate) missing: Vec<String>,
}

impl RunAs {
    /// What `spec` makes of a run that `prepared` describes.
    pub(crate) fn of(spec: &ChildSpec, prepared: &app::Prepared) -> Result<Self, Fail> {
        let about = if spec.read_only {
            let unenforced = check_read_only(prepared, spec.allow_unenforced_read_only)?;
            Some(read_only_note(unenforced).to_owned())
        } else {
            None
        };
        let (skills, missing) = block_on(preloaded(&prepared.plugins, &spec.skills));
        Ok(Self {
            commands: spec.commands.clone(),
            prompt: AgentPrompt {
                skills,
                instructions: spec.instructions.clone(),
                about,
                closing: None,
                verbatim: None,
            },
            missing,
        })
    }
}

/// What an agent that goes on is told when its worktree is not the one it left.
pub(crate) const WORKTREE_MADE_AGAIN: &str = "Your worktree was removed after you ended and has \
     been made again from your branch. Files that git ignores are gone from it.";

/// Where an agent works, and how it is told so.
struct Workplace {
    dir: PathBuf,
    about: String,
}

/// What an agent is told about itself. `forked` says it is reading this under its
/// parent's conversation instead of in a prompt of its own. `hands_back` says that it ends
/// with a command and not with what it says.
fn about(spec: &ChildSpawnSpec, dir: &Path, forked: bool, hands_back: bool) -> String {
    let mut lines = vec![if spec.step.is_some() {
        "You are an agent. Your task is one step of a workflow.".to_owned()
    } else if forked {
        "You are now an agent: a copy of this conversation that was started to do the task \
         above. The session you were copied from goes on without you."
            .to_owned()
    } else {
        "You are an agent. Another session started you to do one task.".to_owned()
    }];
    lines.push(
        if hands_back {
            "Nobody can answer a question while you work. Jobs and agents you leave running are \
             stopped when you end."
        } else if spec.step.is_some() {
            "Your last message is your answer, and the only one of your messages that later \
             steps get. Nobody can answer a question while you work. Jobs and agents you leave \
             running are stopped when you end."
        } else {
            "Your last message is your answer, and the only one of your messages that session \
             reads. Nobody can answer a question while you work: if you need a decision, end \
             with the question, and the reply comes as your next message. Jobs and agents you \
             leave running are stopped when you end."
        }
        .to_owned(),
    );
    if let Some(worktree) = &spec.worktree {
        lines.push(worktree_note(worktree, dir, spec.read_only));
    } else if forked {
        lines.push(format!("You work in {}.", dir.display()));
    }
    if spec.read_only {
        lines.push(read_only_note(spec.unenforced).to_owned());
    }
    lines.join("\n")
}

/// What an agent is told of the worktree that it works in.
pub(crate) fn worktree_note(worktree: &AgentWorktree, dir: &Path, read_only: bool) -> String {
    let copied = worktree.base.as_ref().map_or_else(String::new, |_| {
        format!(
            " That branch starts with a commit of the changes that were not committed in {}. \
             They are not your work, and a push or a pull request from your branch would include \
             them.",
            worktree.source
        )
    });
    let (dir, branch) = (dir.display(), &worktree.branch);
    if !worktree.shared {
        return format!(
            "You work in a git worktree of your own at {dir}, on branch {branch}.{copied} Commit \
             your work there before you end. That session takes it from the branch, and nobody \
             commits it for you."
        );
    }
    let commits = match read_only {
        true => "",
        false => {
            " Commit your work there before you end, because nobody commits it for you. The steps \
             after you find the files as you leave them."
        }
    };
    format!(
        "You work in a git worktree of this run at {dir}, on branch {branch}.{copied} Other steps \
         can work in it before and after you.{commits}"
    )
}

/// What a session that may not write to its project is told. One that nothing keeps
/// from it is only asked not to.
pub(crate) fn read_only_note(unenforced: bool) -> &'static str {
    if unenforced {
        "Do not change any file of the project."
    } else {
        "You have no write access to the project. Your temporary directory is writable."
    }
}

/// Whether a read-only session of `prepared` is only told not to write, because its
/// sandbox cannot keep it from that. Refused unless the owner allows it.
fn check_read_only(prepared: &app::Prepared, allow_unenforced: bool) -> Result<bool, Fail> {
    if prepared.enforces_read_only() {
        return Ok(false);
    }
    if allow_unenforced {
        return Ok(true);
    }
    Err(Fail::new(
        format!(
            "sandbox.mode is {}, which cannot keep an agent from writing to the project",
            prepared.config.sandbox.mode
        ),
        "the user can set sandbox.mode to one that can, or agents.allow_unenforced_read_only in \
         their own config to only tell the agent not to; both protect them, so ask before you \
         change either",
    ))
}

/// A command a copied prompt still lists and this session may not use.
pub(crate) struct Withheld {
    spec: CommandSpec,
    why: &'static str,
}

impl Withheld {
    /// `registered`, answering every call with why it is refused.
    pub(crate) fn replace(registered: &RegisteredCommand, why: &'static str) -> RegisteredCommand {
        let spec = registered.spec().clone();
        RegisteredCommand::from_command(
            registered.plugin(),
            registered.priority(),
            spec.clone(),
            Arc::new(Self { spec, why }),
        )
    }
}

#[async_trait]
impl Command for Withheld {
    fn spec(&self) -> CommandSpec {
        self.spec.clone()
    }

    fn honors_read_only(&self) -> bool {
        true
    }

    /// It only says why it does nothing, which needs no permission.
    async fn effect(&self, _argv: &[String]) -> CommandEffect {
        CommandEffect::Session
    }

    async fn invoke(&self, _invocation: Invocation, mut io: CommandIo) -> PluginResult<i32> {
        let line = format!("{}: {}\n", self.spec.name, self.why);
        io.stderr()
            .write_all(line.as_bytes())
            .await
            .map_err(|error| Error::Other(error.to_string()))?;
        Ok(2)
    }
}

impl ChildSessions {
    /// What `sandbox` is for every session of this run.
    fn run_sandbox(&self) -> SandboxConfig {
        self.sandbox
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The config, model and plugins of an agent in `dir`, under the run's sandbox.
    fn prepare_in(&self, request: &ChildRequest<'_>, dir: &Path) -> Result<app::Prepared, Fail> {
        // The files a worktree lacks can cost it the trust its source has. It then goes
        // on without what trust allows, where a person's own run would stop to say so.
        let policy = match self.policy {
            ProjectConfigPolicy::RequireTrust
                if request.spec.worktree || request.spec.shared_worktree.is_some() =>
            {
                ProjectConfigPolicy::SkipUntrusted
            }
            policy => policy,
        };
        let mut prepared = self.prepare_child(request, dir, policy)?;
        prepared.config.sandbox = self.run_sandbox();
        Ok(prepared)
    }

    /// Refuse what can be refused about an agent before it is queued.
    pub(crate) async fn check_agent(&self, request: &ChildRequest<'_>) -> Result<AgentSetup, Fail> {
        let spec = request.spec;
        let dir = self.folder(request);
        if !dir.is_dir() {
            return Err(Fail::new(
                format!("the directory {} does not exist", dir.display()),
                "start the agent somewhere that does",
            ));
        }
        if spec.fork && (spec.model.is_some() || spec.effort.is_some() || spec.definition.is_some())
        {
            return Err(Fail::new(
                "a copy of this conversation keeps its model, effort and instructions",
                "drop --fork, or drop --agent, --model and --effort",
            ));
        }
        if spec.worktree && spec.read_only {
            return Err(Fail::new(
                "an agent with a worktree of its own writes to it, so it cannot be read-only",
                "drop --worktree or --read-only",
            ));
        }
        if spec.program.is_some() {
            return self
                .with_worktree(request, &dir, AgentSetup::default())
                .await;
        }
        let prepared = self.prepare_in(request, &dir)?;
        if let Some(effort) = &spec.effort {
            let reasoning = prepared.config.reasoning_profile(&prepared.config.model);
            crate::assemble::validate_reasoning(&prepared, &reasoning, effort)?;
        }
        let mut setup = AgentSetup::default();
        let (_, missing) = preloaded(&prepared.plugins, &spec.skills).await;
        setup.notes.extend(
            missing
                .into_iter()
                .map(|problem| format!("{problem}, so the agent works without it")),
        );
        if spec.read_only {
            setup.unenforced = check_read_only(&prepared, spec.allow_unenforced_read_only)?;
        }
        setup.worktree.clone_from(&spec.shared_worktree);
        // Last, because it leaves something behind.
        self.with_worktree(request, &dir, setup).await
    }

    /// `setup` with the worktree that `request` wants for an agent started from `dir`.
    async fn with_worktree(
        &self,
        request: &ChildRequest<'_>,
        dir: &Path,
        mut setup: AgentSetup,
    ) -> Result<AgentSetup, Fail> {
        let spec = request.spec;
        if spec.worktree {
            let label = spec
                .label
                .as_ref()
                .or(spec.definition.as_ref().map(|definition| &definition.name))
                .map(|label| request.parent_redaction.redact_text(label));
            let (worktree, notes) = self
                .start_worktree(dir, request.parent_cwd, label, &request.parent)
                .await?;
            setup.worktree = worktree;
            setup.notes.extend(notes);
        }
        Ok(setup)
    }

    /// The session an agent goes on with: the one it had, a copy of its parent's, or
    /// a new one.
    async fn agent_session(
        &self,
        open: &AgentOpen<'_>,
        prepared: &app::Prepared,
        cwd: &str,
        copy: &OnceLock<SessionId>,
    ) -> Result<Stored, Fail> {
        let request = &open.child;
        let store = self.store.clone();
        let copied = match open.session {
            Some(session) => session.clone(),
            None if open.recorded.fork => {
                let (parent, depth) = (request.parent.clone(), request.depth);
                let made =
                    blocking(move || store.fork_below(&parent, depth).map_err(sessions::fail));
                let made = made.await?.id;
                copy.get_or_init(|| made.clone());
                made
            }
            None => {
                let new = new_session(prepared, cwd.to_owned());
                let made = store
                    .create_child(&request.parent, request.depth, new)
                    .map_err(sessions::fail)?;
                return Ok(Stored {
                    open: Arc::new(made),
                    log: StoredLog::default(),
                    findings: None,
                    rewrite: false,
                    recovery: Vec::new(),
                });
            }
        };
        let store = self.store.clone();
        blocking(move || {
            // The commands it left running are settled before anything it said is
            // read, as they are for a session a person resumes.
            let locked = lock(&store, &copied)?;
            let (left, recovery) = crate::run::reconcile(&locked);
            let mut open = locked
                .into_session()
                .and_then(OpenSession::scan)
                .map_err(sessions::fail)?;
            let log = open.take_log();
            Ok(Stored {
                open: Arc::new(open),
                log,
                findings: Some(ResumeFindings {
                    left_behind: left.left_behind,
                    unsettled: left.unsettled,
                    descendants: Vec::new(),
                    background: left.background,
                }),
                rewrite: left.rewrite,
                recovery,
            })
        })
        .await
    }

    /// The folder an agent that was started works in, and whether its worktree was made for
    /// that now, with what could not be copied into it.
    pub(crate) async fn agent_folder(
        &self,
        request: &ChildRequest<'_>,
        recorded: &ChildSpawnSpec,
    ) -> Result<(PathBuf, bool, Vec<String>), Fail> {
        let mut uncopied = Vec::new();
        let (dir, made) = match &recorded.worktree {
            Some(worktree) => {
                let opened = self.open_worktree(worktree).await?;
                uncopied = opened.problems;
                let parent = self.folder(request);
                let source = Path::new(&worktree.source);
                let dir = worktree::same_folder(&parent, source, &opened.path)?;
                (dir, opened.made)
            }
            None => (self.folder(request), false),
        };
        if !dir.is_dir() {
            return Err(Fail::new(
                format!("the directory {} is gone", dir.display()),
                "start a new agent in a directory that exists",
            ));
        }
        Ok((dir, made, uncopied))
    }

    pub(crate) async fn open_agent_inner(
        self: Arc<Self>,
        open: AgentOpen<'_>,
    ) -> Result<OpenedAgent, Fail> {
        let copy = OnceLock::new();
        let opened = Arc::clone(&self).open_or_copy(open, &copy).await;
        if opened.is_err()
            && let Some(copy) = copy.into_inner()
        {
            // Nobody has its id, so nobody could ever open it.
            let store = self.store.clone();
            let _ = blocking(move || {
                let locked = lock(&store, &copy)?;
                store.remove(locked).map_err(sessions::fail)
            })
            .await;
        }
        opened
    }

    /// Open the session of an agent, and say in `copy` which one was made for it from what its
    /// parent said.
    async fn open_or_copy(
        self: Arc<Self>,
        open: AgentOpen<'_>,
        copy: &OnceLock<SessionId>,
    ) -> Result<OpenedAgent, Fail> {
        let request = &open.child;
        let recorded = open.recorded;
        let (dir, made, uncopied) = self.agent_folder(request, recorded).await?;
        let closing = request
            .place
            .assignment
            .as_ref()
            .and_then(|assignment| assignment.closing());
        let place = Workplace {
            about: about(recorded, &dir, recorded.fork, closing.is_some()),
            dir,
        };
        let cwd = place
            .dir
            .to_str()
            .ok_or_else(|| {
                Fail::new(
                    format!(
                        "the directory for an agent is not UTF-8: {}",
                        place.dir.display()
                    ),
                    "start it in a directory whose path is valid UTF-8",
                )
            })?
            .to_owned();
        let prepared = self.prepare_in(request, &place.dir)?;
        let Stored {
            open: stored,
            log,
            findings,
            rewrite,
            recovery,
        } = self.agent_session(&open, &prepared, &cwd, copy).await?;
        let id = stored.meta().id;
        prepared.redaction.inherit_from(request.parent_redaction);

        let fanout = Fanout::new(
            stored.append_only(),
            Arc::new(DiscardEvents),
            FANOUT_CAPACITY,
            Vec::new(),
        );
        fanout.set_log(stored.dir().join(servo_agent_core::EVENTS_FILE));
        let emitter = Emitter::new(fanout.clone());
        let mut warnings = self.attach(&prepared, &emitter, &id);
        let uncopied = uncopied.iter();
        let uncopied = uncopied.map(|problem| Warning::new(problem, UNCOPIED));
        warnings.extend(uncopied.map(|warning| ("session", warning)));
        warnings.extend(recovery.into_iter().map(|warning| ("session", warning)));

        let prompt = if recorded.fork {
            AgentPrompt {
                verbatim: Some(sent_prompt(&stored, &log.events)?),
                ..AgentPrompt::default()
            }
        } else {
            AgentPrompt {
                skills: preloaded(&prepared.plugins, &request.spec.skills).await.0,
                instructions: request.spec.instructions.clone(),
                about: Some(place.about.clone()),
                closing: closing.clone(),
                verbatim: None,
            }
        };
        let scope = match (&recorded.granted, recorded.fork) {
            // What it was given when it was started, less what its parent has lost.
            (Some(granted), _) => Scope::Names(
                granted
                    .iter()
                    .filter(|name| request.parent_commands.contains(name))
                    .cloned()
                    .collect(),
            ),
            (None, true) => Scope::Names(request.parent_commands.to_vec()),
            (None, false) => Scope::Spawned {
                filter: recorded.commands.clone(),
                parent: request.parent_commands.to_vec(),
            },
        };
        let host: Arc<dyn ChildHost> = self.clone();
        let plan = SessionPlan::build(self.plan_input(
            request,
            &prepared,
            Below {
                open: Arc::clone(&stored),
                workspace: cwd,
                role: Role::Child {
                    base: request.spec.system_prompt.clone(),
                    scope,
                    no_tools: request.spec.no_tools,
                    agent: Some(prompt),
                },
                effort: request.spec.effort.clone(),
                emitter: emitter.clone(),
                host,
            },
        ))?;
        let redaction = plan.redaction.clone();
        warnings.extend(
            plan.warnings
                .iter()
                .map(|warning| ("session", warning.clone())),
        );
        // A copy of the conversation is under its parent's prompt, which says nothing
        // about being an agent. One that is only being continued has read it already.
        let mut notes = if recorded.fork && open.session.is_none() {
            vec![place.about]
        } else {
            Vec::new()
        };
        if made && open.session.is_some() {
            notes.push(WORKTREE_MADE_AGAIN.to_owned());
        }
        let session = match findings {
            Some(findings) => {
                let session = plan.resume(&log, findings);
                // Only now does its log say what became of what it left running.
                if rewrite && session.log_failure().is_none() {
                    stored.forget_reaped();
                }
                fanout.restore_history_of(log.events, session.entries());
                session
            }
            None => plan.start(),
        };
        commit_startup_warnings(&emitter, &redaction, warnings);
        Ok(OpenedAgent {
            session,
            fanout,
            notes,
        })
    }

    /// Whether the agent in `session` can be opened again now.
    pub(crate) async fn check_continue(
        &self,
        session: &SessionId,
        spec: &ChildSpawnSpec,
    ) -> Result<(), Fail> {
        let needed = match &spec.worktree {
            // The worktree itself is made again from its branch.
            Some(worktree) => Some(&worktree.source),
            None => spec.cwd.as_ref(),
        };
        if let Some(dir) = needed
            && !Path::new(dir).is_dir()
        {
            return Err(Fail::new(
                format!("the directory {dir} is gone"),
                "start a new agent in a directory that exists",
            ));
        }
        let (store, session) = (self.store.clone(), session.clone());
        // Taken and let go of: what is asked is whether another process has it.
        blocking(move || lock(&store, &session).map(drop)).await
    }

    /// Report through the process's telemetry and local log, and say what of it did
    /// not work.
    pub(crate) fn attach(
        &self,
        prepared: &app::Prepared,
        emitter: &Emitter,
        id: &SessionId,
    ) -> Vec<(&'static str, Warning)> {
        let mut warnings: Vec<(&'static str, Warning)> = prepared
            .plugins
            .warnings()
            .iter()
            .map(|warning| ("plugin", warning.clone()))
            .collect();
        let sensitive = prepared.sensitive_values();
        let (telemetry, telemetry_warning) = self.telemetry.resolve_with_boundary(
            &prepared.config.telemetry,
            &sensitive,
            Some(&prepared.redaction),
        );
        if let Some(warning) = telemetry_warning {
            warnings.push((TELEMETRY_WARNING_CODE, warning));
        }
        let (local_log, logging_warning) = self.logging.resolve_with_boundary(
            prepared.home.as_deref(),
            &prepared.config.logging,
            &sensitive,
            Some(&prepared.redaction),
        );
        if let Some(warning) = logging_warning {
            warnings.push((LOGGING_WARNING_CODE, warning));
        }
        if let Some(telemetry) = &telemetry {
            emitter.attach_telemetry_with_warning(telemetry, id, false);
        }
        if let Some(local_log) = &local_log {
            emitter.attach_logging_with_warning(local_log, id, false);
        }
        warnings
    }
}

/// A session of an agent, read and locked.
struct Stored {
    open: Arc<OpenSession>,
    /// What it had said, moved out of `open`, which would hold it as long as the agent runs.
    log: StoredLog,
    /// What was found of it, when it had said something before.
    findings: Option<ResumeFindings>,
    /// Whether the file that remembers what it left running goes once the log says it.
    rewrite: bool,
    /// What could not be done about what it left running.
    recovery: Vec<Warning>,
}

/// How long a session that this process just closed may take to let go of its log: the
/// tasks that served it are dropped by the runtime, not by the close.
const LET_GO: Duration = Duration::from_secs(2);

/// Lock a session, waiting only for this process to let go of it. A lock that names no
/// holder is one being let go of: the pid is cleared before the release.
pub(crate) fn lock(store: &SessionStore, session: &SessionId) -> Result<LockedDir, Fail> {
    let give_up = Instant::now() + LET_GO;
    loop {
        match store.lock_only(session) {
            Err(StoreError::SessionLocked { pid, .. })
                if pid.is_none_or(|pid| pid == std::process::id()) && Instant::now() < give_up =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            locked => return locked.map_err(sessions::fail),
        }
    }
}

/// The system prompt the last run of `open`'s session sent, and what it is made of where
/// the log says.
fn sent_prompt(
    open: &OpenSession,
    events: &[Event],
) -> Result<(String, Option<PromptLayout>), Fail> {
    let mut sent = None;
    let mut known = None;
    for event in events {
        let (blob, layout) = match &event.payload {
            EventPayload::SessionCreated {
                system_prompt_blob,
                system_prompt_layout,
                ..
            }
            | EventPayload::SessionResumed {
                system_prompt_blob,
                system_prompt_layout,
                ..
            }
            | EventPayload::SessionReloaded {
                system_prompt_blob,
                system_prompt_layout,
                ..
            } => (system_prompt_blob, system_prompt_layout.as_ref()),
            EventPayload::PromptRenewed {
                system_prompt_blob,
                system_prompt_layout,
                ..
            } => (system_prompt_blob, Some(system_prompt_layout)),
            _ => continue,
        };
        // One that says nothing goes on with the prompt before it, or has another.
        known = layout
            .map(|layout| (blob, layout))
            .or(known.filter(|(of, _)| *of == blob));
        sent = Some(blob);
    }
    let blob = sent.ok_or_else(|| {
        Fail::new(
            "the conversation to copy records no system prompt",
            "start the agent without --fork",
        )
    })?;
    let bytes = open.read_blob(blob).map_err(sessions::fail)?;
    let text = String::from_utf8(bytes).map_err(|_| {
        Fail::new(
            "the system prompt of the conversation to copy is not UTF-8",
            "start the agent without --fork",
        )
    })?;
    Ok((text, known.map(|(_, layout)| layout.clone())))
}

/// Run work that waits on files or processes off the threads that drive sessions.
pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Fail> + Send + 'static,
) -> Result<T, Fail> {
    tokio::task::spawn_blocking(work).await.map_err(|error| {
        Fail::new(
            format!("the agent could not be opened: {error}"),
            "this is a servo bug; the agent was not started",
        )
    })?
}

#[cfg(test)]
mod tests;

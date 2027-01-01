//! One derivation of a session's wiring, shared by startup, reload and children.
//!
//! The prompt, the commands a session hosts, the redaction boundary, the shell and
//! the settings stamped into `session.created` all describe one session. Building
//! them in one place keeps a child, a resumed child and a reload from disagreeing
//! about what any of those mean.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Map, Value};

use servo_agent_core::{
    BlobStore, ChangeSources, ChildHost, Children, CurrentSession, Dispatcher, Emitter, Hold,
    HookFaults, Hosting, Identity, ModelSelector, OpenSession, Permissions, Place,
    ProjectConfigPolicy, Prompt, ReasoningSelector, RedactionBoundary, RetryPolicy, Session,
    SessionSettings, SharedContext, Shell, SpendingSources, StoredLog,
};
use servo_agent_plugin_sdk::{
    ApprovalPolicy, ApprovalReport, Audience, AutomationRun, ChangeSource, CommandFilter,
    ContextPolicy, Error, Executor, FileRule, Provider, ReasoningEffort, ReasoningInfo, Registered,
    RegisteredCommand, RegisteredHook, Result as PluginResult, SessionId, SessionOps,
    SessionSource, Warning,
};

use crate::agent::{AgentPrompt, RunAs, RunSandbox, Withheld};
use crate::app::{self, Given, Reader};
use crate::args::Fail;
use crate::assemble::{
    CliRefresher, Installed, config_warnings, effective_approval, effective_hook_timeouts,
    held::RunApproval, store_prompt, validate_reasoning,
};
use crate::child::HeadlessPolicy;
use crate::described::Offered;

use crate::version::VERSION as SERVO_VERSION;

use servo_agent_plugin_hooks::PLUGIN_ID as HOOKS;

/// What a session is, beyond the configuration it loaded.
#[derive(Clone, Debug)]
pub(crate) enum Role {
    /// The session a frontend opened, or a resume of one nobody spawned.
    Top {
        owner: bool,
        /// The definition the whole run follows, when it was started as one.
        run_as: Option<RunAs>,
        /// Whether the run was given limits of its own.
        limited: bool,
        /// What a session that may not write to its project is told of that.
        read_only: Option<&'static str>,
        /// Whether an automation started it.
        automation: bool,
        /// What a plugin opened it for.
        purpose: Option<String>,
        /// The one command that its model can run, when it was started like that. Nothing
        /// that plugins add to a session is in it either.
        only_command: Option<String>,
        /// What it has, when a program described it.
        described: Option<Offered>,
    },
    /// A session a plugin spawned, or a resume of one.
    Child {
        base: Option<String>,
        scope: Scope,
        no_tools: bool,
        /// What the prompt of an agent has besides, when it is one.
        agent: Option<AgentPrompt>,
    },
}

/// Which commands a child may keep out of its own config.
#[derive(Clone, Debug)]
pub(crate) enum Scope {
    /// A resume keeps the grant its spawn recorded, narrowed by this run's config.
    Names(Vec<String>),
    /// A spawn narrows with its filter and never grants what its parent does not host.
    Spawned {
        filter: CommandFilter,
        parent: Vec<String>,
    },
}

impl Role {
    pub(crate) fn owner(&self) -> bool {
        matches!(self, Self::Top { owner: true, .. })
    }

    pub(crate) fn no_tools(&self) -> bool {
        matches!(self, Self::Child { no_tools: true, .. })
    }

    /// Whether it can be held to limits its own config does not have.
    pub(crate) fn held(&self) -> bool {
        !matches!(
            self,
            Self::Top {
                run_as: None,
                limited: false,
                ..
            }
        )
    }

    pub(crate) fn keeps(&self, name: &str) -> bool {
        if let Some(only) = self.only_command() {
            return only == name;
        }
        if let Some(described) = self.described() {
            return described.has(name);
        }
        match self {
            Self::Top { run_as, .. } => run_as
                .as_ref()
                .is_none_or(|run_as| run_as.commands.allows(name)),
            Self::Child {
                scope: Scope::Names(allowed),
                ..
            } => allowed.iter().any(|granted| granted == name),
            Self::Child {
                scope: Scope::Spawned { filter, parent },
                ..
            } => filter.allows(name) && parent.iter().any(|held| held == name),
        }
    }

    /// What it has, when a program described it.
    fn described(&self) -> Option<&Offered> {
        match self {
            Self::Top { described, .. } => described.as_ref(),
            Self::Child { .. } => None,
        }
    }

    fn prompt(&self, prepared: &app::Prepared, workspace: &str, hosted: &[String]) -> Prompt {
        if let Some(described) = self.described() {
            let reader = Reader {
                owner: self.owner(),
                step: false,
                bare: false,
            };
            let base = Some(described.instructions.as_str());
            return prepared.child_prompt(workspace, hosted, reader, base, &[]);
        }
        match self {
            Self::Top {
                owner,
                run_as: None,
                read_only: None,
                automation: false,
                purpose: None,
                only_command: None,
                ..
            } => prepared.prompt_for(workspace, *owner),
            Self::Top {
                owner,
                run_as,
                read_only,
                ..
            } => {
                let mut added = run_as
                    .as_ref()
                    .map(|run_as| run_as.prompt.clone())
                    .unwrap_or_default();
                if let Some(note) = read_only {
                    added.about = Some((*note).to_owned());
                }
                if let Some(only) = self.only_command() {
                    added.about = Some(only_command_note(only));
                }
                prepared.child_prompt(
                    workspace,
                    hosted,
                    Reader {
                        owner: *owner,
                        step: false,
                        bare: self.only_command().is_some(),
                    },
                    None,
                    &added.blocks(),
                )
            }
            Self::Child { base, agent, .. } => {
                let added = agent.as_ref().map(AgentPrompt::blocks).unwrap_or_default();
                let prompt = prepared.child_prompt(
                    workspace,
                    hosted,
                    Reader {
                        owner: false,
                        step: self.hands_back(),
                        bare: false,
                    },
                    base.as_deref(),
                    &added,
                );
                match agent.as_ref().and_then(|agent| agent.verbatim.as_ref()) {
                    // Already scrubbed by the session that sent it.
                    Some((text, layout)) => prompt.copied(text, layout.as_ref()),
                    None => prompt,
                }
            }
        }
    }

    /// Whether it is a run of an automation, and not an agent of one.
    fn automation(&self) -> bool {
        matches!(
            self,
            Self::Top {
                automation: true,
                ..
            }
        )
    }

    /// What a plugin opened it for.
    fn purpose(&self) -> Option<&str> {
        match self {
            Self::Top { purpose, .. } => purpose.as_deref(),
            Self::Child { .. } => None,
        }
    }

    /// The one command that its model can run, when it was started like that.
    pub(crate) fn only_command(&self) -> Option<&str> {
        match self {
            Self::Top { only_command, .. } => only_command.as_deref(),
            Self::Child { .. } => None,
        }
    }

    /// The hooks of a session that hosts `commands`. With one command those are the owner's
    /// and the ones of the plugin that has it.
    pub(crate) fn hooks(
        &self,
        prepared: &app::Prepared,
        commands: &[RegisteredCommand],
    ) -> Vec<RegisteredHook> {
        let mut hooks = prepared.plugins.session_hooks(self.held());
        if self.only_command().is_some() {
            let own =
                |hook: &RegisteredHook| commands.iter().any(|it| it.plugin() == hook.plugin());
            hooks.retain(|hook| hook.plugin() == HOOKS || own(hook));
        }
        hooks
    }

    /// What tells the model of changes outside the session.
    pub(crate) fn change_sources<'a>(
        &self,
        prepared: &'a app::Prepared,
    ) -> &'a [Registered<dyn ChangeSource>] {
        match self.only_command() {
            Some(_) => &[],
            None if self.described().is_some() => &[],
            None => prepared.plugins.change_sources(),
        }
    }

    /// Whether the prompt lists the commands that only an owner answers. A copy of a
    /// session with an owner lists them and has none.
    fn lists_owner_commands(&self) -> bool {
        self.owner() || self.copied()
    }

    /// Whether the prompt lists commands this session may not use.
    fn copied(&self) -> bool {
        matches!(self, Self::Child { agent: Some(agent), .. } if agent.verbatim.is_some())
    }

    /// Whether it is an agent that hands back what it found with a command.
    fn hands_back(&self) -> bool {
        matches!(self, Self::Child { agent: Some(agent), .. } if agent.closing.is_some())
    }

    /// Whether a command for `audience` by the name `name` is one for this session.
    fn hears(&self, audience: Audience, name: &str) -> bool {
        match audience {
            Audience::Coordinator => match self {
                Self::Top { .. } => self.keeps(name),
                Self::Child { .. } => self.hands_back(),
            },
            _ => self.keeps(name),
        }
    }

    /// The commands of `offered` this role hosts. A session with no owner gets none that
    /// only an owner answers, one that no automation started none that are only for a run,
    /// one that was opened for something else none that are only for that,
    /// and a read-only one only those that keep to that. One whose prompt was copied gets
    /// the others as refusals, because its prompt lists them. Those that are not there yet
    /// are its [`later_commands`](Self::later_commands).
    fn commands(
        &self,
        mut offered: Vec<RegisteredCommand>,
        read_only: bool,
    ) -> Vec<RegisteredCommand> {
        offered.retain(RegisteredCommand::available);
        self.may_have(offered, read_only)
    }

    /// The names of those of `offered` that only the agents of the session have.
    fn commands_below(&self, offered: &[RegisteredCommand]) -> Vec<String> {
        let Some(described) = self.described() else {
            return Vec::new();
        };
        let mut names: Vec<String> = offered
            .iter()
            .filter(|registered| registered.available())
            .map(|registered| registered.spec().name.clone())
            .collect();
        names.retain(|name| described.has_below(name));
        names
    }

    /// Those of `offered` that the session has once they are there. An agent does with what
    /// it was started with.
    fn later_commands(
        &self,
        offered: &[RegisteredCommand],
        read_only: bool,
    ) -> Vec<RegisteredCommand> {
        if !matches!(self, Self::Top { .. }) {
            return Vec::new();
        }
        let later = offered.iter().filter(|registered| !registered.available());
        self.may_have(later.cloned().collect(), read_only)
    }

    fn may_have(&self, offered: Vec<RegisteredCommand>, read_only: bool) -> Vec<RegisteredCommand> {
        // `wake` goes with what it waits for, whatever a list of commands or an older
        // record of a grant says about it.
        let waits = servo_agent_core::has_something_to_wake_on(
            offered
                .iter()
                .map(|registered| registered.spec().name.as_str())
                .filter(|name| self.keeps(name)),
        );
        offered
            .into_iter()
            .filter(|registered| match registered.spec().name.as_str() {
                "wake" => waits,
                name => self.hears(registered.command().audience(), name),
            })
            .filter_map(|registered| {
                let why = if registered.requires_owner() && !self.owner() {
                    "refused, because nobody can answer a question here"
                } else if registered.automation_only() && !self.automation() {
                    "refused, because only the run of an automation itself can use it"
                } else if registered.command().no_automation() && self.automation() {
                    "refused, because the run of an automation cannot use it"
                } else if registered.command().purpose().is_some()
                    && registered.command().purpose() != self.purpose()
                {
                    "refused, because only a session that was opened for it has it"
                } else if read_only && !registered.command().honors_read_only() {
                    "refused, because this session has no write access to the project"
                } else {
                    return Some(registered);
                };
                self.copied().then(|| Withheld::replace(&registered, why))
            })
            .collect()
    }

    /// Those of `offered` that the session has only while an automation's run is at work in
    /// it. One that an automation started has them anyway, and no agent has them.
    fn run_commands(
        &self,
        offered: &[RegisteredCommand],
        read_only: bool,
    ) -> Vec<RegisteredCommand> {
        if self.automation() || !matches!(self, Self::Top { .. }) {
            return Vec::new();
        }
        offered
            .iter()
            .filter(|registered| registered.automation_only())
            .filter(|registered| registered.command().purpose().is_none())
            .filter(|registered| self.keeps(&registered.spec().name))
            .filter(|registered| !read_only || registered.command().honors_read_only())
            .cloned()
            .collect()
    }
}

/// What a session is told that has one command.
fn only_command_note(only: &str) -> String {
    format!(
        "You can run one command in this session, `{only}`, and nothing else: no other command, \
         no program, no pipe, and no redirection. Write each call as one line with every word \
         written out. Give a long text as a here-document with a quoted end, such as <<'END'. The \
         user is asked before a call that may change something."
    )
}

/// How the session's command socket is brought up.
pub(crate) enum Socket {
    /// Accept now on the runtime this process runs on.
    Start,
    /// Accept on the children's runtime, for a child built inside a command.
    StartOn(Option<tokio::runtime::Handle>),
}

/// The session one call to [`SessionPlan::build`] is making.
pub(crate) struct PlanInput<'a> {
    pub(crate) open: Arc<OpenSession>,
    pub(crate) prepared: &'a app::Prepared,
    pub(crate) workspace: String,
    pub(crate) role: Role,
    pub(crate) params: Map<String, Value>,
    pub(crate) effort: Option<ReasoningEffort>,
    pub(crate) parent_id: Option<SessionId>,
    pub(crate) depth: u8,
    /// The automation that starts the session, when one does.
    pub(crate) automation: Option<AutomationRun>,
    /// What a plugin opens it for, when one does.
    pub(crate) purpose: Option<String>,
    /// The session whose handoff its first message is.
    pub(crate) handed_off_from: Option<SessionId>,
    pub(crate) source: Option<SessionSource>,
    pub(crate) approval: Option<ApprovalReport>,
    pub(crate) parent_redaction: Option<RedactionBoundary>,
    pub(crate) asks: bool,
    pub(crate) approve: RunApproval,
    pub(crate) socket: Socket,
    pub(crate) emitter: Emitter,
    pub(crate) host: Arc<dyn ChildHost>,
    pub(crate) children: Children,
    pub(crate) policy: ProjectConfigPolicy,
    pub(crate) headless: HeadlessPolicy,
    pub(crate) permissions: SharedPermissions,
    pub(crate) sandbox: RunSandbox,
    pub(crate) place: Place,
}

/// What decides a session's commands, and whether it is the session's own.
#[derive(Clone)]
pub(crate) struct SharedPermissions {
    pub(crate) held: Arc<Permissions>,
    /// Set for the session a surface has open. One it started is handed its
    /// parent's, and neither records in them nor reloads them.
    pub(crate) own: bool,
    /// For an agent's session that somebody opened, where the session at the top of its
    /// lineage works. What a project there asks for holds here too.
    pub(crate) above: Option<PathBuf>,
    /// The handlers of the run's own session, which those it started keep.
    pub(crate) hooks: RunHooks,
}

/// The handlers the run's own session has, and how long they get. A session it starts
/// has these in place of what the config of its folder names, as it does permissions.
#[derive(Clone, Default)]
pub(crate) struct RunHooks(Arc<Mutex<Handlers>>);

/// What [`RunHooks`] holds.
#[derive(Clone, Default)]
pub(crate) struct Handlers {
    hooks: Vec<RegisteredHook>,
    timeout: Option<Duration>,
}

impl Handlers {
    /// Those of `hooks` that the `hooks` plugin was configured with.
    pub(crate) fn of(hooks: &[RegisteredHook], timeouts: &BTreeMap<String, Duration>) -> Self {
        Self {
            hooks: hooks
                .iter()
                .filter(|hook| hook.plugin() == HOOKS)
                .cloned()
                .collect(),
            timeout: timeouts.get(HOOKS).copied(),
        }
    }
}

impl RunHooks {
    pub(crate) fn set(&self, handlers: Handlers) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = handlers;
    }

    /// Put the run's handlers where a started session's own are.
    pub(crate) fn hold(
        &self,
        hooks: &mut Vec<RegisteredHook>,
        timeouts: &mut BTreeMap<String, Duration>,
    ) {
        let held = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let at = hooks
            .iter()
            .position(|hook| hook.plugin() == HOOKS)
            .unwrap_or(hooks.len());
        hooks.retain(|hook| hook.plugin() != HOOKS);
        let at = at.min(hooks.len());
        hooks.splice(at..at, held.hooks);
        match held.timeout {
            Some(timeout) => timeouts.insert(HOOKS.to_owned(), timeout),
            None => timeouts.remove(HOOKS),
        };
    }
}

impl SharedPermissions {
    /// What [`file_rules`](Self::file_rules) says whenever it is asked, for a session that
    /// is not built again when they change. A reload builds the owner's.
    fn in_force(&self, workspace: &str) -> Option<app::InForce> {
        let held = (!self.own).then(|| Arc::clone(&self.held))?;
        let workspace = PathBuf::from(workspace);
        Some(Arc::new(move || held.agent_file_rules(&workspace)))
    }

    /// The files the sandbox of a session that works in `workspace` guards.
    fn file_rules(&self, workspace: &str) -> Result<Vec<FileRule>, Fail> {
        if self.own {
            return Ok(self.held.current_file_rules());
        }
        self.held
            .agent_file_rules(Path::new(workspace))
            .map_err(|error| {
                Fail::new(
                    format!("a permissions.files entry could not be kept for an agent: {error}"),
                    "change the entry, or the name of the folder this session works in",
                )
            })
    }
}

/// The settings, prompt, commands and handles one session is built from.
pub(crate) struct SessionPlan {
    pub(crate) open: Arc<OpenSession>,
    pub(crate) workspace: String,
    pub(crate) role: Role,
    pub(crate) approval: ApprovalReport,
    pub(crate) asks: bool,
    pub(crate) approve: RunApproval,
    pub(crate) host: Arc<dyn ChildHost>,
    pub(crate) children: Children,
    pub(crate) emitter: Emitter,
    pub(crate) policy: ProjectConfigPolicy,
    overrides: Given,
    pub(crate) headless: HeadlessPolicy,
    permissions: SharedPermissions,
    sandbox: RunSandbox,
    place: Place,
    /// Whether the sandbox keeps the session from writing to its project.
    enforced: bool,
    pub(crate) prompt: Prompt,
    pub(crate) redaction: RedactionBoundary,
    pub(crate) warnings: Vec<Warning>,
    pub(crate) provider: Arc<dyn Provider>,
    shell: Option<Shell>,
    pub(crate) settings: SessionSettings,
    pub(crate) selector: ModelSelector,
    pub(crate) reasoning_selector: ReasoningSelector,
    pub(crate) identity: Identity,
    pub(crate) context: SharedContext,
    changes: ChangeSources,
    accounts: SpendingSources,
    pub(crate) hosting: Hosting,
    pub(crate) handle: Arc<dyn SessionOps>,
    pub(crate) shadowed: Vec<Warning>,
    pub(crate) installed: Arc<Mutex<Installed>>,
    pub(crate) auto_title: bool,
    pub(crate) context_policy: Arc<dyn ContextPolicy>,
}

impl SessionPlan {
    pub(crate) fn build(input: PlanInput<'_>) -> Result<Self, Fail> {
        let PlanInput {
            open,
            prepared,
            workspace,
            role,
            params,
            effort,
            parent_id,
            depth,
            automation,
            purpose,
            handed_off_from,
            source,
            approval,
            parent_redaction,
            asks,
            approve,
            socket,
            emitter,
            host,
            children,
            policy,
            headless,
            permissions,
            sandbox,
            place,
        } = input;

        let selector = ModelSelector::new(prepared.config.model_selector());
        let reasoning = prepared.config.reasoning_profile(&prepared.config.model);
        if let Some(effort) = &effort {
            validate_reasoning(prepared, &reasoning, effort)?;
        } else {
            let model = &prepared.config.model;
            reasoning
                .check_default(&model.provider, &model.id)
                .map_err(|(problem, hint)| Fail::new(problem, hint))?;
        }
        let reasoning_selector = ReasoningSelector::new(
            ReasoningInfo::default()
                .with_effort(
                    effort
                        .as_ref()
                        .or(reasoning.default.as_ref())
                        .map(|effort| effort.as_str().to_owned()),
                )
                .with_supported(
                    reasoning
                        .supported
                        .iter()
                        .map(|effort| effort.as_str().to_owned())
                        .collect(),
                )
                .with_source(
                    reasoning
                        .efforts_source
                        .map(|source| source.as_str().to_owned()),
                ),
        );
        let identity = Identity::pending();
        let context = SharedContext::default();
        let faults = HookFaults::default();

        let approval = approval
            .unwrap_or_else(|| effective_approval(asks, None, &prepared.config.permissions));
        // What the session hosts and the commands its socket starts are filtered
        // by the same role, so a child's prompt index names only what it can run.
        let Offer {
            providers,
            redaction,
            warnings,
            provider,
            executor,
            commands,
            run_commands,
            later_commands,
            lent,
            prompt,
        } = offer(
            OfferInput {
                prepared,
                open: open.as_ref(),
                workspace: &workspace,
                emitter: &emitter,
                role: &role,
                parent_redaction: parent_redaction.as_ref(),
            },
            app::HeldTo {
                file_rules: permissions.file_rules(&workspace)?,
                in_force: permissions.in_force(&workspace),
                read_only: place.read_only,
                offline: Arc::clone(&place.offline),
                hold: Arc::clone(&place.hold),
            },
        )?;
        store_prompt(&open, prompt.text())?;
        if let Some(effort) = &effort {
            provider.accepts_reasoning_effort(effort).map_err(|error| {
                Fail::new(
                    format!(
                        "provider {} cannot carry reasoning effort {effort}",
                        prepared.config.model.provider
                    ),
                    error.to_string(),
                )
            })?;
        }

        let posture = Arc::new(Mutex::new(None));
        let hosting = Hosting::new(open.meta().id.clone(), depth, &workspace)
            .with_dir(open.dir())
            .with_faults(faults.clone())
            .with_commands(lent.clone())
            .with_model(selector.clone())
            .with_reasoning(reasoning_selector.clone())
            .with_identity(identity.clone())
            .with_context(context.clone())
            .with_redaction(redaction.clone())
            .with_posture(Arc::clone(&posture))
            .with_place(place.clone())
            .with_permissions(Arc::clone(&permissions.held));
        place.tree.stores(hosting.id());
        place.tree.configure(
            hosting.id(),
            prepared.plugins.spend_cap(),
            prepared.config.price_table(),
        );
        let handle: Arc<dyn SessionOps> = CurrentSession::handle(
            hosting.clone(),
            host.clone(),
            emitter.clone(),
            children.clone(),
        );
        let dispatcher = Some(build_dispatcher(
            &socket,
            Some(open.meta().id.clone()),
            Some(open.bin_dir()),
            &commands,
            &emitter,
            Some(handle.clone()),
        )?);
        if let Some(dispatcher) = &dispatcher {
            dispatcher.keep_for_runs(&run_commands);
            dispatcher.keep_for_later(&later_commands);
        }
        let extra_env = dispatcher
            .as_ref()
            .map_or_else(Vec::new, |dispatcher| dispatcher.shell_env());
        let shell = prepared.shell_over(
            executor,
            Path::new(&workspace),
            Some(open.as_ref()),
            &extra_env,
        );
        hosting.set_posture(shell.posture());
        hosting.set_read_denied(prepared.attachment_read_denied());
        if let Some(background) = shell.background() {
            hosting.set_background(background);
        }
        let shadowed = dispatcher
            .as_ref()
            .map_or_else(Vec::new, |dispatcher| dispatcher.warnings().to_vec());
        let blobs: Arc<dyn BlobStore> = open.clone();
        let mut hooks = role.hooks(prepared, &commands);
        let mut hook_timeouts =
            effective_hook_timeouts(&prepared.plugins, &prepared.config.plugins);
        if permissions.own {
            permissions.hooks.set(Handlers::of(&hooks, &hook_timeouts));
        } else {
            permissions.hooks.hold(&mut hooks, &mut hook_timeouts);
        }
        let changes = ChangeSources::new(role.change_sources(prepared));
        let settings = SessionSettings {
            session_id: open.meta().id.clone(),
            parent_id,
            depth,
            automation,
            purpose,
            handed_off_from,
            source,
            cwd: workspace.clone(),
            model: prepared.config.model.id.clone(),
            provider: prepared.config.model.provider.clone(),
            api: prepared.config.endpoint.api.clone(),
            executor: prepared.config.sandbox.mode.clone(),
            servo_version: SERVO_VERSION.to_owned(),
            plugins: prepared.plugins.refs(),
            params,
            reasoning,
            reasoning_effort: effort,
            providers: Some(Arc::new(providers)),
            retry: RetryPolicy::default(),
            blobs: Some(blobs),
            dispatcher,
            hooks,
            hook_timeouts,
            session_dir: Some(open.dir().to_path_buf()),
        };
        // No list ever shows a session that is not saved, so a title is a request for
        // nobody.
        let auto_title = prepared.config.session.auto_title && !open.is_unsaved();
        let context_policy = prepared.plugins.context_policy();
        let installed = Arc::new(Mutex::new(Installed::of(
            prepared,
            role.only_command().is_some(),
        )));
        Ok(Self {
            open,
            workspace,
            role,
            approval,
            asks,
            approve,
            host,
            children,
            emitter,
            policy,
            overrides: prepared.overrides.clone(),
            headless,
            permissions,
            sandbox,
            enforced: place.read_only && prepared.enforces_read_only(),
            place,
            prompt,
            redaction,
            warnings,
            provider,
            shell: Some(shell),
            settings,
            selector,
            reasoning_selector,
            identity,
            changes,
            accounts: SpendingSources::new(prepared.plugins.spending_source()),
            context,
            hosting,
            handle,
            shadowed,
            installed,
            auto_title,
            context_policy,
        })
    }

    pub(crate) fn start(mut self) -> Session {
        let shell = self.shell.take().expect("a plan starts once");
        let mut session = Session::start(
            self.settings.clone(),
            self.prompt.clone(),
            Arc::clone(&self.provider),
            shell,
            self.emitter.clone(),
        );
        self.install(&mut session);
        session
    }

    pub(crate) fn resume(
        mut self,
        log: &StoredLog,
        findings: servo_agent_core::ResumeFindings,
    ) -> Session {
        let shell = self.shell.take().expect("a plan resumes once");
        let mut session = Session::resume(
            self.settings.clone(),
            self.prompt.clone(),
            Arc::clone(&self.provider),
            shell,
            self.emitter.clone(),
            log,
            findings,
        );
        self.install(&mut session);
        session
    }

    pub(crate) fn install(&self, session: &mut Session) {
        session.join(self.place.clone());
        {
            let installed = self
                .installed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            session.set_slash_commands(installed.slash_commands());
            session.set_name_sources(installed.name_sources.clone());
            session.set_opening_texts(installed.opening_texts.clone());
            // Not by its role: the owner can open a session that another one started.
            if self.permissions.own {
                let statuses = installed.statuses.clone();
                self.place.tree.watch_statuses(statuses);
            }
        }
        session.set_redaction(self.redaction.clone());
        session.set_approvals(self.approval.clone());
        if self.role.owner() {
            session.enable_owner_questions();
        }
        session.share_model(&self.selector);
        session.share_reasoning(&self.reasoning_selector);
        session.share_context(&self.context);
        session.share_change_sources(&self.changes);
        session.share_spending_sources(&self.accounts);
        if self.role.no_tools() {
            session.disable_tools();
        }
        session.set_session_handle(self.handle.clone());
        self.hosting.set_hook_runner(session.hook_runner());
        session.share_faults(&self.hosting.faults());
        session.share_identity(&self.identity);
        session.set_auto_title(self.auto_title);
        session.set_context_policy(self.context_policy.clone());
        session.set_refresher(Arc::new(CliRefresher {
            installed: Arc::clone(&self.installed),
            changes: self.changes.clone(),
            accounts: self.accounts.clone(),
            policy: self.policy,
            overrides: self.overrides.clone(),
            open: Arc::clone(&self.open),
            workspace: self.workspace.clone(),
            host: Arc::clone(&self.host),
            children: self.children.clone(),
            hosting: self.hosting.clone(),
            emitter: self.emitter.clone(),
            role: self.role.clone(),
            asks: self.asks,
            approve: self.approve.clone(),
            headless: Arc::clone(&self.headless),
            permissions: self.permissions.clone(),
            sandbox: Arc::clone(&self.sandbox),
            read_only: self.place.read_only,
            offline: Arc::clone(&self.place.offline),
            hold: Arc::clone(&self.place.hold),
            enforced: self.enforced,
        }));
        let permissions = Arc::clone(&self.permissions.held);
        if self.permissions.own {
            session.set_permissions(permissions);
        } else {
            session.inherit_permissions(permissions);
        }
        if matches!(self.role, Role::Child { .. }) {
            self.identity.ensure_created(&self.emitter);
        }
    }
}

/// Publish a refreshed plan to the session it reloads.
pub(crate) struct Wired {
    pub(crate) lent: Vec<String>,
    pub(crate) prompt: Prompt,
    pub(crate) redaction: RedactionBoundary,
    pub(crate) warnings: Vec<Warning>,
    pub(crate) provider: Arc<dyn Provider>,
    pub(crate) commands: Vec<RegisteredCommand>,
    pub(crate) run_commands: Vec<RegisteredCommand>,
    /// Those that the session has once they are there.
    pub(crate) later_commands: Vec<RegisteredCommand>,
    pub(crate) dispatcher: Option<Arc<Dispatcher>>,
    pub(crate) shell: Shell,
    pub(crate) reasoning: servo_agent_core::ReasoningProfile,
    pub(crate) approval: ApprovalReport,
    pub(crate) providers: servo_agent_core::ConfiguredProviders,
}

/// What a reload recomputes a session's wiring from.
pub(crate) struct WireInput<'a> {
    pub(crate) prepared: &'a app::Prepared,
    pub(crate) open: &'a OpenSession,
    pub(crate) workspace: &'a str,
    pub(crate) emitter: &'a Emitter,
    pub(crate) role: &'a Role,
    pub(crate) handle: Arc<dyn SessionOps>,
    pub(crate) existing: Option<Arc<Dispatcher>>,
    pub(crate) asks: bool,
    pub(crate) approve: Option<ApprovalPolicy>,
    pub(crate) headless: &'a HeadlessPolicy,
    pub(crate) permissions: &'a SharedPermissions,
    pub(crate) read_only: bool,
    pub(crate) offline: Arc<AtomicBool>,
    pub(crate) hold: Arc<Hold>,
}

/// The session that a provider is told the requests of `open` belong to: for a copy, the
/// one the conversation began in, since that is where its cache is.
pub(crate) fn conversation(open: &OpenSession) -> SessionId {
    let meta = open.meta();
    match &meta.forked_from {
        Some(from) => from.began_in().clone(),
        None => meta.id,
    }
}

/// Recompute what a session with `role` would be wired with from `prepared`.
pub(crate) fn wire(input: WireInput<'_>) -> PluginResult<Wired> {
    let WireInput {
        prepared,
        open,
        workspace,
        emitter,
        role,
        handle,
        existing,
        asks,
        approve,
        headless,
        permissions,
        read_only,
        offline,
        hold,
    } = input;
    let configured = &prepared.config.permissions;
    let file_rules = if permissions.own {
        permissions.held.file_rules(configured)
    } else {
        permissions
            .file_rules(workspace)
            .map_err(Fail::into_error)?
    };
    let Offer {
        providers,
        redaction,
        mut warnings,
        provider,
        executor,
        commands,
        run_commands,
        later_commands,
        lent,
        prompt,
    } = offer(
        OfferInput {
            prepared,
            open,
            workspace,
            emitter,
            role,
            // Core has what the parent redacts already, and keeps it over a reload.
            parent_redaction: None,
        },
        app::HeldTo {
            file_rules,
            in_force: permissions.in_force(workspace),
            read_only,
            offline,
            hold,
        },
    )
    .map_err(Fail::into_error)?;
    warnings.splice(0..0, prepared.plugins.warnings().to_vec());
    let dispatcher = match existing {
        Some(existing) => Some(existing),
        None => {
            let fresh = Dispatcher::prepare(
                Some(open.meta().id.clone()),
                Some(open.bin_dir()),
                &commands,
                emitter.clone(),
                Some(handle),
            )
            .map_err(|error| Error::Other(error.to_string()))?;
            link_program(&fresh).map_err(Fail::into_error)?;
            fresh.keep_for_runs(&run_commands);
            fresh.keep_for_later(&later_commands);
            Some(Arc::new(fresh))
        }
    };
    let extra_env = dispatcher
        .as_ref()
        .map_or_else(Vec::new, |dispatcher| dispatcher.shell_env());
    let shell = prepared.shell_over(executor, Path::new(workspace), Some(open), &extra_env);
    let approval = if permissions.own {
        effective_approval(asks, approve, &prepared.config.permissions)
    } else {
        let mut approval = headless
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        approval.asks = false;
        approval
    };
    Ok(Wired {
        lent,
        prompt,
        redaction,
        warnings,
        provider,
        commands,
        run_commands,
        later_commands,
        dispatcher,
        shell,
        reasoning: prepared.config.reasoning_profile(&prepared.config.model),
        approval,
        providers,
    })
}

/// What a session with a role can run, what it is told and what serves its model, which
/// is the same when it is built and when it is reloaded.
struct Offer {
    providers: servo_agent_core::ConfiguredProviders,
    redaction: RedactionBoundary,
    warnings: Vec<Warning>,
    provider: Arc<dyn Provider>,
    executor: Arc<dyn Executor>,
    commands: Vec<RegisteredCommand>,
    run_commands: Vec<RegisteredCommand>,
    /// Those that the session has once they are there.
    later_commands: Vec<RegisteredCommand>,
    /// What its agents can have: what it has, and what only they get.
    lent: Vec<String>,
    prompt: Prompt,
}

struct OfferInput<'a> {
    prepared: &'a app::Prepared,
    open: &'a OpenSession,
    workspace: &'a str,
    emitter: &'a Emitter,
    role: &'a Role,
    /// What the session that started this one redacts.
    parent_redaction: Option<&'a RedactionBoundary>,
}

fn offer(input: OfferInput<'_>, held: app::HeldTo) -> Result<Offer, Fail> {
    let OfferInput {
        prepared,
        open,
        workspace,
        emitter,
        role,
        parent_redaction,
    } = input;
    // Every provider built from this seeds the one boundary as it resolves its key, so
    // nothing reads a credential to set the session up.
    let providers = prepared
        .providers()
        .for_session(conversation(open).as_str());
    let redaction = providers.redaction();
    if let Some(parent) = parent_redaction {
        redaction.inherit_from(parent);
    }
    let read_only = held.read_only;
    let executor = prepared.create_executor_with_redaction(
        Path::new(workspace),
        Some(open),
        Some(emitter),
        &redaction,
        held,
    )?;
    let offered = prepared.hosted_commands(
        executor.clone(),
        Some(&open.run_dir()),
        role.lists_owner_commands(),
    );
    let run_commands = role.run_commands(&offered, read_only);
    let later_commands = role.later_commands(&offered, read_only);
    let below = role.commands_below(&offered);
    let commands = role.commands(offered, read_only);
    let hosted = names_of(&commands);
    let lent = hosted.iter().cloned().chain(below).collect();
    let prompt = redaction.redact_prompt(&role.prompt(prepared, workspace, &hosted));
    let mut warnings = Vec::new();
    warnings.extend(app::budget_warning(&prompt));
    warnings.extend(config_warnings(&prepared.config));
    let provider = prepared.lazy_provider(&providers)?;
    Ok(Offer {
        providers,
        redaction,
        warnings,
        provider,
        executor,
        commands,
        run_commands,
        later_commands,
        lent,
        prompt,
    })
}

/// The names of `commands`, which is what the prompt lists and a child may be given.
fn names_of(commands: &[RegisteredCommand]) -> Vec<String> {
    commands
        .iter()
        .map(|registered| registered.spec().name.clone())
        .collect()
}

/// The session's socket, with the folder its shims go in. There is one even with no
/// command to host, because `servo` run inside the session asks it what a nested run
/// may do, to rename the session, and to learn a secret before printing it.
fn build_dispatcher(
    socket: &Socket,
    session: Option<SessionId>,
    bin: Option<std::path::PathBuf>,
    commands: &[RegisteredCommand],
    emitter: &Emitter,
    handle: Option<Arc<dyn SessionOps>>,
) -> Result<Arc<Dispatcher>, Fail> {
    let dispatcher = match socket {
        Socket::Start => Dispatcher::start(session, bin, commands, emitter.clone(), handle),
        Socket::StartOn(runtime) => Dispatcher::start_on(
            runtime.clone(),
            session,
            bin,
            commands,
            emitter.clone(),
            handle,
        ),
    }
    .map_err(|error| Fail::new(error.problem(), error.hint()))?;
    link_program(&dispatcher)?;
    Ok(Arc::new(dispatcher))
}

/// Put this binary on the session's `PATH` under its own name, so `servo` run
/// from a command is the version the session is.
fn link_program(dispatcher: &Dispatcher) -> Result<(), Fail> {
    dispatcher
        .link_program(crate::plugins::program())
        .map_err(|error| {
            Fail::new(
                format!("servo could not be put on the session's PATH: {error}"),
                "the session directory has to be writable",
            )
        })
}

#[cfg(test)]
mod tests;

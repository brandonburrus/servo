//! Starting an agent: the options `agent start` and `/agents start` share,
//! and how they, a definition, and the settings become one setup.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use servo_agent_sdk::{
    AgentDefinition, AgentLoad, AgentProgram, ChildHandle, ChildSpec, CommandFilter, Error,
    FoundProgram, FoundPrograms, PluginConfig, ReasoningEffort, Result, SessionOps, SessionRef,
    SpendLimits, StepAgent,
};

use crate::catalog::{Catalog, discover, in_folder};
use crate::critic::{CRITIC, ONLY_THE_USER};
use crate::definition::Definition;
use crate::settings::Settings;

/// The options of a start, as they were typed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Options {
    pub(crate) agent: Option<String>,
    pub(crate) name: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<ReasoningEffort>,
    pub(crate) worktree: bool,
    pub(crate) read_only: bool,
    pub(crate) fork: bool,
    pub(crate) limits: SpendLimits,
}

impl Options {
    /// Read the option `token` is, with its value after an `=` or from `next`.
    pub(crate) fn take(
        &mut self,
        token: &str,
        next: impl FnOnce() -> Option<String>,
    ) -> Result<(), String> {
        let (name, written) = match token.split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (token, None),
        };
        let switch = match name {
            "--worktree" => Some(&mut self.worktree),
            "--read-only" => Some(&mut self.read_only),
            "--fork" => Some(&mut self.fork),
            _ => None,
        };
        if let Some(switch) = switch {
            if written.is_some() {
                return Err(format!("{name} takes no value"));
            }
            *switch = true;
            return Ok(());
        }
        let value = || {
            written
                .or_else(next)
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match name {
            "--agent" => once(&mut self.agent, name, value()?),
            "--name" => once(&mut self.name, name, label(value()?)?),
            "--model" => once(&mut self.model, name, value()?),
            "--effort" => {
                let effort =
                    ReasoningEffort::parse(value()?).map_err(|error| error.message().to_owned())?;
                once(&mut self.effort, name, effort)
            }
            "--max-requests" => {
                let requests = SpendLimits::parse_count(name, &value()?)?;
                once(&mut self.limits.requests, name, requests)
            }
            "--max-tokens" => {
                let tokens = SpendLimits::parse_count(name, &value()?)?;
                once(&mut self.limits.tokens, name, tokens)
            }
            "--max-cost" => {
                let micros = SpendLimits::parse_cost(name, &value()?)?;
                once(&mut self.limits.cost_micros, name, micros)
            }
            _ => Err(format!("unknown option {name}")),
        }
    }

    /// Refuse options that contradict each other.
    pub(crate) fn check(&self) -> Result<(), String> {
        if self.fork && (self.agent.is_some() || self.model.is_some() || self.effort.is_some()) {
            return Err(
                "--fork keeps this conversation's instructions, model, and effort, so it cannot \
                 be combined with --agent, --model, or --effort"
                    .to_owned(),
            );
        }
        if self.worktree && self.read_only {
            return Err("--worktree cannot be combined with --read-only".to_owned());
        }
        Ok(())
    }
}

fn once<T>(slot: &mut Option<T>, name: &str, value: T) -> Result<(), String> {
    if slot.is_some() {
        return Err(format!("{name} may be given only once"));
    }
    *slot = Some(value);
    Ok(())
}

fn label(name: String) -> Result<String, String> {
    if name.chars().any(char::is_control) {
        return Err("--name cannot contain control characters".to_owned());
    }
    Ok(name)
}

/// What a session can start agents from: its settings, and the definitions found
/// when its plugins were loaded.
#[derive(Debug)]
pub(crate) struct Agents {
    pub(crate) settings: Settings,
    pub(crate) catalog: Catalog,
    /// The other programs that can be agents here. A definition of the same name stands
    /// before one.
    pub(crate) programs: Vec<FoundProgram>,
    /// Whether this session has started one of those.
    pub(crate) started_program: AtomicBool,
}

impl Agents {
    pub(crate) fn load(config: &PluginConfig) -> Result<Self> {
        let settings = Settings::read(config)?;
        let catalog = discover(&settings.dirs);
        let found = config.host().extension::<FoundPrograms>();
        let found = found.map(|found| found.0.as_slice()).unwrap_or_default();
        let programs = found.iter().filter(|it| {
            settings.program(it.name, it.path.clone()).is_ok()
                && catalog.find(it.name.as_str()).is_none()
        });
        Ok(Self {
            programs: programs.cloned().collect(),
            settings,
            catalog,
            started_program: AtomicBool::new(false),
        })
    }

    /// The program called `name`, when it can be an agent here.
    pub(crate) fn program(&self, name: &str) -> Option<&FoundProgram> {
        self.programs.iter().find(|it| it.name.as_str() == name)
    }

    /// Whether an agent can be started by `name`.
    pub(crate) fn has(&self, name: &str) -> bool {
        self.catalog.find(name).is_some() || self.program(name).is_some()
    }

    /// Whether this session can have an agent that is another program: the owner let one work
    /// in this project before, or has just done so.
    pub(crate) fn may_have_program(&self) -> bool {
        self.programs.iter().any(|it| it.allowed.is_some())
            || self.started_program.load(Ordering::Relaxed)
    }

    /// The setup the definition `name` gives a session, with no task. `model` is used
    /// in place of the definition's.
    pub(crate) fn defined(&self, name: &str, model: Option<String>) -> Result<ChildSpec> {
        let definition = self
            .catalog
            .find(name)
            .ok_or_else(|| Error::Invalid(self.unknown(name)))?;
        self.of(definition, model)
    }

    /// The setup `definition` gives a session, with no task.
    pub(crate) fn of(&self, definition: &Definition, model: Option<String>) -> Result<ChildSpec> {
        let model = match model {
            Some(model) => Some(model),
            None => self.model_of(definition)?,
        };
        let mut spec = ChildSpec::new("")
            .with_instructions(definition.instructions.clone())
            .with_skills(definition.skills.clone())
            .with_effort(definition.effort.clone())
            .with_definition(Some(AgentDefinition::new(
                definition.name.clone(),
                definition.sha256.clone(),
            )))
            .with_worktree(definition.worktree)
            .with_read_only(definition.read_only)
            .with_allow_unenforced_read_only(self.settings.allow_unenforced_read_only)
            .with_limits(definition.limits);
        spec.model = model;
        if let Some(commands) = &definition.commands {
            spec.commands = CommandFilter::Globs(commands.clone());
        }
        Ok(spec)
    }

    fn unknown(&self, name: &str) -> String {
        if let Some(program) = AgentProgram::named(name) {
            // Why it is not one of those that can start.
            let found = self.settings.program(program, None);
            return match found {
                Err(error) if self.program(name).is_none() => error.message().to_owned(),
                _ => format!(
                    "{} is another program, so it can only be an agent that a session starts with \
                     agent start",
                    program.title()
                ),
            };
        }
        if let Some(ignored) = self.catalog.ignored(name) {
            return format!(
                "{} is not an agent definition: {}",
                ignored.path.display(),
                ignored.problem
            );
        }
        // The model reads this, and hears of a program only from the user.
        let known: Vec<&str> = self
            .catalog
            .definitions
            .iter()
            .map(|definition| definition.name.as_str())
            .collect();
        if known.is_empty() {
            format!("no agent definition is called {name}, and there are no others")
        } else {
            format!(
                "no agent definition is called {name}; there is {}",
                known.join(", ")
            )
        }
    }

    /// The model `definition` names. One with no provider in it is a short name, which
    /// only `agents.models` can place: guessing would ask, and pay for, another model.
    pub(crate) fn model_of(&self, definition: &Definition) -> Result<Option<String>> {
        let Some(model) = &definition.model else {
            return Ok(None);
        };
        self.placed(model)
            .map(|model| Some(model.to_owned()))
            .ok_or_else(|| {
                Error::Invalid(format!(
                    "the agent definition {} asks for the model {model}, which has no provider; \
                     set agents.models.{model} to a provider/model",
                    definition.name
                ))
            })
    }

    /// `model` with its provider, or `None` for a short name that has not been set.
    pub(crate) fn placed<'a>(&'a self, model: &'a str) -> Option<&'a str> {
        match model.contains('/') {
            true => Some(model),
            false => self.settings.models.get(model).map(String::as_str),
        }
    }

    /// The whole setup of an agent that `session` starts to do `task`.
    pub(crate) fn spec(
        &self,
        session: &dyn SessionOps,
        options: Options,
        task: String,
    ) -> Result<ChildSpec> {
        self.check_depth(session)?;
        let program = options.agent.as_deref().and_then(|name| self.program(name));
        if let Some(program) = program {
            // What these ask for that a program cannot do is core's to refuse.
            let mut spec = ChildSpec::new(task).with_program(Some(program.name));
            spec.label = options.name;
            spec.model = options.model;
            spec.effort = options.effort;
            spec.fork = options.fork;
            spec.worktree = options.worktree;
            spec.read_only = options.read_only;
            spec.limits = options.limits;
            spec.max_depth = self.settings.max_depth;
            spec.max_running = Some(self.settings.max_running);
            return Ok(spec);
        }
        let spec = match &options.agent {
            Some(name) if name == CRITIC && self.catalog.find(name).is_none() => {
                return Err(Error::Invalid(ONLY_THE_USER.to_owned()));
            }
            Some(name) => self.defined(name, options.model.clone())?,
            None => {
                let mut spec = ChildSpec::new("")
                    .with_allow_unenforced_read_only(self.settings.allow_unenforced_read_only);
                spec.model.clone_from(&options.model);
                spec
            }
        };
        self.placed_below(session, spec, options, task)
    }

    /// Refuse a session that is as far below the top one as an agent may be.
    pub(crate) fn check_depth(&self, session: &(impl SessionRef + ?Sized)) -> Result<()> {
        let (depth, most) = (session.depth(), self.settings.max_depth);
        if depth < most {
            return Ok(());
        }
        Err(Error::Invalid(format!(
            "this session is {depth} below the top one and agents.max_depth is {most}, so it \
             cannot start an agent"
        )))
    }

    /// The whole setup of an agent that `session` starts to do `task`, from what its definition
    /// makes of `spec`.
    pub(crate) fn placed_below(
        &self,
        session: &(impl SessionOps + ?Sized),
        mut spec: ChildSpec,
        options: Options,
        task: String,
    ) -> Result<ChildSpec> {
        let settings = &self.settings;
        spec.task = task;
        spec.label = options.name;
        spec.fork = options.fork;
        spec.worktree |= options.worktree;
        spec.read_only |= options.read_only;
        if options.effort.is_some() {
            spec.effort = options.effort;
        }
        spec.limits = options.limits.or(spec.limits).or(settings.limits);
        spec.max_depth = settings.max_depth;
        spec.max_running = Some(settings.max_running);
        if spec.worktree && (spec.read_only || session.read_only()) {
            return Err(Error::Invalid(
                "a read-only agent cannot have a worktree".to_owned(),
            ));
        }
        // One at the depth limit is not offered what it would be refused. A copy of
        // this conversation keeps the prompt it was copied with, `agent` included.
        if !spec.fork && session.depth() + 1 == settings.max_depth {
            spec.commands = without_agent(spec.commands);
        }
        Ok(spec)
    }

    /// The setup of an agent that does a step of a workflow.
    pub(crate) fn for_step(mut self, step: &StepAgent) -> Result<ChildSpec> {
        let settings = &self.settings;
        if settings.max_depth == 0 {
            return Err(Error::Invalid(
                "agents.max_depth is 0, so no agent can be started".to_owned(),
            ));
        }
        let (max_depth, max_running) = (settings.max_depth, settings.max_running);
        let (limits, unenforced) = (settings.limits, settings.allow_unenforced_read_only);
        let model = match &step.model {
            None => None,
            Some(model) => Some(self.placed(model).map(str::to_owned).ok_or_else(|| {
                Error::Invalid(format!(
                    "the model {model} has no provider; write it as provider/model, or set \
                     agents.models.{model}"
                ))
            })?),
        };
        let mut spec = match &step.definition {
            None => {
                let mut spec = ChildSpec::new("").with_allow_unenforced_read_only(unenforced);
                spec.model = model;
                spec
            }
            Some(name) => {
                let mut folders = [&step.folder, &step.holder].into_iter().flatten();
                if let Some(own) = folders.find_map(|folder| in_folder(folder, name)) {
                    self.catalog = own;
                }
                self.defined(name, model)?
            }
        };
        if spec.worktree {
            return Err(Error::Invalid(format!(
                "the agent definition {} works in a worktree, which a step has none of",
                step.definition.as_deref().unwrap_or_default()
            )));
        }
        for skill in &step.skills {
            if !spec.skills.contains(skill) {
                spec.skills.push(skill.clone());
            }
        }
        spec.read_only |= step.read_only;
        if step.effort.is_some() {
            spec.effort.clone_from(&step.effort);
        }
        spec.limits = spec.limits.or(limits);
        spec.max_depth = max_depth;
        spec.max_running = Some(max_running);
        if max_depth == 1 {
            spec.commands = without_agent(spec.commands);
        }
        Ok(spec)
    }

    /// Start an agent below `session`.
    pub(crate) async fn start(
        &self,
        session: &dyn SessionOps,
        options: Options,
        task: String,
    ) -> Result<Arc<dyn ChildHandle>> {
        let spec = self.spec(session, options, task)?;
        let is_program = spec.program.is_some();
        let agent = session.start_child(spec).await?;
        if is_program {
            self.started_program.store(true, Ordering::Relaxed);
        }
        Ok(agent)
    }

    /// What `agent` was started with, for whoever started it.
    pub(crate) async fn start_notes(&self, agent: &dyn ChildHandle) -> Vec<String> {
        let mut notes = agent.start_notes();
        let limits = self.settings.limits;
        if limits != SpendLimits::default()
            && let Some(program) = agent.info().await.program
        {
            notes.push(format!(
                "agents.limits does not hold {}, whose limits are its own",
                program.program.name.title()
            ));
        }
        notes
    }

    /// What one more agent adds, once there are more than `agents.caution_at`. An
    /// agent that was just started is still queued for a moment, so those count too.
    pub(crate) fn caution(&self, load: AgentLoad) -> Option<String> {
        let live = load.running + load.queued;
        (live > self.settings.caution_at).then(|| {
            format!("{live} agents are running or queued; each adds its own context and cost")
        })
    }
}

pub(crate) fn without_agent(commands: CommandFilter) -> CommandFilter {
    match commands {
        CommandFilter::Globs(mut globs) => {
            globs.push("!agent".to_owned());
            CommandFilter::Globs(globs)
        }
        // A definition gives globs, and nothing else here narrows.
        _ => CommandFilter::Except(vec!["agent".to_owned()]),
    }
}

#[cfg(test)]
mod tests;

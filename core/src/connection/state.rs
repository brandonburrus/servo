//! What a surface shows around the conversation, read from the session's host.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use futures::FutureExt as _;
use servo_agent_plugin_sdk::protocol::connection::{
    ActivityState, Adornment, AgentsState, GuardState, ModelState, Phase, PromptState,
    SessionState, SlashState, State, TurnEnd,
};
use servo_agent_plugin_sdk::{
    AgentInfo, CHATS_DIR, CommandDoc, FrontendHost, Presentation, PromptAdornment,
    PromptAdornmentEnv, SandboxPosture, SessionHandle, ShownWidget, SlashCommandEntry,
    StatusContribution, Widgets,
};

/// How long a branch is believed before it is read again. Nothing tells the host that
/// one was checked out.
const BRANCH_TRUSTED: Duration = Duration::from_secs(1);

/// The live objects of the plugins the session loaded, and what they last said.
#[derive(Default)]
pub(super) struct Surfaces {
    live: Mutex<Live>,
}

struct Live {
    commands: Vec<Arc<SlashCommandEntry>>,
    /// How many times `commands` was replaced. They are described when a client has
    /// not been told of this many, rather than on each reading.
    replaced: u64,
    adornments: Vec<Arc<dyn PromptAdornment>>,
    widgets: Option<Arc<dyn Widgets>>,
    statuses: Vec<Arc<dyn StatusContribution>>,
    display: Presentation,
    /// Nothing until they were listed once.
    agents: Option<Vec<AgentInfo>>,
    branch: Option<(Instant, PathBuf, Option<String>)>,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            commands: Vec::new(),
            // Ahead of a client that was told of none, so an empty list is told too.
            replaced: 1,
            adornments: Vec::new(),
            widgets: None,
            statuses: Vec::new(),
            display: Presentation::default(),
            agents: None,
            branch: None,
        }
    }
}

/// Which replacement of the commands a client was last told of. A new one has been told
/// of none.
#[derive(Default)]
pub(super) struct Told(u64);

impl Surfaces {
    /// Take up what the host says the session's plugins are now. What it cannot say is
    /// left as it was.
    pub(super) fn refresh(&self, host: &FrontendHost, session: &Arc<dyn SessionHandle>) {
        let Some(surfaces) = host.surfaces() else {
            return;
        };
        let commands = surfaces.slash_commands(session);
        let adornments = surfaces.prompt_adornments(session);
        let statuses = surfaces.statuses(session);
        let widgets = surfaces.widgets(session);
        let display = session.cwd().map(|cwd| surfaces.presentation(&cwd));
        let mut live = self.live();
        if let Some(commands) = commands {
            live.commands = commands;
            live.replaced += 1;
        }
        if let Some(adornments) = adornments {
            live.adornments = adornments;
        }
        live.widgets = widgets;
        if let Some(statuses) = statuses {
            live.statuses = statuses;
        }
        if let Some(display) = display {
            live.display = display;
        }
    }

    /// Take it up again if the session's commands are others by now. A session can load its
    /// plugins again by itself, when a turn ends, and they are new objects each time.
    pub(super) fn catch_up(&self, host: &FrontendHost, session: &Arc<dyn SessionHandle>) {
        let now = host
            .surfaces()
            .and_then(|surfaces| surfaces.slash_commands(session));
        let Some(now) = now else { return };
        let same = {
            let live = self.live();
            live.commands.len() == now.len()
                && live
                    .commands
                    .iter()
                    .zip(&now)
                    .all(|(up, now)| Arc::ptr_eq(up, now))
        };
        if !same {
            self.refresh(host, session);
        }
    }

    pub(super) fn list_agents(&self, agents: Vec<AgentInfo>) {
        self.live().agents = Some(agents);
    }

    /// The command `name` spells, by its own name or an alias.
    pub(super) fn command(&self, name: &str) -> Option<Arc<SlashCommandEntry>> {
        let live = self.live();
        let named = |entry: &&Arc<SlashCommandEntry>| entry.name() == name;
        let aliased = |entry: &&Arc<SlashCommandEntry>| entry.aliases().contains(&name);
        live.commands
            .iter()
            .find(named)
            .or_else(|| live.commands.iter().find(aliased))
            .cloned()
    }

    pub(super) fn docs(&self) -> Vec<CommandDoc> {
        let commands = self.live().commands.clone();
        commands.iter().map(|command| command.doc()).collect()
    }

    /// What a surface shows around the conversation, as it is now. The commands are left
    /// out unless they were replaced since `told`, which is what the caller has of them. What
    /// widgets show is asked for only when it is `widgets_seen`.
    pub(super) fn read(
        &self,
        session: &Arc<dyn SessionHandle>,
        told: &mut Told,
        widgets_seen: bool,
    ) -> State {
        let activity = session.activity();
        let jobs = session
            .background()
            .map(|background| background.active_ids())
            .unwrap_or_default();
        let ports = session
            .background()
            .map(|background| background.served_ports())
            .unwrap_or_default();
        let load = session.agent_load();
        let model =
            ModelState::new(session.model(), session.reasoning()).with_main(session.main_model());
        // A path that is not UTF-8 cannot be told, and would keep the rest from being.
        let cwd = session.cwd().filter(|cwd| cwd.to_str().is_some());
        let sandbox = session.sandbox().filter(writable);
        let read_denied = session
            .read_denied()
            .filter(|denied| denied.iter().all(|path| path.to_str().is_some()));
        let phase = match (activity.ended, activity.busy) {
            (true, _) => Phase::Ended,
            (false, true) => Phase::Working,
            (false, false) => Phase::Idle,
        };
        let (branch, display, agents, commands, statuses, adornments, widgets) = {
            let mut live = self.live();
            (
                cwd.as_deref().and_then(|cwd| live.branch(cwd)),
                live.display.clone(),
                live.agents.clone(),
                (live.replaced != told.0).then(|| {
                    told.0 = live.replaced;
                    live.commands.clone()
                }),
                live.statuses.clone(),
                live.adornments.clone(),
                live.widgets.clone().filter(|_| widgets_seen),
            )
        };
        // Plugins draw after the lock is let go: one may ask what holds it.
        let status = statuses
            .iter()
            .find_map(|contribution| contribution.status().filter(|status| !status.is_empty()));
        let shown_cwd = cwd.as_deref().map(|cwd| cwd.display().to_string());
        let env = PromptAdornmentEnv::new(shown_cwd.as_deref().unwrap_or_default(), &model.name)
            .with_effort(model.reasoning.effort.as_deref())
            .with_busy(activity.busy)
            .with_turn_ms(activity.turn_ms)
            .with_background_jobs(jobs.len())
            .with_agents(load.running + load.queued)
            .with_workflow(activity.workflow.as_ref());
        let adornments = adornments
            .iter()
            .filter_map(|adornment| {
                adornment.shown(&**session);
                let spans = adornment.render(&env).filter(|spans| !spans.is_empty())?;
                let (id, slot) = (adornment.id(), adornment.slot());
                Some(
                    Adornment::new(id, slot, adornment.order(), spans)
                        .with_waits(adornment.waits()),
                )
            })
            .collect();
        State::default()
            .with_session(Some(
                SessionState::new(session.id())
                    .with_cwd(cwd)
                    .with_title(session.title())
                    .with_branch(branch)
                    .with_read_denied(read_denied),
            ))
            .with_activity(Some(
                ActivityState::new(phase, activity.last.as_deref().map(TurnEnd::from))
                    .with_turn_started_at_ms(activity.turn_started_at_ms)
                    .with_workflow(activity.workflow)
                    .with_standing(Some(session.standing())),
            ))
            .with_guard(Some(GuardState::new(sandbox, session.approval_report())))
            // A session answers this at once. One that had to wait would hold up the rest.
            .with_permissions(session.permissions().now_or_never().and_then(Result::ok))
            .with_model(Some(model))
            .with_jobs(Some(jobs))
            .with_ports(Some(ports))
            .with_agents(agents.map(|list| AgentsState::new(load, list)))
            .with_display(Some(display))
            .with_commands(commands.map(|commands| {
                commands
                    .iter()
                    .map(|command| {
                        let (stops, echoed) = (command.cancellable(), command.echoed());
                        SlashState::new(command.doc(), command.activity(), stops, echoed)
                            .with_opens(command.opens())
                    })
                    .collect()
            }))
            .with_prompt(Some(PromptState::new(status, adornments)))
            .with_widgets(Some(
                widgets.map_or_else(Vec::new, |widgets| widgets.shown(session)),
            ))
    }

    fn live(&self) -> MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Live {
    fn branch(&mut self, cwd: &Path) -> Option<String> {
        if let Some((read, at, branch)) = &self.branch
            && at == cwd
            && read.elapsed() < BRANCH_TRUSTED
        {
            return branch.clone();
        }
        let branch = branch_at(cwd);
        self.branch = Some((Instant::now(), cwd.to_owned(), branch.clone()));
        branch
    }
}

/// Whether every path in `posture` can be written as JSON.
fn writable(posture: &SandboxPosture) -> bool {
    posture
        .workspace
        .iter()
        .chain(&posture.writable_paths)
        .chain(&posture.protected_paths)
        .all(|path| path.to_str().is_some())
}

/// `state` as a client may be told it: `clean` goes over every text that a person, a
/// model, or a plugin wrote. A name, an ID, and a path stay as they are, as they do in the
/// events, since a client goes by them. The title is clean already.
pub(super) fn redacted(mut state: State, clean: impl Fn(&str) -> String) -> State {
    let clean = &clean;
    if let Some(session) = &mut state.session {
        session.title = session.title.as_deref().map(clean);
    }
    if let Some(agents) = &mut state.agents {
        let list = std::mem::take(&mut agents.list);
        let list = list.into_iter().map(|agent| redacted_agent(agent, clean));
        agents.list = list.collect();
    }
    if let Some(permissions) = &mut state.permissions {
        let entries = permissions
            .entries
            .iter_mut()
            .map(|entry| &mut entry.pattern);
        for glob in entries.chain(&mut permissions.answers) {
            glob.pattern = clean(&glob.pattern);
        }
    }
    let last = state.activity.as_mut().and_then(|it| it.last_turn.as_mut());
    if let Some(stopped_by) = last.and_then(|turn| turn.stopped_by.as_mut()) {
        stopped_by.reason = clean(&stopped_by.reason);
        stopped_by.hint = stopped_by.hint.as_deref().map(clean);
    }
    if let Some(prompt) = &mut state.prompt {
        prompt.status = prompt.status.as_deref().map(clean);
        for span in prompt.adornments.iter_mut().flat_map(|it| &mut it.spans) {
            span.text = clean(&span.text);
        }
        for waits in prompt.adornments.iter_mut().flat_map(|it| &mut it.waits) {
            waits.says = clean(&waits.says);
        }
    }
    let widgets = state.widgets.iter_mut().flatten();
    for text in widgets.flat_map(ShownWidget::texts_mut) {
        *text = clean(text);
    }
    for command in state.commands.iter_mut().flatten() {
        redact_doc(&mut command.doc, clean);
    }
    state
}

/// The help of a command can be a skill's own description, which anyone may have written.
fn redact_doc(doc: &mut CommandDoc, clean: &impl Fn(&str) -> String) {
    for text in [&mut doc.usage, &mut doc.summary, &mut doc.details] {
        *text = clean(text);
    }
    for doc in &mut doc.subcommands {
        redact_doc(doc, clean);
    }
    let Some(section) = &mut doc.section else {
        return;
    };
    for text in [&mut section.about, &mut section.empty] {
        *text = clean(text);
    }
    for entry in &mut section.entries {
        let facts = entry.facts.iter_mut().map(|(_, says)| says);
        for text in facts.chain([&mut entry.summary, &mut entry.text]) {
            *text = clean(text);
        }
    }
}

/// The same for one agent. Its label is clean before it is kept.
pub(super) fn redacted_agent(mut agent: AgentInfo, clean: impl Fn(&str) -> String) -> AgentInfo {
    agent.task = clean(&agent.task);
    agent.reason = agent.reason.as_deref().map(&clean);
    agent.activity = agent.activity.as_deref().map(&clean);
    agent
}

/// The branch the working tree that holds `dir` is on, or `None` outside one and with
/// a detached head.
///
/// Read out of the git directory rather than by running git, since it is read often. A
/// worktree's `.git` is a file that names the directory its `HEAD` is in.
pub(crate) fn branch_at(dir: &Path) -> Option<String> {
    // A chat has none, also when the home folder is a repository.
    if dir.parent().is_some_and(|chats| chats.ends_with(CHATS_DIR)) {
        return None;
    }
    let (root, dot) = dir
        .ancestors()
        .map(|at| (at, at.join(".git")))
        .find(|(_, dot)| dot.exists())?;
    let git = if dot.is_dir() {
        dot
    } else {
        let pointer = std::fs::read_to_string(&dot).ok()?;
        root.join(pointer.strip_prefix("gitdir:")?.trim())
    };
    let head = std::fs::read_to_string(git.join("HEAD")).ok()?;
    head.trim()
        .strip_prefix("ref: refs/heads/")
        .map(ToOwned::to_owned)
}

#[cfg(test)]
mod tests;

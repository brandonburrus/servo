//! `/handoff`: a first message for a fresh session, an agent, or a workflow, which the model
//! writes and the person edits before anything gets it.

use std::ops::Range;
use std::sync::Arc;

use servo_agent_plugin_sdk::handoff::{starts_agent, starts_workflow};
use servo_agent_plugin_sdk::{
    Completion, CreateOpts, EndReason, Error, FrontendServices as _, HelpEntry, Input, ModelOffers,
    PermissionMode, PickItem, ReasoningEffort, Result, SessionHandle, Warning, joined,
};
use tokio::sync::oneshot;

use super::Shared;
use crate::app::modal::Shown;
use crate::commands;
use crate::frontend::attaching::read_named;
use crate::frontend::route;
use crate::handoff::{Choices, From, Screen, Target, keyed_in};
use crate::input::Draft;
use crate::leaving::Going;
use crate::seen;

/// What sending the message came to.
enum Sent {
    Done,
    /// The person went back to it.
    Back,
}

/// What the person typed after `/handoff`, which is all of the message that is their word.
struct Typed<'a> {
    words: &'a str,
    keyed: Vec<Range<usize>>,
}

impl Shared {
    /// The agents and the workflows there are.
    fn takers(&self) -> (Vec<HelpEntry>, Vec<HelpEntry>) {
        let workflows = self.find(commands::WORKFLOWS);
        let workflows = workflows.and_then(|command| command.help_section());
        let workflows = workflows.map(|section| section.entries).unwrap_or_default();
        (crate::agents::start::offered(self), workflows)
    }

    /// What finishes the name of who gets it, after `/handoff`.
    pub(crate) fn handoff_rows(&self, args: &str) -> Vec<Completion> {
        let (agents, workflows) = self.takers();
        let takes = |entry: &HelpEntry| entry.handoff.is_some();
        let fills = |entry: &HelpEntry| {
            let takes = entry.handoff.as_ref();
            takes.is_some_and(|takes| !takes.inputs.is_empty())
        };
        let agents = agents.into_iter().filter(takes);
        let (own, apart): (Vec<_>, Vec<_>) = agents.partition(|it| it.group.is_empty());
        let agent = |it: HelpEntry| Completion::new(format!("@{}", it.name), it.summary);
        let workflows = workflows.into_iter().filter(fills);
        let workflows = workflows.map(|it| Completion::new(format!("/{}", it.name), it.summary));
        let typed = args.trim_start();
        let own = own.into_iter().map(agent);
        let all = own.chain(workflows).chain(apart.into_iter().map(agent));
        all.filter(|row| row.value.starts_with(typed)).collect()
    }

    /// Hand off what `session` does, as `line` says: have its model write the message, and
    /// send that once the person has read it.
    pub(crate) async fn hand_off(
        self: &Arc<Self>,
        line: &str,
        keyed: &[Range<usize>],
        session: &Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let (_, args) = route(line);
        let (agents, workflows) = self.takers();
        let (from, names) = {
            let app = self.app();
            let from = From {
                model: app.model.clone(),
                effort: session.reasoning().effort,
                title: session.title(),
                going: Going {
                    agents: app.live_agents,
                    jobs: app.background_jobs,
                    workflows: usize::from(app.workflow.is_some()),
                    ..Going::default()
                },
            };
            (from, app.names.clone())
        };
        let choices = |offers| {
            let (agents, workflows) = (agents.clone(), workflows.clone());
            Choices::new(&from, offers, agents, workflows, &names)
        };
        // Whom the line names is known before the models are, which can take a moment.
        let named = choices(ModelOffers::default());
        let (to, words) = named.named(args).map_err(Error::Invalid)?;
        let typed = Typed {
            words,
            keyed: keyed_in(line, words, keyed),
        };
        let told = named.told(to);
        let (written, offers) = tokio::join!(session.handoff(words, &told), session.models(false));
        let written = match written {
            Ok(written) => written,
            // Nothing was asked of the model.
            Err(error @ (Error::Busy(_) | Error::Invalid(_))) => return Err(error),
            Err(error) => {
                self.warn(&Warning::new(
                    format!(
                        "The handoff was not written: {error}. You are still in the same session"
                    ),
                    crate::error_hint::hint(&error, "send /handoff again"),
                ));
                return Ok(());
            }
        };
        let choices = choices(offers.unwrap_or_default());
        let screen = {
            let keymap = Arc::clone(&self.app().keymap);
            Screen::new(keymap, from, choices, to, &written, self.height())
        };
        let mut screen = Box::new(screen);
        loop {
            seen::asked();
            let (heard, answer) = oneshot::channel();
            let answer = self.wait_at(Shown::Handoff { screen, heard }, answer).await;
            let Ok((left, draft)) = answer else {
                seen::refused();
                return Ok(());
            };
            let sent = match left.target() {
                Target::Session { model, effort } => {
                    self.begin_with(session, (model, effort), &draft, &typed)
                        .await
                }
                Target::Agent { name, effort } => {
                    let line = starts_agent(&name, effort.as_deref(), &draft.words());
                    let line = format!("/{} {line}", commands::AGENTS);
                    self.starts_an_agent(session, line, &draft).await
                }
                Target::Workflow { name, inputs } => {
                    self.starts_a_workflow(session, &name, inputs, &draft).await
                }
            };
            let problem = match sent {
                Ok(Sent::Done) => return Ok(()),
                Ok(Sent::Back) => None,
                Err(error) => Some(session.redact_text(&error.to_string())),
            };
            screen = Box::new(left.again(draft, problem));
        }
    }

    /// Open a session that begins with `draft`, on the model and the effort that were chosen,
    /// where `session` works and with its permission mode.
    async fn begin_with(
        &self,
        session: &Arc<dyn SessionHandle>,
        (model, effort): (String, Option<String>),
        draft: &Draft,
        typed: &Typed<'_>,
    ) -> Result<Sent> {
        let (input, mentions) = self.app().wire_handoff(draft);
        let mode = session.permissions().await?.mode;
        let mut opts = CreateOpts::none()
            .without_worktree()
            .with_model(model)
            .with_handed_off_from(Some(session.id()));
        opts.cwd = session.cwd();
        opts.open.effort = effort.map(ReasoningEffort::parse).transpose()?;
        let opened = {
            let _opening = super::Raised::new(&self.opening);
            self.host.sessions().create(opts).await?
        };
        let next = Arc::clone(&opened.session);
        self.in_mode(&next, mode).await?;
        let machine = self.app().machine.clone();
        let (input, refused) = read_named(input, &mentions, &*next, machine.as_deref());
        for warning in &refused {
            self.warn(warning);
        }
        self.shows_next(opened).await;
        self.hands(input.typed_as(typed.words).with_keyed(typed.keyed.clone()));
        Ok(Sent::Done)
    }

    /// Have `next`, which was just opened, be in `mode`. It is closed when it can't, since one
    /// that may do more than this session did is no place to go on.
    pub(super) async fn in_mode(
        &self,
        next: &Arc<dyn SessionHandle>,
        mode: PermissionMode,
    ) -> Result<()> {
        if next.permissions().await.map(|report| report.mode).ok() != Some(mode)
            && let Err(error) = next.set_permission_mode(mode).await
        {
            let sessions = self.host.sessions();
            let _ = sessions.close(Arc::clone(next), EndReason::Error).await;
            return Err(error);
        }
        Ok(())
    }

    /// Hold `input` for the session that was opened, as its first message.
    pub(super) fn hands(&self, input: Input) {
        *self
            .handed
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = Some(input);
    }

    /// The first message of the session that a handoff opened.
    pub(crate) fn take_handed(&self) -> Option<Input> {
        self.handed
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take()
    }

    async fn starts_an_agent(
        self: &Arc<Self>,
        session: &Arc<dyn SessionHandle>,
        line: String,
        draft: &Draft,
    ) -> Result<Sent> {
        without_files(draft)?;
        let session = Arc::clone(session);
        let said = crate::agents::start::run(Arc::clone(self), session, line).await?;
        self.app().by_command(|app| app.feedback(said));
        self.ask_for_frame();
        seen::done();
        Ok(Sent::Done)
    }

    async fn starts_a_workflow(
        &self,
        session: &Arc<dyn SessionHandle>,
        name: &str,
        inputs: Vec<String>,
        draft: &Draft,
    ) -> Result<Sent> {
        without_files(draft)?;
        let command = self
            .find(commands::WORKFLOWS)
            .ok_or_else(|| Error::Invalid("there are no workflows here".to_owned()))?;
        let input = match &inputs[..] {
            [only] => only.clone(),
            inputs => {
                let items = inputs.iter().map(PickItem::new).collect();
                match self.pick("The message becomes the input", items).await? {
                    Some(at) => inputs[at].clone(),
                    None => return Ok(Sent::Back),
                }
            }
        };
        let args = starts_workflow(name, &input, &draft.words());
        command.run(&args, self, Arc::clone(session)).await?;
        Ok(Sent::Done)
    }
}

/// An agent and a workflow take words alone.
fn without_files(draft: &Draft) -> Result<()> {
    let files: Vec<String> = draft
        .attachments()
        .iter()
        .map(|file| servo_agent_plugin_sdk::display_safe(file.name()).into_owned())
        .collect();
    match files.is_empty() {
        true => Ok(()),
        false => Err(Error::Invalid(format!(
            "only a new session can take a file, and the message has {}",
            joined(&files)
        ))),
    }
}

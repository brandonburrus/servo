//! `/critic`: an agent on another company's model that looks for problems in the last
//! answer and in the changes of the session.
//!
//! Only the owner starts it. Its definition is built in and in no list, so a model that
//! never hears of it pays nothing for it. See `spec/tech/critic.md`.

mod choice;
mod material;

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::CommandNews;
use servo_agent_plugin_sdk::{
    ChildSpec, CommandActivity, ConfigApplied, Error, FrontendServices, NoticeKind, Result,
    SessionHandle, SlashCommand, SpendLimits,
};

use self::choice::{Offer, Question};
use self::material::Material;
use crate::PLUGIN_ID;
use crate::catalog::discover;
use crate::definition::{Definition, hash};
use crate::settings::critic_model;
use crate::start::{Agents, Options, without_agent};

/// What the definition, the command, and the agent are called.
pub(crate) const CRITIC: &str = "critic";

/// The key that holds the model it asks.
const MODEL_KEY: &str = "critic_model";

/// The most requests it makes. The `budgeting` plugin has to be there to hold it to them.
const MOST_REQUESTS: u64 = 20;

/// Why the model cannot start it.
pub(crate) const ONLY_THE_USER: &str = "only the user can start the critic, with /critic";

const INSTRUCTIONS: &str = "Look for what is wrong with this work before it is relied on. Read \
     the code it touches. Report only problems that would change what someone does next: what \
     breaks, where, and how to check it. Put what blocks the work first. If you find nothing \
     that matters, say so in one line. Don't praise, don't restate the work, and don't suggest \
     style.";

/// What the session's model reads about the critic, which is agent `id`.
fn note(id: &str) -> String {
    format!(
        "The user ran /critic, so agent {id} is looking for problems. It sees the project but not \
         this conversation, and it changes nothing. When its answer arrives, check each point \
         yourself and say which ones you agree with, and why not the others. For changes to \
         files, then ask the user what to fix with `ask-user -t Critic -m`: one choice for each \
         point, with -s in place of -c for those you agree with, and -d for where it is and how \
         it shows. For a plan or an answer, say what you would change and ask in words. Change \
         nothing before the user answers. If it found nothing, say so in one line."
    )
}

/// The definition that is built in.
fn built_in() -> Definition {
    let mut limits = SpendLimits::default();
    limits.requests = Some(MOST_REQUESTS);
    Definition {
        name: CRITIC.to_owned(),
        description: "Looks for problems in a plan or a change.".to_owned(),
        instructions: Some(INSTRUCTIONS.to_owned()),
        model: None,
        effort: None,
        read_only: true,
        worktree: false,
        commands: None,
        skills: Vec::new(),
        limits,
        sha256: hash(INSTRUCTIONS),
        path: std::path::PathBuf::new(),
    }
}

impl Agents {
    /// The critic's definition: the owner's own, or without one what is built in. A
    /// project's is for its own agents and never this one.
    fn critic(&self) -> Definition {
        let own = discover(&self.settings.dirs.of_the_owner());
        own.find(CRITIC).cloned().unwrap_or_else(built_in)
    }

    /// The setup of a critic that `session` starts to do `task` on `model`.
    fn critic_spec(
        &self,
        session: &dyn SessionHandle,
        definition: &Definition,
        model: String,
        task: String,
    ) -> Result<ChildSpec> {
        let options = Options {
            read_only: true,
            ..Options::default()
        };
        let mut setup = self.of(definition, Some(model))?;
        // It reads what is there, and an edit of its own is none it was asked for.
        setup.workspace = servo_agent_plugin_sdk::AgentWorkspace::Given;
        let mut spec = self.placed_below(session, setup, options, task)?;
        spec.commands = without_agent(spec.commands);
        Ok(spec)
    }
}

/// The `/critic` slash command.
pub(crate) struct CriticSlash {
    agents: Arc<Agents>,
}

impl CriticSlash {
    pub(crate) fn new(agents: Arc<Agents>) -> Self {
        Self { agents }
    }

    /// Start a critic, and say so. `None` when the owner chose no model.
    async fn start(
        &self,
        words: &str,
        services: &dyn FrontendServices,
        session: &dyn SessionHandle,
    ) -> Result<Option<String>> {
        self.agents.check_depth(session)?;
        let material = Material::of(session).await?;
        let task = material.task(words).ok_or_else(|| {
            Error::Invalid(
                "there is no answer and no change to look at yet; say what to look at, as in \
                 /critic the plan in PLAN.md"
                    .to_owned(),
            )
        })?;
        let definition = self.agents.critic();
        let (model, chosen) = match self.model(&definition, session).await? {
            Some(model) => (model, false),
            None => match self.ask(services, session).await? {
                Some(model) => (model, true),
                None => return Ok(None),
            },
        };
        let spec = self
            .agents
            .critic_spec(session, &definition, model.clone(), task)?
            .with_brief(material.brief(session));
        let agent = session.start_child(spec).await?;
        let id = agent.info().await.id;
        let line = format!("/{CRITIC} {words}");
        let line = session.redact_text(line.trim_end());
        let (kind, data) = CommandNews::ran(line, material.facts(&model, &id)).event();
        // The critic runs all the same.
        let _ = session.log_event(PLUGIN_ID, &kind, data);
        session.leave_note(&note(&id))?;
        let mut said = format!("Started the critic on {model}, as agent {id}");
        if chosen {
            // Kept once it works, so that a model that cannot be asked is not the answer
            // for good.
            let kept = vec![(vec![MODEL_KEY.to_owned()], model.into())];
            if let Err(error) = session.save_plugin_settings(PLUGIN_ID, kept).await {
                said.push_str(&format!("\n\nThe model was not saved: {}", error.message()));
            }
        }
        for note in agent.start_notes() {
            said.push_str(&format!("\n\n{note}"));
        }
        if let Some(caution) = self.agents.caution(session.agent_load()) {
            said.push_str(&format!("\n\n{caution}"));
        }
        Ok(Some(session.redact_text(&said)))
    }

    /// The model that the owner decided on already, in their own definition or in the config.
    async fn model(
        &self,
        definition: &Definition,
        session: &dyn SessionHandle,
    ) -> Result<Option<String>> {
        if let Some(model) = self.agents.model_of(definition)? {
            return Ok(Some(model));
        }
        // It can have been saved after this plugin was set up.
        let mut settings = session.plugin_settings(PLUGIN_ID).await?;
        let Some(model) = critic_model(settings.remove(MODEL_KEY))? else {
            return Ok(None);
        };
        match self.agents.placed(&model) {
            Some(model) => Ok(Some(model.to_owned())),
            None => Err(Error::Invalid(format!(
                "{PLUGIN_ID}.{MODEL_KEY} is {model}, which has no provider; write it as \
                 provider/model"
            ))),
        }
    }

    /// Have the owner choose a model, and set up a provider for it when they want one more.
    async fn ask(
        &self,
        services: &dyn FrontendServices,
        session: &dyn SessionHandle,
    ) -> Result<Option<String>> {
        let mut added: Option<String> = None;
        loop {
            let offers = session.models(false).await?;
            let current = session.model();
            let question = Question::of(&offers, &current, added.as_deref());
            let Some(reply) = session.ask_owner(question.request()).await? else {
                return Err(Error::Invalid(format!(
                    "nobody was there to choose a model for the critic; set {PLUGIN_ID}.{MODEL_KEY} \
                     to a provider/model"
                )));
            };
            match question.chosen(&reply) {
                Some(Offer::Model(model)) => return Ok(Some(model.clone())),
                Some(Offer::Provider) => {}
                Some(Offer::Cancel) | None => return Ok(None),
            }
            let Some(name) = services.add_provider().await? else {
                continue;
            };
            if let ConfigApplied::AfterTurn = session.apply_config().await? {
                services.done();
                services.notice(
                    NoticeKind::Feedback,
                    &format!("{name} is set up. Run /critic again when this turn is over"),
                );
                return Ok(None);
            }
            added = Some(name);
        }
    }
}

#[async_trait]
impl SlashCommand for CriticSlash {
    fn name(&self) -> &str {
        CRITIC
    }

    fn summary(&self) -> &str {
        "Have another model look for problems in the last answer and in the changes of this \
         session."
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Starting the critic")
    }

    fn usage(&self) -> &str {
        "[what to look at]"
    }

    fn details(&self) -> &str {
        "Starts a read-only agent on a model of another company, which makes other mistakes than \
         the one you work with.\n\n\
         - Without words it looks at the last answer and the changes of this session\n\
         - The first use asks which model to use, and keeps the answer as `agents.critic_model`\n\
         - The critic gets your messages, the last answer, and the changes, and it can read the \
         project. It does not get the rest of the conversation\n\
         - The session's model checks what it says and asks you what to fix. Nothing changes \
         before you answer\n\
         - An agent definition of your own that is called `critic` takes its place"
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        match self.start(args.trim(), services, session.as_ref()).await {
            Ok(Some(said)) => {
                services.done();
                services.notice(NoticeKind::Feedback, &said);
            }
            Ok(None) => {}
            Err(error) => {
                services.notice(NoticeKind::Feedback, &session.redact_text(error.message()));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandActivity, Error, FrontendServices, ModelPick, NoticeKind, Result, SessionHandle,
    SlashCommand,
};

use crate::names;
use crate::turn::running;

/// What it is called.
pub(super) const NAME: &str = "model";

/// `/model`: which model this session asks.
pub(super) struct Model;

#[async_trait]
impl SlashCommand for Model {
    fn name(&self) -> &str {
        NAME
    }

    fn summary(&self) -> &str {
        "Choose the model this session runs"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Loading models").with_argument("Switching to {}")
    }

    fn opens(&self) -> bool {
        true
    }

    fn usage(&self) -> &str {
        "[provider/model]"
    }

    fn details(&self) -> &str {
        "Switches the provider and model this session asks.\n\n\
         - With no argument, a list of every configured provider's models to search and choose from, with their prices and effort levels\n\
         - With a name, switches; a name that does not resolve changes nothing\n\
         - Only between turns, so interrupt a running turn first"
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        // A model change is applied between turns, so asking for one mid-turn would
        // wait for that turn with the screen frozen and the keys unrouted. The
        // command says so instead of hanging: the turn can be interrupted with Esc,
        // and the change then goes through.
        if running(&*session).await {
            services.notice(
                NoticeKind::Feedback,
                "This session is running a turn; interrupt it with Esc, then change the model",
            );
            return Ok(());
        }
        let wanted = match args.trim() {
            "" => return choose(services, &session).await,
            name => name.to_owned(),
        };
        // A model that does not resolve leaves the session on the one it had: the
        // session is the one that decides, so the command asks and reports. The
        // switch can also fail for a reason that has nothing to do with the name,
        // such as the log refusing `model.changed`, so the error is quoted rather
        // than read as a verdict on what was typed.
        match session.set_model(&wanted).await {
            Ok(info) => {
                let names = names::of(services, &*session).await;
                let id = format!("{}/{}", info.provider, info.model);
                services.done();
                services.notice(
                    NoticeKind::Feedback,
                    &format!("The model is now {}", names.text(&id)),
                );
            }
            // As it was typed, which is what has to change.
            Err(error) => not_switched(services, &wanted, &error),
        }
        Ok(())
    }
}

fn not_switched(services: &dyn FrontendServices, wanted: &str, error: &Error) {
    services.notice(
        NoticeKind::Feedback,
        &format!("The model could not be switched to {wanted}: {error}"),
    );
}

/// Let the person choose from every configured provider's models. A session that lists
/// none, or a surface that draws no list, still says which model is in use.
async fn choose(services: &dyn FrontendServices, session: &Arc<dyn SessionHandle>) -> Result<()> {
    let offers = match session.models(false).await {
        Ok(offers) => offers,
        Err(_) => {
            say_the_model(services, &**session).await;
            return Ok(());
        }
    };
    let default = offers.default.clone();
    let picked = match services.pick_model(offers).await {
        Ok(picked) => picked,
        Err(_) => {
            say_the_model(services, &**session).await;
            return Ok(());
        }
    };
    let Some(pick) = picked else {
        return Ok(());
    };
    switch(services, session, &pick, default.as_deref()).await;
    Ok(())
}

/// Have the session ask what was picked, with its effort, and say how that went.
pub(super) async fn switch(
    services: &dyn FrontendServices,
    session: &Arc<dyn SessionHandle>,
    pick: &ModelPick,
    default: Option<&str>,
) {
    // Asked now and not before the list, which can stand open for a while.
    let same = session.model() == pick.model;
    if !same && let Err(error) = session.set_model(&pick.model).await {
        let names = names::of(services, &**session).await;
        not_switched(services, &names.text(&pick.model), &error);
        return;
    }
    let mut problems = Vec::new();
    if session.reasoning().effort != pick.effort
        && let Err(error) = session.set_reasoning(pick.effort.as_deref()).await
    {
        problems.push(format!("its effort could not be set: {error}"));
    }
    let names = names::of(services, &**session).await;
    let mut said = format!(
        "The model is {} {}",
        if same { "still" } else { "now" },
        names.text(&pick.model)
    );
    // What the session says and not what was asked: with the choice left to the model, a
    // default from the config is still sent.
    if let Some(effort) = session.reasoning().effort {
        said.push_str(&format!(", with {effort} effort"));
    }
    if pick.save_default {
        match save_default(services, session, pick, default).await {
            Ok(()) => said.push_str(". New sessions start on it too"),
            Err(error) => problems.push(format!("it could not be saved as the default: {error}")),
        }
    }
    for problem in problems {
        said.push_str(&format!(", but {problem}"));
    }
    services.done();
    services.notice(NoticeKind::Feedback, &said);
}

async fn say_the_model(services: &dyn FrontendServices, session: &dyn SessionHandle) {
    let model = names::of(services, session).await.text(&session.model());
    services.done();
    services.notice(
        NoticeKind::Feedback,
        &match model.is_empty() {
            true => "No model is known for this session".to_owned(),
            false => format!("Model is currently set to {model}"),
        },
    );
}

/// Start new sessions on what was picked. Only what differs is written.
async fn save_default(
    services: &dyn FrontendServices,
    session: &Arc<dyn SessionHandle>,
    pick: &ModelPick,
    default: Option<&str>,
) -> Result<()> {
    let config = services
        .config()
        .ok_or_else(|| Error::Invalid("this surface cannot change the config".to_owned()))?;
    let (provider, model) = pick.model.split_once('/').unwrap_or((&pick.model, ""));
    let key = format!("providers.\"{provider}\".models.\"{model}\".default_reasoning_effort");
    let kept = config.config_get(&key).await?;
    let kept = kept.as_ref().and_then(|kept| kept.as_str());
    match &pick.effort {
        Some(effort) if kept != Some(effort) => {
            config.config_set_for_session(session, &key, effort).await?;
        }
        None if kept.is_some() => {
            config.config_unset_for_session(session, &key).await?;
        }
        _ => {}
    }
    if default != Some(pick.model.as_str()) {
        config
            .config_set_for_session(session, "model.default", &pick.model)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;

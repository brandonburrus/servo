//! `/provider`: the providers that models are asked from.

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandActivity, CommandDoc, ConfiguredProvider, Error, FrontendServices, NoticeKind, PickItem,
    ProviderAdmin, Result, SessionHandle, SlashCommand, Warning,
};

use crate::model;
use crate::names;
use crate::text::{cell, first_word};
use crate::turn::running;

/// What it is called.
pub(super) const NAME: &str = "provider";

/// Every form it takes, for whoever typed another.
const FORMS: &str = "use /provider to list the providers, /provider add to set one up, or \
                     /provider rm <name> or /provider test <name>";

pub(super) struct Provider;

#[async_trait]
impl SlashCommand for Provider {
    fn name(&self) -> &str {
        NAME
    }

    fn usage(&self) -> &str {
        "[add | rm | test]"
    }

    fn summary(&self) -> &str {
        "List the providers, or add, remove, or test one"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Opening providers")
            .with_form("add", "Setting up a provider")
            .with_form("rm", "Removing {}")
            .with_form("test", "Testing {}")
    }

    fn opens(&self) -> bool {
        true
    }

    fn details(&self) -> &str {
        "Shows the providers in your config and where each one's key comes from.\n\n\
         - With no argument, lists them\n\
         - `add` sets one up: pick it, give its key, and choose a model\n\
         - `rm` removes one from your config, and its stored key, after asking\n\
         - `test` asks one for its models, which is free and also checks its key\n\
         - This session has the change at once, unless it is running a turn"
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("add", "Set up a provider").with_details(
                "Checks the key with a request that costs nothing. Nothing is written before the \
                 last step.",
            ),
            CommandDoc::new("rm", "Remove a provider and its stored key").with_usage("<name>"),
            CommandDoc::new("test", "Ask a provider for its models").with_usage("<name>"),
        ]
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let admin = services
            .providers()
            .ok_or_else(|| Error::Invalid("this surface cannot change the providers".to_owned()))?;
        match first_word(args) {
            ("", "") => {
                services.print(&list(&admin.providers().await?));
                services.done();
                Ok(())
            }
            ("add", "") => add(services, &session).await,
            ("rm", name) if is_one_word(name) => remove(services, &*admin, &session, name).await,
            ("test", name) if is_one_word(name) => {
                match admin.test(name).await {
                    Ok(said) => {
                        services.print(&said);
                        services.done();
                    }
                    Err(error) => went_wrong(services, &error),
                }
                Ok(())
            }
            _ => {
                let problem = format!("/provider does not take {}", args.trim());
                services.warn(&Warning::new(problem, FORMS));
                Ok(())
            }
        }
    }
}

/// Say why a change or a test did not go through. The error says what to do about it.
fn went_wrong(services: &dyn FrontendServices, error: &Error) {
    services.warn(&Warning::new(
        error.to_string(),
        "run /provider to see what is set up",
    ));
}

fn is_one_word(name: &str) -> bool {
    name.split_whitespace().count() == 1
}

fn list(providers: &[ConfiguredProvider]) -> String {
    if providers.is_empty() {
        return "No provider is set up yet. `/provider add` sets one up.\n".to_owned();
    }
    let mut text = "| Provider | API | Key | Default model |\n| - | - | - | - |\n".to_owned();
    for provider in providers {
        let _ = writeln!(
            text,
            "| {} | {} | {} | {} |",
            cell(&provider.name),
            cell(&provider.api),
            cell(&provider.key),
            cell(provider.default_model.as_deref().unwrap_or_default()),
        );
    }
    text
}

async fn add(services: &dyn FrontendServices, session: &Arc<dyn SessionHandle>) -> Result<()> {
    let Some(set_up) = services.set_up_provider().await? else {
        return Ok(());
    };
    let added = format!("{} was added", set_up.name);
    if !in_force(services, session, &added).await {
        return Ok(());
    }
    services.done();
    services.notice(NoticeKind::Feedback, &added);
    if let Some(pick) = set_up.model {
        // The setup has written the default itself.
        model::switch(services, session, &pick.with_save_default(false), None).await;
    }
    Ok(())
}

async fn remove(
    services: &dyn FrontendServices,
    admin: &dyn ProviderAdmin,
    session: &Arc<dyn SessionHandle>,
    name: &str,
) -> Result<()> {
    let known = admin.providers().await?;
    let Some(provider) = known.iter().find(|provider| provider.name == name) else {
        let names: Vec<&str> = known.iter().map(|known| known.name.as_str()).collect();
        let hint = match names.is_empty() {
            true => "no provider is set up yet".to_owned(),
            false => format!("the configured ones are {}", names.join(", ")),
        };
        services.warn(&Warning::new(
            format!("provider {name} is not configured"),
            hint,
        ));
        return Ok(());
    };
    let names = names::of(services, &**session).await;
    if session.model().split('/').next() == Some(name) {
        services.warn(&Warning::new(
            format!("this session asks {}", names.text(&session.model())),
            format!("choose another model with /model, then remove {name}"),
        ));
        return Ok(());
    }
    if let Some(model) = &provider.default_model {
        services.warn(&Warning::new(
            format!(
                "new sessions start on {}",
                names.text(&format!("{name}/{model}"))
            ),
            format!("choose another default in /model with Ctrl+S, then remove {name}"),
        ));
        return Ok(());
    }
    let items = vec![
        PickItem::new(format!("Remove {name}"))
            .with_detail("From your config, and its key from the keychain when no other uses it"),
        PickItem::new("Keep it"),
    ];
    if services.pick(&format!("Remove {name}?"), items).await? != Some(0) {
        return Ok(());
    }
    let removed = match admin.remove(name).await {
        Ok(removed) => removed,
        Err(error) => {
            went_wrong(services, &error);
            return Ok(());
        }
    };
    let mut said = format!("{name} was removed from {}", removed.path);
    if let Some(secret) = removed.secret {
        let _ = write!(said, ", and its key {secret} from the keychain");
    }
    if in_force(services, session, &said).await {
        services.done();
        services.notice(NoticeKind::Feedback, &said);
    }
    Ok(())
}

/// Have the session read the config again, or say that it did not after what was `done`,
/// which stands either way.
async fn in_force(
    services: &dyn FrontendServices,
    session: &Arc<dyn SessionHandle>,
    done: &str,
) -> bool {
    let problem = match running(&**session).await {
        true => "this session is running a turn".to_owned(),
        false => match session.reload().await {
            Ok(_) => return true,
            Err(error) => error.to_string(),
        },
    };
    services.done();
    services.warn(&Warning::new(
        format!("{done}, but this session does not know yet: {problem}"),
        "run /reload once it can",
    ));
    false
}

#[cfg(test)]
mod tests;

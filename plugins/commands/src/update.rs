//! `/update`: installs a newer Servo, or has that done without being asked.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandActivity, CommandDoc, Completion, Error, FrontendServices, NoticeKind, Result,
    SessionHandle, SlashCommand, UpdateAdmin, UpdateCheck, Warning,
};

use crate::text::first_word;

pub(crate) const NAME: &str = "update";

/// Every form `/update` takes, for whoever typed another.
const FORMS: &str = "use /update to install the newest version, or /update auto [on|off] to have \
                     that done without asking";

/// What each word after `auto` does.
const WORDS: [(&str, &str); 2] = [
    ("on", "Install new versions without asking"),
    ("off", "Only say when there is a new version"),
];

pub(super) struct Update;

#[async_trait]
impl SlashCommand for Update {
    fn name(&self) -> &str {
        NAME
    }

    fn usage(&self) -> &str {
        "[auto [on | off]]"
    }

    fn summary(&self) -> &str {
        "Install the newest version of Servo, or turn automatic updates on or off"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Updating Servo").with_form("auto", "Saving the setting")
    }

    fn details(&self) -> &str {
        "Installs the newest release of Servo in place of the one you run.\n\n\
         - Every open session moves to the new version the next time it is idle, so nothing that runs is interrupted\n\
         - Never installs a release candidate\n\
         - Replaces only a Servo that came from a release, and names what to run for any other\n\
         - A failed or cancelled update leaves the installed version as it was"
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("auto", "Show, or turn on or off, automatic updates")
                .with_usage("[on | off]")
                .with_details(
                    "When they are on, Servo looks for a new version once a day, when a terminal \
                     starts, and installs it. They are off by default.",
                ),
        ]
    }

    /// The new version is put in place in one step, after which nothing is waited for.
    fn cancellable(&self) -> bool {
        true
    }

    async fn completions(
        &self,
        args: &str,
        _services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Vec<Completion> {
        let typed = args.trim_start().to_lowercase();
        let Some(word) = typed.strip_prefix("auto ") else {
            return match "auto".starts_with(typed.trim_end()) {
                true => vec![Completion::new("auto", "Automatic updates")],
                false => Vec::new(),
            };
        };
        WORDS
            .iter()
            .filter(|(name, _)| name.starts_with(word.trim()))
            .map(|(name, does)| Completion::new(format!("auto {name}"), *does))
            .collect()
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let admin = services
            .updates()
            .ok_or_else(|| Error::Invalid("this surface cannot update Servo".to_owned()))?;
        match first_word(args) {
            ("", "") => update(services, &*admin).await,
            ("auto", "") => show(services, &*admin).await,
            ("auto", "on") => turn_on(services, &*admin).await,
            ("auto", "off") => {
                admin.set_auto(false).await?;
                say(
                    services,
                    "Automatic updates are off. Install a new version with /update",
                );
                Ok(())
            }
            _ => {
                let problem = format!("/update does not take {}", args.trim());
                services.warn(&Warning::new(problem, FORMS));
                Ok(())
            }
        }
    }
}

/// Say what came of a command that did what was asked.
fn say(services: &dyn FrontendServices, said: &str) {
    services.done();
    services.notice(NoticeKind::Feedback, said);
}

async fn update(services: &dyn FrontendServices, admin: &dyn UpdateAdmin) -> Result<()> {
    services.progress(NoticeKind::Feedback, "Looking for a new version");
    match admin.check().await? {
        UpdateCheck::Newer { current, latest } => {
            services.progress(NoticeKind::Feedback, &format!("Downloading Servo {latest}"));
            admin.install(&latest).await?;
            let what_now = match admin.sessions_move() {
                true => "This session moves to it the next time it is idle",
                false => "Start servo again to use it",
            };
            say(
                services,
                &format!("Updated Servo {current} to {latest}. {what_now}"),
            );
        }
        UpdateCheck::Current(why) => say(services, &why),
        // Nothing was installed, so what was sent behind this does not go on.
        UpdateCheck::ByHand(how) => services.notice(NoticeKind::Feedback, &how),
        _ => services.notice(NoticeKind::Feedback, "There is nothing to install"),
    }
    Ok(())
}

async fn show(services: &dyn FrontendServices, admin: &dyn UpdateAdmin) -> Result<()> {
    let auto = admin.auto().await?;
    if let Some(cannot) = auto.cannot {
        services.warn(&cannot);
        return Ok(());
    }
    say(
        services,
        match auto.on {
            true => "Automatic updates are on. Turn them off with /update auto off",
            false => "Automatic updates are off. Turn them on with /update auto on",
        },
    );
    Ok(())
}

async fn turn_on(services: &dyn FrontendServices, admin: &dyn UpdateAdmin) -> Result<()> {
    if let Some(cannot) = admin.auto().await?.cannot {
        services.warn(&cannot);
        return Ok(());
    }
    admin.set_auto(true).await?;
    say(
        services,
        "Automatic updates are on. Servo looks for a new version once a day, when a terminal \
         starts, and installs it",
    );
    Ok(())
}

#[cfg(test)]
mod tests;

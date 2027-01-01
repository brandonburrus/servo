//! `/compact`: summarize older context on request, and turn doing it automatically
//! on or off.

use servo_agent_plugin_sdk::CHANGED_NOTHING;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandActivity, CommandDoc, ConfigScope, Error, FrontendServices, NoticeKind, Result,
    SessionHandle, SettingChange, SettingEdit, SlashCommand, Warning,
};

use crate::ID;
use crate::activity::{Activity, RUNNING};
use crate::auto_setting::AutoSetting;
use crate::compact::{Outcome, Run, Trigger, compact};
use crate::settings::Settings;
use crate::strategy::{Choice, Strategy};

/// What the words after `/compact` ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asked {
    /// Compact now, with this strategy or the configured one.
    Now(Option<Strategy>),
    /// Turn automatic compaction on or off in a config file.
    Auto { on: bool, scope: ConfigScope },
}

const USAGE: &str = "[full | messages | auto [on|off] [-g|--global]]";

fn parse(args: &str) -> Result<Asked> {
    let refused = || Error::Invalid(format!("usage: /compact {USAGE}"));
    let mut words = args.split_whitespace();
    let asked = match words.next() {
        None => Asked::Now(None),
        Some("full") => Asked::Now(Some(Strategy::FullWindow)),
        Some("messages") => Asked::Now(Some(Strategy::PerMessage)),
        Some("auto") => {
            let (mut on, mut scope) = (None, None);
            for word in words.by_ref() {
                let repeated = match word {
                    "on" => on.replace(true).is_some(),
                    "off" => on.replace(false).is_some(),
                    "-g" | "--global" => scope.replace(ConfigScope::User).is_some(),
                    _ => true,
                };
                if repeated {
                    return Err(refused());
                }
            }
            Asked::Auto {
                on: on.unwrap_or(true),
                scope: scope.unwrap_or(ConfigScope::Project),
            }
        }
        Some(_) => return Err(refused()),
    };
    match words.next() {
        None => Ok(asked),
        Some(_) => Err(refused()),
    }
}

/// The `/compact` slash command.
#[derive(Clone, Debug)]
pub(crate) struct Compact {
    pub(crate) settings: Settings,
    pub(crate) auto: Arc<AutoSetting>,
    pub(crate) activity: Activity,
}

impl Compact {
    async fn now(
        &self,
        strategy: Option<Strategy>,
        services: &dyn FrontendServices,
        session: &dyn SessionHandle,
    ) {
        let run = Run {
            trigger: Trigger::Manual,
            choice: strategy.map_or_else(|| self.settings.choice(), Choice::Named),
            // The person is watching and can cancel, so nothing else gives up for
            // them.
            deadline: None,
            activity: &self.activity,
            started: &|| services.progress(NoticeKind::Compaction, RUNNING),
            finished: &|done| services.notice(NoticeKind::Compaction, &done.describe()),
        };
        let warning = match compact(session, run).await {
            Ok(Outcome::Compacted(_)) => return,
            // What was asked was not done, which a notice does not say.
            Ok(blocked @ Outcome::Blocked { .. }) => Warning::new(
                blocked.describe(),
                "check the pre_compaction hook named in the reason, then retry /compact",
            ),
            Ok(outcome) => {
                services.notice(NoticeKind::Compaction, &outcome.describe());
                return;
            }
            Err(reason) => Warning::new(
                format!("compaction failed and {CHANGED_NOTHING}{reason}"),
                "check the summarizer or pre_compaction hook named in the reason, then retry \
                 /compact",
            ),
        };
        services.warn(&warning);
        // The person has been told. This is so that `/inspect` can still say why later, and
        // a log that cannot be written is reported by the session itself.
        let _ = session.log_warning(ID, &warning).await;
    }

    async fn set_auto(
        &self,
        on: bool,
        scope: ConfigScope,
        services: &dyn FrontendServices,
    ) -> Result<()> {
        let plugins = services.plugins().ok_or_else(|| {
            Error::Invalid("this surface cannot change plugin settings".to_owned())
        })?;
        let edit = SettingEdit::new(
            ID,
            vec!["auto".to_owned()],
            SettingChange::Set(on.into()),
            scope,
        );
        let report = plugins.edit_plugin_setting(&edit).await?;
        let outranked = self.auto.wrote(scope, &report.file, on);
        let word = |on| if on { "on" } else { "off" };
        let file = report.file.display();
        let mut said = if report.changed {
            format!("Automatic compaction is set to {} in {file}.", word(on))
        } else {
            format!("Automatic compaction was already {} in {file}.", word(on))
        };
        match outranked {
            Some(winner) => said.push_str(&format!(
                " It stays {} in this session, because {winner} sets it too and wins.",
                word(!on)
            )),
            None if on => said.push_str(&format!(
                " From the next turn, Servo compacts before a turn once the context reaches {}% \
                 of the model's window.",
                self.settings.auto_threshold_percent
            )),
            None => {}
        }
        if report.changed && scope == ConfigScope::Project {
            said.push_str(
                "\n\nThe project's config changed, so its trust has to be renewed: Servo asks the \
                 next time it starts, and `/reload` is refused until then. `servo trust grant` in \
                 the project renews it now.",
            );
        }
        services.done();
        services.notice(NoticeKind::Feedback, &said);
        Ok(())
    }
}

#[async_trait]
impl SlashCommand for Compact {
    fn name(&self) -> &str {
        "compact"
    }

    fn summary(&self) -> &str {
        "Summarize older work to free the model's context window"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Summarizing older work").with_form("auto", "Saving the setting")
    }

    fn usage(&self) -> &str {
        USAGE
    }

    /// Waiting on the summarizer can take a while, and until it answers nothing has
    /// changed, so dropping the command (which stops the summarizer) is safe.
    fn cancellable(&self) -> bool {
        true
    }

    fn details(&self) -> &str {
        "Summarizes the model's older work to free context.\n\n\
         - Your messages and its final replies are kept word for word\n\
         - When that would not free enough, or with `compaction.strategy` set to `full_window`, everything before the last turn becomes one summary\n\
         - The last turn and pinned messages stay, and the session log keeps every message\n\
         - A failed summarizer changes nothing, and a `pre_compaction` hook can block it\n\
         - `context usage` lists the edits"
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new(
                "full",
                "Fold everything before the last turn into one summary",
            )
            .with_details(
                "Compacts once with the `full_window` strategy, whatever is configured. Your \
                     earlier messages and the model's replies are folded in too, along with any \
                     earlier summaries.",
            ),
            CommandDoc::new("messages", "Summarize only the work between your messages")
                .with_details(
                    "Compacts once with the `per_message` strategy, whatever is configured. Your \
                     messages and the model's final replies are kept, even when that does not \
                     free much.",
                ),
            CommandDoc::new("auto", "Turn automatic compaction on or off")
                .with_usage("[on|off] [-g|--global]")
                .with_details(
                    "Sets `compaction.auto` in the project's `.servo.json`, or in your user \
                     config with `-g`. `on` is the default. It applies from the next turn, with \
                     no reload. Changing the project's config ends its trust: Servo asks again \
                     the next time it starts, and `/reload` is refused until then.",
                ),
        ]
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        match parse(args)? {
            Asked::Now(strategy) => {
                self.now(strategy, services, &*session).await;
                Ok(())
            }
            Asked::Auto { on, scope } => self.set_auto(on, scope, services).await,
        }
    }
}

#[cfg(test)]
mod tests;

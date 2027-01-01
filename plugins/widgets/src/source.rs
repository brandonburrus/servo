//! The slash commands of the widgets that are on.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::json;
use servo_agent_plugin_sdk::{
    CommandActivity, FrontendServices, HelpTopic, NoticeKind, Result, SessionHandle, SlashCommand,
    SlashCommandEntry, SlashCommandOptions, SlashCommandSource,
};

use crate::hub::Hub;
use crate::manifest::Slash;
use crate::page;
use crate::store::On;

pub(crate) struct Commands(pub(crate) Arc<Hub>);

impl SlashCommandSource for Commands {
    fn commands(&self) -> Vec<Arc<SlashCommandEntry>> {
        self.0.commands()
    }
}

/// What tells one command from another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Of {
    widget: String,
    slash: Slash,
    page: Option<String>,
}

/// A command with what it is made from.
pub(crate) type Entry = (Of, Arc<SlashCommandEntry>);

/// The commands of `on`. One that is among `before` stays the same object, by which a surface
/// knows that nothing changed.
pub(crate) fn entries(hub: &Arc<Hub>, on: &[On], before: &[Entry]) -> Vec<Entry> {
    let commands = on.iter().filter_map(|on| {
        Some(Of {
            widget: on.kept.name.clone(),
            slash: on.manifest.command.clone()?,
            page: on.manifest.page.clone(),
        })
    });
    let entries = commands.map(|of| {
        if let Some(same) = before.iter().find(|(before, _)| *before == of) {
            return same.clone();
        }
        let command = WidgetSlash {
            hub: Arc::clone(hub),
            of: of.clone(),
        };
        // Every other command goes before one of a widget.
        let options = SlashCommandOptions::new()
            .topic(HelpTopic::Setup)
            .yielding_last();
        (
            of,
            Arc::new(SlashCommandEntry::new(Arc::new(command), options)),
        )
    });
    entries.collect()
}

struct WidgetSlash {
    hub: Arc<Hub>,
    of: Of,
}

#[async_trait]
impl SlashCommand for WidgetSlash {
    fn name(&self) -> &str {
        &self.of.slash.name
    }

    fn summary(&self) -> &str {
        &self.of.slash.about
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Asking the widget")
    }

    fn opens(&self) -> bool {
        self.of.page.is_some()
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let widget = &self.of.widget;
        let of = session.id();
        let params = json!({"args": args.trim()});
        let asked = self.hub.ask(&of, widget, "slash.run", params);
        let answer = match asked.await {
            Ok(answer) => answer,
            Err(why) => {
                services.notice(NoticeKind::Feedback, &session.redact_text(&why));
                return Ok(());
            }
        };
        if let Some(text) = &answer.text {
            services.notice(NoticeKind::Feedback, &session.redact_text(text));
        }
        if let Some(fill) = &answer.fill {
            services.paste_prompt(&session.redact_text(fill))?;
        } else if let Some(title) = &self.of.page {
            page::show(&self.hub, widget, title, services, &session).await?;
        } else {
            services.done();
        }
        Ok(())
    }
}

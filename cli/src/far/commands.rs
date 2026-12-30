//! The commands of the terminal that would act on this machine in place of the other.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{
    CommandActivity, CommandDoc, FrontendServices, HelpSection, Result, SessionHandle,
    SlashCommand, SlashCommandEntry, SlashCommandOptions, Warning,
};

/// The commands that show or change what is stored on the machine they run on.
const LOCAL: [&str; 4] = ["sessions", "provider", "import", "update"];

/// `commands` for a session on `machine`: those that would mislead there say so.
pub(super) fn of_the_terminal(
    machine: &str,
    commands: Vec<Arc<SlashCommandEntry>>,
) -> Vec<Arc<SlashCommandEntry>> {
    let kept = |entry: Arc<SlashCommandEntry>| {
        if !LOCAL.contains(&entry.name()) {
            return entry;
        }
        let mut options = SlashCommandOptions::new().for_surface();
        if let Some(topic) = entry.doc().topic {
            options = options.topic(topic);
        }
        let refused = Refused {
            command: entry.command(),
            machine: machine.to_owned(),
        };
        Arc::new(SlashCommandEntry::new(Arc::new(refused), options))
    };
    commands.into_iter().map(kept).collect()
}

struct Refused {
    command: Arc<dyn SlashCommand>,
    machine: String,
}

#[async_trait]
impl SlashCommand for Refused {
    fn name(&self) -> &str {
        self.command.name()
    }

    fn aliases(&self) -> Vec<&str> {
        self.command.aliases()
    }

    fn summary(&self) -> &str {
        self.command.summary()
    }

    fn activity(&self) -> CommandActivity {
        self.command.activity()
    }

    fn usage(&self) -> &str {
        self.command.usage()
    }

    fn details(&self) -> &str {
        self.command.details()
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        self.command.subcommands()
    }

    fn help_section(&self) -> Option<HelpSection> {
        self.command.help_section()
    }

    async fn run(
        &self,
        _: &str,
        services: &dyn FrontendServices,
        _: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let (name, machine) = (self.name(), &self.machine);
        services.warn(&Warning::new(
            format!("/{name} cannot reach {machine}, so it did nothing"),
            format!("run servo there: ssh {machine}, then servo"),
        ));
        Ok(())
    }
}

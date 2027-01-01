//! Stand-ins for the commands that act on the session, as far as `/help` and completion
//! read them: this crate depends on the SDK alone, so it cannot link the plugin that has
//! the real ones.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandActivity, CommandDoc, FrontendServices, Result, SessionHandle, SlashCommand,
    SlashCommandEntry,
};

use super::builtins;

struct StandIn {
    name: &'static str,
    alias: Option<&'static str>,
    usage: &'static str,
    subcommands: Vec<CommandDoc>,
}

#[async_trait]
impl SlashCommand for StandIn {
    fn name(&self) -> &str {
        self.name
    }

    fn aliases(&self) -> Vec<&str> {
        self.alias.into_iter().collect()
    }

    fn usage(&self) -> &str {
        self.usage
    }

    fn summary(&self) -> &str {
        "Acts on the session"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        self.subcommands.clone()
    }

    async fn run(
        &self,
        _: &str,
        _: &dyn FrontendServices,
        _: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        Ok(())
    }
}

fn sub(name: &str, usage: &str, aliases: &[&str]) -> CommandDoc {
    CommandDoc::new(name, "Does one thing")
        .with_usage(usage)
        .with_aliases(aliases.iter().map(|alias| (*alias).to_owned()).collect())
}

/// This surface's commands and then the session's, in the order the build registers the
/// two plugins.
pub(crate) fn shipped() -> Vec<Arc<SlashCommandEntry>> {
    let stands_in = |name, alias, usage, subcommands| {
        Arc::new(SlashCommandEntry::ordinary(Arc::new(StandIn {
            name,
            alias,
            usage,
            subcommands,
        })))
    };
    let mut commands = builtins();
    commands.extend([
        stands_in("fork", None, "[turn] [--here]", vec![]),
        stands_in("rename", None, "<name>", vec![]),
        stands_in("model", None, "[provider/model]", vec![]),
        stands_in("inspect", None, "", vec![]),
        stands_in("effort", Some("thinking"), "[level]", vec![]),
        stands_in(
            "plugin",
            None,
            "[command]",
            vec![
                sub("ls", "", &["list"]),
                sub("enable", "<name>", &[]),
                sub("disable", "<name>", &[]),
            ],
        ),
        stands_in(
            "permissions",
            None,
            "[command]",
            vec![
                sub("ls", "", &["list"]),
                sub("all", "", &[]),
                sub("manual", "", &[]),
                sub("forget", "<glob> | --all", &["rm", "remove", "delete"]),
            ],
        ),
        stands_in("sandbox", None, "", vec![]),
        stands_in(
            "storage",
            None,
            "[sessions | trim]",
            vec![
                sub("sessions", "", &[]),
                sub("trim", "[--older-than <days>] [<kind>...]", &[]),
            ],
        ),
        stands_in(
            "config",
            None,
            "[command]",
            vec![
                sub("ls", "", &["list"]),
                sub("get", "<key>", &[]),
                sub("set", "<key> <value>", &[]),
                sub("unset", "<key>", &[]),
            ],
        ),
        stands_in("import", None, "[tool]", vec![]),
        stands_in("reload", None, "", vec![]),
        stands_in(
            "update",
            None,
            "[auto [on | off]]",
            vec![sub("auto", "[on | off]", &[])],
        ),
    ]);
    commands
}

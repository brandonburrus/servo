use servo_agent_plugin_sdk::{
    CommandActivity, PriceTable, PromptAdornment, SlashCommandEntry, StatusContribution,
};

use super::*;
use crate::builtins;
use crate::testing::{Fake, NoManager, Said, does_its_work, named};

struct LiveStatus;

impl StatusContribution for LiveStatus {
    fn id(&self) -> &'static str {
        "waiting"
    }

    fn status(&self) -> Option<String> {
        Some("Testing...".to_owned())
    }
}

struct Rebuilt;

#[async_trait]
impl SlashCommand for Rebuilt {
    fn name(&self) -> &str {
        "rebuilt"
    }

    fn summary(&self) -> &str {
        "built by the reload"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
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

impl PromptAdornment for Rebuilt {
    fn id(&self) -> &str {
        "rebuilt-adornment"
    }

    fn slot(&self) -> servo_agent_plugin_sdk::PromptAdornmentSlot {
        servo_agent_plugin_sdk::PromptAdornmentSlot::AboveLeft
    }

    fn render(
        &self,
        _: &servo_agent_plugin_sdk::PromptAdornmentEnv<'_>,
    ) -> Option<Vec<servo_agent_plugin_sdk::PromptAdornmentSpan>> {
        None
    }
}

/// A host whose session has the plugins a reload just rebuilt.
impl SessionSurfaces for Rebuilt {
    fn slash_commands(&self, _: &Arc<dyn SessionHandle>) -> Option<Vec<Arc<SlashCommandEntry>>> {
        Some(vec![Arc::new(SlashCommandEntry::ordinary(Arc::new(
            Rebuilt,
        )))])
    }

    fn prompt_adornments(
        &self,
        _: &Arc<dyn SessionHandle>,
    ) -> Option<Vec<Arc<dyn PromptAdornment>>> {
        Some(vec![Arc::new(Rebuilt)])
    }

    fn statuses(&self, _: &Arc<dyn SessionHandle>) -> Option<Vec<Arc<dyn StatusContribution>>> {
        Some(vec![Arc::new(LiveStatus)])
    }
}

/// The report is data, so what the reload built is read from the host.
#[tokio::test]
async fn reload_reports_what_it_refreshed_and_replaces_the_slash_commands() {
    let surface = Said::new().with_surfaces(Arc::new(Rebuilt));
    let commands = builtins(PriceTable::default());
    let reload = named(&commands, "reload").expect("`/reload` is a command");
    reload
        .run("", &surface, Fake::ready())
        .await
        .expect("the reload succeeds");
    let said = surface.said();
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(said[0], "Reloaded config, plugins, and the system prompt");
    assert_eq!(
        surface.warned(),
        vec!["the sandbox executor changed from `macos` to `none`"],
        "{said:?}"
    );
    assert!(
        surface
            .replaced()
            .is_some_and(|commands| commands.iter().any(|command| command.name() == "rebuilt")),
        "the refreshed command list is installed"
    );
    assert!(
        surface
            .replaced_statuses()
            .is_some_and(|statuses| statuses.len() == 1 && statuses[0].id() == "waiting"),
        "the refreshed status list is installed"
    );
    assert!(
        surface.replaced_adornments().is_some_and(
            |adornments| adornments.len() == 1 && adornments[0].id() == "rebuilt-adornment"
        ),
        "the refreshed adornments are installed"
    );
}

#[tokio::test]
async fn reload_keeps_what_is_installed_when_the_host_cannot_say() {
    let commands = builtins(PriceTable::default());
    let reload = named(&commands, "reload").expect("`/reload` is a command");
    // A host with no surface data at all, and one that has none for this session.
    for surface in [Said::new(), Said::new().with_surfaces(Arc::new(NoManager))] {
        reload
            .run("", &surface, Fake::ready())
            .await
            .expect("the reload succeeds");
        assert!(surface.said()[0].starts_with("Reloaded"));
        assert!(surface.replaced().is_none());
        assert!(surface.replaced_statuses().is_none());
        assert!(surface.replaced_adornments().is_none());
    }
}

#[tokio::test]
async fn reload_reports_a_failure_and_keeps_the_session_and_rejects_arguments() {
    let surface = Said::new();
    let commands = builtins(PriceTable::default());
    let reload = named(&commands, "reload").expect("`/reload` is a command");
    let error = reload
        .run("", &surface, Fake::reload_failing())
        .await
        .expect_err("the refresh failed");
    assert!(error.to_string().contains("reload failed"), "{error}");
    assert!(
        error.to_string().contains("kept its previous prompt"),
        "{error}"
    );
    assert!(surface.said().is_empty());
    assert!(surface.replaced().is_none());
    let error = reload
        .run("everything", &surface, Fake::ready())
        .await
        .expect_err("arguments are refused");
    assert!(error.to_string().contains("takes no arguments"), "{error}");
}

#[tokio::test]
async fn a_reload_that_was_made_is_work_done() {
    let surface = Said::new();
    assert!(
        does_its_work("reload", "", &surface, Fake::ready()).await,
        "{:?}",
        surface.said()
    );
}

/// It fails with an error, which a surface goes on whatever was said before it.
#[tokio::test]
async fn a_reload_that_failed_is_not_work_done() {
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "reload").expect("a command");
    let surface = Said::new();
    command
        .run("", &surface, Fake::reload_failing())
        .await
        .expect_err("the config cannot be read");
    assert!(!surface.heard_done());
}

use servo_agent_sdk::{
    CreateOpts, EndReason, ListFilter, PluginAdmin, PriceTable, ResumeOpts, SessionSurfaces,
    Sessions,
};

use super::*;
use crate::builtins;
use crate::testing::{Fake, Said, named};

struct PluginManager {
    rows: Vec<PluginListing>,
}

#[async_trait]
impl Sessions for PluginManager {
    async fn create(&self, _: CreateOpts) -> Result<servo_agent_sdk::Opened> {
        Err(Error::Other("this manager opens nothing".into()))
    }

    async fn resume(&self, _: ResumeOpts) -> Result<servo_agent_sdk::Opened> {
        Err(Error::Other("this manager resumes nothing".into()))
    }

    async fn list(&self, _: ListFilter) -> Result<servo_agent_sdk::Listing> {
        Ok(servo_agent_sdk::Listing::default())
    }

    fn models(&self) -> Vec<String> {
        Vec::new()
    }

    async fn close(&self, _: Arc<dyn SessionHandle>, _: EndReason) -> Result<()> {
        Ok(())
    }
    async fn fork(&self, _opts: servo_agent_sdk::ForkOpts) -> Result<servo_agent_sdk::Forked> {
        Err(Error::Invalid("this manager cannot fork".to_owned()))
    }
}

impl SessionSurfaces for PluginManager {}

#[async_trait]
impl PluginAdmin for PluginManager {
    async fn plugins(&self) -> Result<Vec<PluginListing>> {
        Ok(self.rows.clone())
    }

    async fn set_plugin_enabled(&self, name: &str, enabled: bool) -> Result<PluginToggle> {
        let mut row = self
            .rows
            .iter()
            .find(|row| row.id == name)
            .cloned()
            .ok_or_else(|| Error::Invalid(format!("no plugin named `{name}`")))?;
        row.enabled = enabled;
        let apply = row.apply();
        Ok(PluginToggle::new(row, apply)
            .with_config_path(Some("/home/me/.servo/config.json".into()))
            .with_changed(true))
    }

    async fn set_plugin_enabled_for_session(
        &self,
        _: &Arc<dyn SessionHandle>,
        name: &str,
        enabled: bool,
    ) -> Result<PluginToggle> {
        self.set_plugin_enabled(name, enabled).await
    }

    async fn edit_plugin_setting(
        &self,
        _: &servo_agent_sdk::SettingEdit,
    ) -> Result<servo_agent_sdk::SettingEditReport> {
        Err(Error::Invalid(
            "this manager cannot edit plugin settings".into(),
        ))
    }
}

fn plugin_row(id: &str, enabled: bool, contributions: PluginContributionsListing) -> PluginListing {
    PluginListing::new(id.to_owned(), "1.2.3", "a test plugin")
        .with_enabled(enabled)
        .with_contributions(contributions)
}

/// `/plugin` says it takes a command, and its details say which.
#[test]
fn plugin_says_it_takes_a_command_and_explains_which() {
    assert_eq!(Plugin.usage(), "[command]");
    assert!(!Plugin.summary().contains("enable <name>"));
    assert!(
        Plugin.details().contains("`enable` and `disable`"),
        "{}",
        Plugin.details()
    );
}

#[tokio::test]
async fn plugin_lists_contributions_and_toggles_through_the_manager() {
    let contributions = PluginContributionsListing::default()
        .with_commands(vec!["run".into()])
        .with_hooks(vec![servo_agent_sdk::HookListing::new(
            "session.start",
            "normal",
        )])
        .with_prompts(vec![servo_agent_sdk::PluginPromptListing::new("base", 0)])
        .with_slash_commands(vec!["slash".into()])
        .with_prompt_adornments(vec![servo_agent_sdk::PluginAdornmentListing::new(
            "banner",
            servo_agent_sdk::PromptAdornmentSlot::AboveLeft,
            0,
        )])
        .with_statuses(vec![servo_agent_sdk::PluginStatusListing::new(
            "waiting", 3,
        )])
        .with_frontends(vec!["tui".into()])
        .with_secret_stores(vec!["store".into()])
        .with_redactors(vec!["redactor".into()])
        .with_executors(vec!["mode".into()])
        .with_providers(vec!["api".into()])
        .with_context_policies(vec!["policy".into()])
        .with_external_commands(vec!["ext".into()]);
    let manager = Arc::new(PluginManager {
        rows: vec![
            plugin_row("alpha", true, contributions.clone()),
            plugin_row("beta", false, PluginContributionsListing::default()),
        ],
    });
    let surface = Said::plugins(manager);
    let commands = builtins(PriceTable::default());
    let plugin = named(&commands, "plugin").expect("`/plugin` is a command");
    plugin
        .run("", &surface, Fake::ready())
        .await
        .expect("the listing runs");
    let said = surface.said();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].contains("| Plugin | State | Contributions | Applies |"),
        "{}",
        said[0]
    );
    assert!(said[0].contains("`alpha` 1.2.3 | enabled |"), "{}", said[0]);
    assert!(said[0].contains("commands: run"), "{}", said[0]);
    assert!(
        said[0].contains("hooks: session.start (normal)"),
        "{}",
        said[0]
    );
    assert!(said[0].contains("prompts: base (0)"), "{}", said[0]);
    assert!(said[0].contains("slash: slash"), "{}", said[0]);
    assert!(
        said[0].contains("adornments: banner (above-left, 0)"),
        "{}",
        said[0]
    );
    assert!(said[0].contains("statuses: waiting (3)"), "{}", said[0]);
    assert!(said[0].contains("frontends: tui"), "{}", said[0]);
    assert!(said[0].contains("secret stores: store"), "{}", said[0]);
    assert!(said[0].contains("redactors: redactor"), "{}", said[0]);
    assert!(said[0].contains("executors: mode"), "{}", said[0]);
    assert!(said[0].contains("providers: api"), "{}", said[0]);
    assert!(said[0].contains("context policies: policy"), "{}", said[0]);
    assert!(said[0].contains("external: ext"), "{}", said[0]);
    assert!(said[0].contains("next session"), "{}", said[0]);
    assert!(
        said[0].contains("`beta` 1.2.3 | disabled | -"),
        "{}",
        said[0]
    );

    plugin
        .run("disable alpha", &surface, Fake::ready())
        .await
        .expect("the disable runs");
    let said = surface.said();
    assert!(said[1].contains("**Plugin alpha**"), "{}", said[1]);
    assert!(said[1].contains("disabled"), "{}", said[1]);
    assert!(
        said[1].contains("Config: wrote /home/me/.servo/config.json"),
        "{}",
        said[1]
    );
    assert!(said[1].contains("next session"), "{}", said[1]);

    plugin
        .run("enable beta", &surface, Fake::ready())
        .await
        .expect("the enable runs");
    let said = surface.said();
    assert!(said[2].contains("enabled"), "{}", said[2]);
    assert!(said[2].contains("Run /reload"), "{}", said[2]);
}

/// F105/S377: `list` is `ls` spelled the other way, so it prints the same table.
#[tokio::test]
async fn plugin_list_prints_what_plugin_ls_prints() {
    let manager = Arc::new(PluginManager {
        rows: vec![plugin_row(
            "alpha",
            true,
            PluginContributionsListing::default(),
        )],
    });
    let commands = builtins(PriceTable::default());
    let plugin = named(&commands, "plugin").expect("`/plugin` is a command");
    let mut said = Vec::new();
    for args in ["", "ls", "list"] {
        let surface = Said::plugins(manager.clone());
        plugin
            .run(args, &surface, Fake::ready())
            .await
            .expect("the listing runs");
        said.push(surface.said());
    }
    assert!(said[0][0].contains("`alpha` 1.2.3 | enabled |"), "{said:?}");
    assert_eq!(said[1], said[0], "`ls` is the bare command");
    assert_eq!(said[2], said[0], "`list` is `ls`");
}

#[tokio::test]
async fn plugin_refuses_bad_usage_and_an_unknown_plugin() {
    let surface = Said::plugins(Arc::new(PluginManager { rows: Vec::new() }));
    let commands = builtins(PriceTable::default());
    let plugin = named(&commands, "plugin").expect("`/plugin` is a command");
    let error = plugin
        .run("bogus", &surface, Fake::ready())
        .await
        .expect_err("bad usage");
    assert!(error.to_string().contains("usage: /plugin"), "{error}");
    assert!(error.to_string().contains("(or list)"), "{error}");
    let error = plugin
        .run("enable missing", &surface, Fake::ready())
        .await
        .expect_err("unknown plugin");
    assert!(
        error.to_string().contains("no plugin named `missing`"),
        "{error}"
    );
}

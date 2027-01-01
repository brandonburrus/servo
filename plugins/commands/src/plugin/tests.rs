use servo_agent_plugin_sdk::packages::PackageAdmin;
use servo_agent_plugin_sdk::{
    CreateOpts, EndReason, ListFilter, PageAnswer, PluginAdmin, PluginToggle, PriceTable,
    ResumeOpts, SessionSurfaces, Sessions,
};

use super::*;
use crate::builtins;
use crate::testing::{Fake, Said, named};

#[derive(Default)]
pub(super) struct PluginManager {
    pub(super) rows: Vec<PluginListing>,
    pub(super) packages: Option<Arc<dyn PackageAdmin>>,
}

#[async_trait]
impl Sessions for PluginManager {
    async fn create(&self, _: CreateOpts) -> Result<servo_agent_plugin_sdk::Opened> {
        Err(Error::Other("this manager opens nothing".into()))
    }

    async fn resume(&self, _: ResumeOpts) -> Result<servo_agent_plugin_sdk::Opened> {
        Err(Error::Other("this manager resumes nothing".into()))
    }

    async fn list(&self, _: ListFilter) -> Result<servo_agent_plugin_sdk::Listing> {
        Ok(servo_agent_plugin_sdk::Listing::default())
    }

    async fn close(&self, _: Arc<dyn SessionHandle>, _: EndReason) -> Result<()> {
        Ok(())
    }
    async fn fork(
        &self,
        _opts: servo_agent_plugin_sdk::ForkOpts,
    ) -> Result<servo_agent_plugin_sdk::Forked> {
        Err(Error::Invalid("this manager cannot fork".to_owned()))
    }
}

impl SessionSurfaces for PluginManager {}

#[async_trait]
impl PluginAdmin for PluginManager {
    fn packages(&self) -> Option<Arc<dyn PackageAdmin>> {
        self.packages.clone()
    }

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
        if name == "stuck" {
            return Err(Error::Invalid("the file is locked".into()));
        }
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
        _: &servo_agent_plugin_sdk::SettingEdit,
    ) -> Result<servo_agent_plugin_sdk::SettingEditReport> {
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
        .with_hooks(vec![servo_agent_plugin_sdk::HookListing::new(
            "session.start",
            "normal",
        )])
        .with_prompts(vec![servo_agent_plugin_sdk::PluginPromptListing::new(
            "base", 0,
        )])
        .with_slash_commands(vec!["slash".into()])
        .with_prompt_adornments(vec![servo_agent_plugin_sdk::PluginAdornmentListing::new(
            "banner",
            servo_agent_plugin_sdk::PromptAdornmentSlot::AboveLeft,
            0,
        )])
        .with_statuses(vec![servo_agent_plugin_sdk::PluginStatusListing::new(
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
        ..PluginManager::default()
    });
    let surface = Said::plugins(manager);
    let commands = builtins(PriceTable::default());
    let plugin = named(&commands, "plugin").expect("`/plugin` is a command");
    plugin
        .run("ls", &surface, Fake::ready())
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

    for (line, says) in [
        ("disable alpha", "alpha is off, for your next session"),
        ("enable beta", "beta is on"),
    ] {
        let run = plugin.run(line, &surface, Fake::ready()).await;
        run.expect("it is turned");
        assert_eq!(surface.said().last().unwrap(), says);
    }
}

/// A turn that runs is not in the way: the plugin goes when it ends.
#[tokio::test]
async fn a_plugin_turned_off_during_a_turn_goes_when_it_ends() {
    let row = plugin_row("btw", true, PluginContributionsListing::default());
    let surface = Said::plugins(Arc::new(PluginManager {
        rows: vec![row],
        ..PluginManager::default()
    }));
    let commands = builtins(PriceTable::default());
    let plugin = named(&commands, "plugin").expect("`/plugin` is a command");

    let run = plugin.run("disable btw", &surface, Fake::mid_turn()).await;

    run.expect("it is turned off");
    assert_eq!(surface.said(), ["btw is off, for when this turn ends"]);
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
        ..PluginManager::default()
    });
    let commands = builtins(PriceTable::default());
    let plugin = named(&commands, "plugin").expect("`/plugin` is a command");
    let mut said = Vec::new();
    for args in ["ls", "list"] {
        let surface = Said::plugins(manager.clone());
        plugin
            .run(args, &surface, Fake::ready())
            .await
            .expect("the listing runs");
        said.push(surface.said());
    }
    assert!(said[0][0].contains("`alpha` 1.2.3 | enabled |"), "{said:?}");
    assert_eq!(said[1], said[0], "`list` is `ls`");
}

#[tokio::test]
async fn plugin_refuses_bad_usage_and_an_unknown_plugin() {
    let surface = Said::plugins(Arc::new(PluginManager {
        rows: Vec::new(),
        ..PluginManager::default()
    }));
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

/// `btw` is on, `voice` is off, and `stuck` cannot be written.
async fn page(acts: &[Option<(&str, &str)>], answers: Vec<PageAnswer>) -> Said {
    let row = |id, on| plugin_row(id, on, PluginContributionsListing::default());
    let surface = Said::plugins(Arc::new(PluginManager {
        rows: vec![row("voice", false), row("btw", true), row("stuck", false)],
        ..PluginManager::default()
    }));
    let surface = surface.acting(acts).answering(answers);
    let commands = builtins(PriceTable::default());
    let plugin = named(&commands, "plugin").expect("`/plugin` is a command");
    let run = plugin.run("", &surface, Fake::ready()).await;
    run.expect("the page opens");
    surface
}

#[tokio::test]
async fn turning_a_plugin_on_asks_nothing() {
    let surface = page(&[Some(("turn", "voice"))], Vec::new()).await;

    assert!(surface.asked().is_empty());
    assert_eq!(surface.told(), ["voice is on"]);
    let titles: Vec<String> = surface.shown().into_iter().map(|page| page.title).collect();
    assert_eq!(titles, ["Plugins", "Plugins"], "it is shown anew");
}

#[tokio::test]
async fn turning_a_plugin_off_asks_first_and_starts_on_keeping_it() {
    let off = Some(("turn", "btw"));
    let answers = vec![PageAnswer::Chosen(0), PageAnswer::Chosen(1)];

    let surface = page(&[off, off, off], answers).await;

    let asked = surface.asked();
    assert_eq!(asked.len(), 3);
    assert_eq!(asked[0].title, "Turn off btw?");
    assert_eq!(asked[0].choices[asked[0].start].label, "Keep it on");
    assert_eq!(surface.told(), ["btw is off"], "only the second said so");
}

#[tokio::test]
async fn a_plugin_that_cannot_be_turned_says_why_on_the_page() {
    let acts = [
        Some(("turn", "stuck")),
        Some(("turn", "nowhere")),
        Some(("settings", "voice")),
    ];

    let surface = page(&acts, Vec::new()).await;

    let told = surface.told();
    assert_eq!(told.len(), 1, "a surface without settings opens none");
    assert!(told[0].ends_with("the file is locked"), "{told:?}");
}

use super::*;
use crate::PromptBlock;
use crate::SlashCommand;
use crate::protocol::PromptEnv;
use crate::secrets::SecretsSlot;
#[cfg(feature = "pricing")]
use crate::{PriceTable, Pricing};
use serde::Deserialize;

struct Fixed {
    id: &'static str,
    order: i32,
    text: String,
}

#[async_trait::async_trait]
impl PromptContribution for Fixed {
    fn id(&self) -> &'static str {
        self.id
    }

    fn order(&self) -> i32 {
        self.order
    }

    async fn render(&self, _: &PromptEnv) -> Option<PromptBlock> {
        Some(PromptBlock::new(self.text.clone()))
    }
}

fn block(order: i32, text: &str) -> Arc<dyn PromptContribution> {
    Arc::new(Fixed {
        id: "block",

        order,
        text: text.to_owned(),
    })
}

#[derive(Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    root: String,
    watchers: u32,
}

#[test]
fn absent_settings_parse_as_the_default() {
    let config = PluginConfig::default();
    assert_eq!(config.parse::<Settings>().unwrap(), Settings::default());
}

#[test]
fn settings_parse_into_the_plugins_own_type() {
    let config = PluginConfig::new(
        serde_json::json!({ "root": "/repo", "watchers": 2 })
            .as_object()
            .cloned()
            .unwrap(),
    );
    assert_eq!(
        config.parse::<Settings>().unwrap(),
        Settings {
            root: "/repo".to_owned(),
            watchers: 2
        }
    );
}

#[test]
fn a_key_the_plugin_does_not_know_is_refused() {
    let config = PluginConfig::new(
        serde_json::json!({ "root": "/repo", "watcher": 2 })
            .as_object()
            .cloned()
            .unwrap(),
    );
    let error = config.parse::<Settings>().unwrap_err();
    assert!(
        matches!(&error, Error::Invalid(message) if message.contains("watcher")),
        "{error}"
    );
}

fn object(value: Value) -> Map<String, Value> {
    value.as_object().cloned().expect("a JSON object")
}

fn layer(scope: ConfigScope, file: &str, settings: Value) -> SettingsLayer {
    SettingsLayer {
        scope,
        file: PathBuf::from(file),
        settings: object(settings),
        shared: false,
    }
}

#[test]
fn a_scope_is_named_for_the_word_surfaces_print() {
    assert_eq!(ConfigScope::User.as_str(), "user");
    assert_eq!(ConfigScope::Project.as_str(), "project");
}

#[test]
fn a_config_given_layers_returns_them_nearest_last_beside_the_merged_settings() {
    let user = layer(
        ConfigScope::User,
        "/home/u/.servo/config.json",
        serde_json::json!({ "root": "/user" }),
    );
    let project = layer(
        ConfigScope::Project,
        "/repo/.servo.json",
        serde_json::json!({ "watchers": 2 }),
    );
    let config = PluginConfig::new(object(
        serde_json::json!({ "root": "/user", "watchers": 2 }),
    ))
    .with_extension(vec![user.clone(), project.clone()]);

    assert_eq!(
        config.extension::<Vec<SettingsLayer>>().map(Vec::as_slice),
        Some(&[user, project][..]),
        "the order given is kept"
    );
    assert_eq!(
        config.settings(),
        &object(serde_json::json!({ "root": "/user", "watchers": 2 })),
        "settings stay the merged answer"
    );
}

/// The doc on `layers` is explicit that empty means the host supplied none, not
/// that the plugin has no settings.
#[test]
fn a_config_the_host_gave_no_layers_has_none_but_keeps_its_settings() {
    let config = PluginConfig::new(object(serde_json::json!({ "root": "/repo" })));
    assert!(config.extension::<Vec<SettingsLayer>>().is_none());
    assert_eq!(config.settings().len(), 1);
    assert!(
        PluginConfig::default()
            .extension::<Vec<SettingsLayer>>()
            .is_none()
    );
}

#[test]
fn attaching_layers_again_replaces_the_earlier_ones() {
    let first = layer(ConfigScope::User, "/u.json", serde_json::json!({}));
    let second = layer(ConfigScope::Project, "/p.json", serde_json::json!({}));
    let config = PluginConfig::default()
        .with_extension(vec![first])
        .with_extension(vec![second.clone()]);

    assert_eq!(
        config.extension::<Vec<SettingsLayer>>(),
        Some(&vec![second])
    );
    let cleared = config.with_extension(Vec::<SettingsLayer>::new());
    assert_eq!(cleared.extension::<Vec<SettingsLayer>>(), Some(&Vec::new()));
}

/// A layer is context about where settings came from, not a setting: a plugin
/// that reads none must not be told it was given some.
#[test]
fn layers_do_not_count_as_settings() {
    let config = PluginConfig::default().with_extension(vec![layer(
        ConfigScope::User,
        "/u.json",
        serde_json::json!({ "root": "/repo" }),
    )]);

    config
        .expect_no_settings()
        .expect("no merged settings were given");
    assert_eq!(config.parse::<Settings>().unwrap(), Settings::default());
}

#[test]
fn two_configs_are_equal_only_when_settings_and_layers_both_match() {
    let settings = object(serde_json::json!({ "root": "/repo" }));
    let a = layer(
        ConfigScope::User,
        "/u.json",
        serde_json::json!({ "root": "/repo" }),
    );
    let with = PluginConfig::new(settings.clone()).with_extension(vec![a.clone()]);

    assert_eq!(
        with,
        PluginConfig::new(settings.clone()).with_extension(vec![a])
    );
    assert_ne!(
        with,
        PluginConfig::new(settings.clone()),
        "the same settings without the layers is a different config"
    );
    let elsewhere = layer(
        ConfigScope::Project,
        "/u.json",
        serde_json::json!({ "root": "/repo" }),
    );
    assert_ne!(
        with,
        PluginConfig::new(settings).with_extension(vec![elsewhere]),
        "the same file under another scope is a different layer"
    );
}

/// A store that only names itself: the registry tests never read a value.
struct NamedStore(&'static str);

impl SecretStore for NamedStore {
    fn id(&self) -> &str {
        self.0
    }

    fn get(&self, _: &str) -> Result<Option<crate::secrets::SecretValue>> {
        Ok(None)
    }

    fn set(&self, _: &str, _: &crate::secrets::SecretValue) -> Result<()> {
        Ok(())
    }

    fn remove(&self, _: &str) -> Result<bool> {
        Ok(false)
    }

    fn list(&self) -> Result<Vec<crate::secrets::SecretEntry>> {
        Ok(Vec::new())
    }
}

#[test]
fn a_host_without_a_handle_holds_an_empty_one() {
    assert!(HostContext::new().secrets().store().is_none());
}

#[test]
fn a_host_given_a_handle_shares_it_with_the_plugin_through_config() {
    let slot = SecretsSlot::new();
    let handle = slot.handle();
    let host = HostContext::new().with_secrets(handle.clone());
    let config = PluginConfig::default().with_host(host);
    let kept_by_the_plugin = config.host().secrets();
    assert!(
        kept_by_the_plugin.store().is_none(),
        "nothing is behind the handle while the set registers"
    );

    slot.provide(Some(Arc::new(NamedStore("keychain"))));

    assert_eq!(
        kept_by_the_plugin.store().expect("the host filled it").id(),
        "keychain"
    );
    assert_eq!(
        config.host().secrets().store().expect("same handle").id(),
        "keychain"
    );
}

/// Every config built from the host's context shares the one handle, so what
/// one plugin kept names the same store as what the next plugin kept.
#[test]
fn configs_built_from_one_host_all_see_the_store_the_host_provides() {
    let slot = SecretsSlot::new();
    let handle = slot.handle();
    let host = HostContext::new().with_secrets(handle.clone());
    let first = PluginConfig::default().with_host(host.clone());
    let second = PluginConfig::default().with_host(host);

    slot.provide(Some(Arc::new(NamedStore("keychain"))));

    assert_eq!(first.host().secrets().store().unwrap().id(), "keychain");
    assert_eq!(second.host().secrets().store().unwrap().id(), "keychain");
}

#[test]
fn the_host_reads_the_tags_it_adds() {
    let mut first = Registry::new("core");
    first.prompt(block(0, "base"));
    let mut second = Registry::new("agents_md");
    second.prompt(block(150, "agents"));
    second.prompt(block(200, "skills"));

    let mut contributions = Contributions::default();
    contributions.add(first);
    contributions.add(second);

    let tags: Vec<&str> = contributions
        .prompts()
        .iter()
        .map(RegisteredPrompt::plugin)
        .collect();
    assert_eq!(tags, ["core", "agents_md", "agents_md"]);
    let orders: Vec<i32> = contributions
        .prompts()
        .iter()
        .map(|prompt| prompt.item().order())
        .collect();
    assert_eq!(orders, [0, 150, 200], "registration order is kept");
}

#[test]
fn a_registry_names_the_plugin_registering_into_it() {
    let mut registry = Registry::new("jobs");
    assert_eq!(registry.plugin_id(), "jobs");
    registry.prompt(block(100, "index"));
    assert_eq!(registry.into_contributions().prompts().len(), 1);
}

/// A command whose help changes on every read, so a host that asks twice can be
/// caught disagreeing with itself.
struct Drifting {
    reads: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl Command for Drifting {
    fn spec(&self) -> CommandSpec {
        use std::sync::atomic::Ordering;
        let read = self.reads.fetch_add(1, Ordering::Relaxed);
        CommandSpec::new(format!("cmd{read}"), "does nothing", "help")
    }

    async fn invoke(
        &self,
        _: crate::command::Invocation,
        _: crate::command::CommandIo,
    ) -> Result<i32> {
        Ok(0)
    }
}

#[test]
fn the_spec_is_read_once_and_kept() {
    use std::sync::atomic::Ordering;

    let command = Arc::new(Drifting {
        reads: std::sync::atomic::AtomicUsize::new(0),
    });
    let mut registry = Registry::new("jobs");
    registry.command(command.clone());
    let contributions = registry.into_contributions();
    let registered = &contributions.commands()[0];

    assert_eq!(registered.spec().name, "cmd0");
    assert_eq!(registered.spec().name, "cmd0");
    assert_eq!(
        command.reads.load(Ordering::Relaxed),
        1,
        "the spec is read when the command registers, not on every question"
    );
}

#[test]
fn the_empty_set_is_the_default() {
    assert!(Contributions::default().prompts().is_empty());
}

#[cfg(feature = "pricing")]
#[test]
fn a_host_context_names_nothing_until_it_is_told() {
    let host = HostContext::new();
    assert_eq!(host.cwd(), None);
    assert_eq!(host.project_root(), None);
    assert!(!host.project_trusted(), "no project is trusted by default");
    assert_eq!(host.home(), None);
    assert_eq!(host.servo_home(), None);
    assert!(
        host.extension::<PriceTable>().is_none(),
        "no host metadata unless it was attached"
    );
}

#[cfg(feature = "pricing")]
#[test]
fn a_host_context_hands_a_plugin_the_price_table_it_was_given() {
    let price = Pricing::per_mtok(3.0, 15.0).unwrap();
    let table = PriceTable::new().with_model("anthropic", "sonnet", price.clone());
    let host = HostContext::new().with_extension(table.clone());
    assert_eq!(host.extension::<PriceTable>(), Some(&table));
    assert_eq!(
        host.extension::<PriceTable>()
            .and_then(|table| table.get("anthropic", "sonnet")),
        Some(price)
    );
    assert_ne!(host, HostContext::new(), "the table is part of what it is");
}

#[cfg(feature = "pricing")]
#[test]
fn the_price_table_travels_with_the_plugin_settings() {
    let price = Pricing::per_mtok(0.0, 0.0).unwrap();
    let host =
        HostContext::new().with_extension(PriceTable::new().with_provider("local", price.clone()));
    let config = PluginConfig::default().with_host(host);
    assert_eq!(
        config
            .host()
            .extension::<PriceTable>()
            .and_then(|table| table.get("local", "any")),
        Some(price)
    );
}

#[test]
fn a_host_context_reports_what_it_was_given() {
    let host = HostContext::new()
        .with_cwd("/repo/sub")
        .with_project("/repo", true)
        .with_home("/home/u")
        .with_servo_home("/home/u/.servo");
    assert_eq!(host.cwd(), Some(Path::new("/repo/sub")));
    assert_eq!(host.project_root(), Some(Path::new("/repo")));
    assert!(host.project_trusted());
    assert_eq!(host.home(), Some(Path::new("/home/u")));
    assert_eq!(host.servo_home(), Some(Path::new("/home/u/.servo")));
}

#[test]
fn host_context_approvals_match_plugin_entry_and_exact_digest_only_when_trusted() {
    let hash = Sha256Hex::new("a".repeat(64));
    let other = Sha256Hex::new("b".repeat(64));
    let approval = ProjectApproval::new("mcp", "github", hash.clone());
    assert_eq!(approval.plugin(), "mcp");
    assert_eq!(approval.entry(), "github");
    assert_eq!(approval.definition_sha256(), &hash);

    let host = HostContext::new()
        .with_project("/repo", true)
        .with_approval(approval.clone());
    assert_eq!(host.approvals(), std::slice::from_ref(&approval));
    assert!(host.approves("mcp", "github", &hash));
    assert!(!host.approves("mcp", "github", &other));
    assert!(!host.approves("mcp", "other", &hash));
    assert!(!host.approves("skills", "github", &hash));

    let untrusted = HostContext::new()
        .with_project("/repo", true)
        .with_approvals([approval.clone()])
        .with_project("/repo", false);
    assert!(untrusted.approvals().is_empty());
    assert!(!untrusted.approves("mcp", "github", &hash));

    let moved = HostContext::new()
        .with_project("/one", true)
        .with_approval(approval)
        .with_project("/two", true);
    assert!(moved.approvals().is_empty());
    assert!(!moved.approves("mcp", "github", &hash));
}

#[test]
fn the_host_context_travels_with_the_plugin_settings() {
    let config = PluginConfig::new(
        serde_json::json!({ "root": "/repo" })
            .as_object()
            .cloned()
            .unwrap(),
    )
    .with_host(HostContext::new().with_cwd("/work"));
    assert_eq!(config.host().cwd(), Some(Path::new("/work")));
    assert_eq!(
        config.parse::<Settings>().unwrap().root,
        "/repo",
        "the context is not part of the plugin's own settings"
    );
    assert_eq!(PluginConfig::default().host(), &HostContext::default());
}

#[test]
fn a_warning_is_tagged_with_the_plugin_that_reported_it() {
    let mut first = Registry::new("skills");
    first.warning("skipped `x`", "fix x");
    first.warning("skipped `y`", "fix y");
    let mut second = Registry::new("jobs");
    second.warning("slow disk", "free space");

    let mut contributions = Contributions::default();
    contributions.add(first);
    contributions.add(second);

    let said: Vec<(&str, &str)> = contributions
        .warnings()
        .iter()
        .map(|warning| (warning.plugin.as_str(), warning.warning.message.as_str()))
        .collect();
    assert_eq!(
        said,
        [
            ("skills", "skipped `x`"),
            ("skills", "skipped `y`"),
            ("jobs", "slow disk")
        ],
        "registration order is kept across plugins"
    );
}

#[test]
fn a_set_with_no_warnings_reports_none() {
    assert!(Contributions::default().warnings().is_empty());
}

struct Named(&'static str);

#[async_trait::async_trait]
impl SlashCommand for Named {
    fn name(&self) -> &str {
        self.0
    }

    fn summary(&self) -> &str {
        "does nothing"
    }

    fn activity(&self) -> crate::CommandActivity {
        crate::CommandActivity::new("Testing")
    }

    async fn run(
        &self,
        _: &str,
        _: &dyn crate::FrontendServices,
        _: Arc<dyn crate::SessionHandle>,
    ) -> Result<()> {
        Ok(())
    }
}

#[test]
fn slash_commands_can_be_filtered_out_of_the_set() {
    let mut registry = Registry::new("skills");
    registry.slash_command(Arc::new(Named("keep")));
    registry.slash_command(Arc::new(Named("drop")));
    let mut contributions = registry.into_contributions();

    contributions.retain_slash_commands(|registered| registered.item().name() != "drop");

    let names: Vec<&str> = contributions
        .slash_commands()
        .iter()
        .map(|registered| registered.item().name())
        .collect();
    assert_eq!(names, ["keep"]);
}

#[test]
fn filtering_every_slash_command_leaves_an_empty_set() {
    let mut registry = Registry::new("skills");
    registry.slash_command(Arc::new(Named("only")));
    let mut contributions = registry.into_contributions();
    contributions.retain_slash_commands(|_| false);
    assert!(contributions.slash_commands().is_empty());
}

#[test]
fn a_slash_command_does_not_yield_unless_it_says_so() {
    assert!(!crate::SlashCommandOptions::default().yields());
    assert!(crate::SlashCommandOptions::default().yielding().yields());
}

struct Watches;

#[async_trait::async_trait]
impl TurnStartHook for Watches {
    async fn call(
        &self,
        _: crate::TurnStartInput,
        _: &crate::SessionCtx,
    ) -> Result<crate::TurnStartAnswer> {
        Ok(crate::TurnStartAnswer::Continue)
    }
}

/// What a plugin registers for the sessions below another is kept apart, in order and
/// under the plugin's id, from what every session runs.
#[test]
fn hooks_for_children_are_kept_apart_from_the_ones_every_session_runs() {
    let mut registry = Registry::new("limits");
    registry.hook_turn_start(Arc::new(Watches));
    registry.in_children(|registry| {
        registry.hook_turn_start(Arc::new(Watches));
        registry.hook_turn_start(Arc::new(Watches));
    });
    registry.hook_turn_start(Arc::new(Watches));
    let mut contributions = Contributions::default();
    contributions.add(registry);

    assert_eq!(contributions.hooks().len(), 2);
    assert_eq!(contributions.child_hooks().len(), 2);
    assert!(
        contributions
            .child_hooks()
            .iter()
            .all(|hook| hook.plugin() == "limits")
    );
}

#[test]
fn a_set_keeps_spend_limits_only_when_a_plugin_says_so() {
    let mut contributions = Contributions::default();
    contributions.add(Registry::new("other"));
    assert_eq!(contributions.spend_cap(), None);

    let mut registry = Registry::new("limits");
    registry.limit_spending(SpendCap::default());
    contributions.add(registry);
    assert_eq!(
        contributions.spend_cap(),
        Some(SpendCap::default()),
        "with no limit in the config it still keeps the ones a session is given"
    );
}

#[test]
fn the_variables_of_every_plugin_are_kept_together() {
    let mut contributions = Contributions::default();
    for (plugin, name) in [("a", "A_KEY"), ("b", "B_KEY")] {
        let mut registry = Registry::new(plugin);
        registry.secret_env(name);
        contributions.add(registry);
    }
    assert_eq!(contributions.secret_env(), ["A_KEY", "B_KEY"]);
}

/// A listing names what has a place in it, under the plugin that registered it.
#[test]
fn the_listed_contributions_carry_their_plugin_and_kind() {
    let mut registry = Registry::new("jobs");
    registry.prompt(block(100, "index"));
    registry.slash_command(Arc::new(Named("jobs")));
    registry.hook_turn_start(Arc::new(Watches));
    registry.in_children(|registry| registry.hook_turn_start(Arc::new(Watches)));
    let mut contributions = Contributions::default();
    contributions.add(registry);

    let listed: Vec<(&str, crate::ContributionListing)> = contributions.listed().collect();

    assert!(listed.iter().all(|(plugin, _)| *plugin == "jobs"));
    let mut row = crate::PluginContributionsListing::default();
    for (_, entry) in listed {
        row.push(entry);
    }
    assert_eq!(row.hooks.len(), 1, "a hook for children only is left out");
    assert_eq!(row.prompts[0].order, 100);
    assert_eq!(row.slash_commands, ["jobs"]);
}

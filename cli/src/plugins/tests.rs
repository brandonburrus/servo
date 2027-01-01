use super::*;
use servo_agent_plugin_sdk::{Manifest, ToolBeforeAnswer, ToolBeforeHook, ToolBeforeInput};

fn ids() -> Vec<&'static str> {
    builtins()
        .iter()
        .map(|plugin| match plugin.manifest().id {
            std::borrow::Cow::Borrowed(id) => id,
            std::borrow::Cow::Owned(id) => panic!("`{id}` is not spelled in this build"),
        })
        .collect()
}

#[test]
fn every_builtin_has_a_usable_unique_id() {
    let ids = ids();
    for id in &ids {
        assert!(Manifest::is_valid_id(id), "`{id}` is not a usable id");
    }
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), ids.len(), "ids are unique: {ids:?}");
}

#[test]
fn the_required_ids_are_what_the_build_installs() {
    for id in REQUIRED {
        assert!(ids().contains(id), "`{id}` is required but not installed");
    }
}

/// The worktree plugin is linked like the other shipped plugins, so its
/// settings are validated and its slash commands registered in every build.
#[test]
fn the_build_links_the_worktree_plugin() {
    assert!(
        ids().contains(&servo_agent_plugin_worktree::ID),
        "{:?}",
        ids()
    );
}

/// The checkpoints plugin is linked like the other shipped plugins, so `/undo`
/// exists and its settings are validated in every build, and it loads right
/// after the worktree plugin whose checkouts it snapshots.
#[test]
fn the_build_links_the_checkpoints_plugin_after_the_worktree_plugin() {
    let ids = ids();
    let worktree = ids
        .iter()
        .position(|id| *id == servo_agent_plugin_worktree::ID)
        .expect("worktree is linked");
    assert_eq!(
        ids.get(worktree + 1),
        Some(&servo_agent_plugin_checkpoints::ID),
        "{ids:?}"
    );
}

/// The jobs plugin is linked like the other shipped plugins, so the `job`
/// command and `/jobs` exist in every build and `jobs.disabled` works.
#[test]
fn the_build_links_the_jobs_plugin() {
    assert!(ids().contains(&servo_agent_plugin_jobs::ID), "{:?}", ids());
}

/// The agents plugin is linked like the other shipped plugins, so the `agent`
/// command and `/agents` exist in every build and `agents.disabled` works.
#[test]
fn the_build_links_the_agents_plugin() {
    assert!(
        ids().contains(&servo_agent_plugin_agents::PLUGIN_ID),
        "{:?}",
        ids()
    );
}

/// The workflows plugin is linked like the other shipped plugins, so `workflow` and
/// `/workflows` exist in every build and `workflows.disabled` works.
#[test]
fn the_build_links_the_workflows_plugin() {
    assert!(
        ids().contains(&servo_agent_plugin_workflows::ID),
        "{:?}",
        ids()
    );
}

/// Voice input is linked like the other shipped plugins, so `/voice` exists in every
/// build and `servo plugin` can switch it off.
#[test]
fn the_build_links_the_voice_plugin() {
    assert!(ids().contains(&servo_agent_plugin_voice::ID), "{:?}", ids());
}

/// The side-question plugin is linked like the other shipped plugins, so
/// Permission mode `auto` needs the reviewer in every build.
#[test]
fn the_build_links_the_reviewer_plugin() {
    assert!(
        ids().contains(&servo_agent_plugin_reviewer::ID),
        "{:?}",
        ids()
    );
}

/// `/btw` exists in every build and `servo plugin` can switch it off.
#[test]
fn the_build_links_the_btw_plugin() {
    assert!(ids().contains(&servo_agent_plugin_btw::ID), "{:?}", ids());
}

/// The session's slash commands are linked like the other shipped plugins, whatever
/// surface is, so `/model` exists in a build that links no terminal. They load right
/// after the terminal, whose completions put the two sets in one order.
#[test]
fn the_build_links_the_commands_plugin_after_the_terminal() {
    let ids = ids();
    let commands = ids
        .iter()
        .position(|id| *id == servo_agent_plugin_commands::ID)
        .unwrap_or_else(|| panic!("the plugin is linked: {ids:?}"));
    assert_eq!(ids[commands - 1], "tui", "{ids:?}");
}

/// What the terminal registers is its own, and so is what needs its microphone. Every other
/// command in the build is for the session.
#[test]
fn only_what_needs_the_terminal_is_for_the_surface() {
    let tui = surface("tui", &loaded(&PluginSettings::default())).expect("the surface starts");
    let named = |for_surface: bool| -> Vec<&str> {
        tui.commands
            .iter()
            .filter(|command| command.is_for_surface() == for_surface)
            .map(|command| command.name())
            .collect()
    };
    assert_eq!(
        named(true),
        [
            "voice",
            "new",
            "handoff",
            "sessions",
            "copy",
            "theme",
            "diff",
            "cost",
            "usage",
            "keybinds",
            "changelog",
            "help",
            "detach",
            "quit",
            // These draw what only the terminal can.
            "model",
            "provider",
            "import",
            // This one replaces the program that the terminal runs.
            "update"
        ]
    );
    for name in [
        "fork",
        "rename",
        "effort",
        "reload",
        "config",
        "plugin",
        "permissions",
        "sandbox",
        "inspect",
        "compact",
        "agents",
    ] {
        assert!(named(false).contains(&name), "/{name}: {:?}", named(false));
    }
}

/// Turning the plugin off takes the session's commands away and leaves the terminal's.
#[test]
fn the_sessions_commands_can_be_turned_off() {
    let off = PluginSettings::from([(
        servo_agent_plugin_commands::ID.to_owned(),
        serde_json::json!({ "disabled": true })
            .as_object()
            .cloned()
            .expect("a settings object"),
    )]);
    let tui = surface("tui", &loaded(&off)).expect("the surface starts");
    let has = |name: &str| tui.commands.iter().any(|command| command.name() == name);
    assert!(!has("model") && !has("reload"), "the plugin is off");
    assert!(has("help") && has("quit"), "the terminal keeps its own");
}

#[test]
fn the_static_list_leads_with_core() {
    assert_eq!(ids().first(), Some(&"core"), "core sets the prompt base");
}

/// A frontend is chosen from what the build links, so a surface that is not
/// linked is reported missing rather than silently replaced.
#[test]
fn the_build_selects_the_surfaces_it_links() {
    let set = loaded(&PluginSettings::default());
    let tui = surface("tui", &set).expect("this build links the terminal surface");
    assert_eq!(tui.frontend.id(), "tui");
}

/// A turned-off surface is absent from the loaded set, so the plugin behind it
/// is asked of the static list and named instead of the surface reading missing.
#[test]
fn the_plugin_behind_a_turned_off_surface_is_still_named() {
    let settings = PluginSettings::from([(
        "tui".to_owned(),
        serde_json::from_str(r#"{"disabled": true}"#).expect("a settings object"),
    )]);
    let set = crate::blocking::block_on(PluginSet::load(&builtins(), &settings, REQUIRED, "servo"))
        .expect("the build loads");
    assert!(
        surface("tui", &set).is_none(),
        "a turned-off plugin registers no surface to start"
    );
    assert_eq!(
        owner("tui").expect("the build loads").as_deref(),
        Some("tui"),
        "the plugin that would register it is named"
    );
    assert_eq!(
        owner("nothing"),
        Ok(None),
        "an id no plugin registers is a surface this build does not link"
    );
}

/// A disabled plugin registers nothing, so nothing it contributed is reachable
/// through the surface either: a command that is off is off everywhere.
#[test]
fn a_disabled_plugin_contributes_no_commands_to_a_surface() {
    let on = surface("tui", &loaded(&PluginSettings::default())).expect("the surface starts");
    assert!(
        on.commands.iter().any(|command| command.name() == "model"),
        "a surface has `/model`"
    );
    let off = PluginSettings::from([(
        "tui".to_owned(),
        serde_json::json!({ "disabled": true })
            .as_object()
            .cloned()
            .expect("a settings object"),
    )]);
    assert!(
        surface("tui", &loaded(&off)).is_none(),
        "a disabled surface registers nothing and cannot be started"
    );
}

fn loaded(settings: &PluginSettings) -> PluginSet {
    crate::blocking::block_on(PluginSet::load(&builtins(), settings, REQUIRED, "servo"))
        .expect("the build loads")
}

fn rows_of(settings: &PluginSettings) -> Vec<Row> {
    rows(&loaded(settings))
}

fn row<'a>(rows: &'a [Row], id: &str) -> &'a Row {
    rows.iter()
        .find(|row| row.id == id)
        .unwrap_or_else(|| panic!("`{id}` is not listed: {:?}", ids()))
}

/// Attribution is the whole point of the listing: a contribution belongs to
/// the plugin that registered it, not to whichever plugin happened to load
/// first.
#[test]
fn a_plugin_lists_its_own_contributions() {
    let rows = rows_of(&PluginSettings::default());
    let core = row(&rows, "core");
    assert!(core.enabled);
    assert!(core.required);
    assert_eq!(core.state(), "on (required)");
    assert_eq!(core.prompts, [("base".to_owned(), 0)]);
    assert_eq!(core.commands, ["ask-user", "view-image", "wake", "session"]);
}

#[test]
fn the_table_says_which_column_is_empty() {
    let text = render_table(&rows_of(&PluginSettings::default()));
    assert_eq!(
        text.lines()
            .next()
            .expect("a header")
            .split_whitespace()
            .collect::<Vec<_>>(),
        [
            "ID",
            "VERSION",
            "STATE",
            "COMMANDS",
            "HOOKS",
            "PROMPTS",
            "SLASH",
            "ADORNMENTS",
            "STATUSES",
            "DICTATION",
            "CHANGES",
            "SPENDING",
            "FRONTENDS",
            "STORES",
            "REDACTORS",
            "PROVIDERS",
            "EXECUTORS",
            "POLICIES",
            "EXTERNAL",
            "READS",
            "DESCRIPTION"
        ]
    );
    assert!(text.ends_with('\n'), "one row per line: {text}");
    let compaction = text
        .lines()
        .find(|line| line.starts_with("compaction"))
        .expect("compaction is listed");
    assert_eq!(
        compaction.split_whitespace().take(4).collect::<Vec<_>>(),
        ["compaction", env!("CARGO_PKG_VERSION"), "on", "-"],
        "a column with nothing in it reads as `-`"
    );
}

/// The cells of `id`'s line under the STORES and REDACTORS headers.
fn store_cells(rows: &[Row], id: &str) -> (String, String) {
    let text = render_table(rows);
    let header = text.lines().next().expect("a header");
    let line = text
        .lines()
        .find(|line| line.starts_with(id))
        .expect("the plugin is listed");
    let cell = |name: &str| {
        let at = header
            .find(name)
            .unwrap_or_else(|| panic!("no {name}: {header}"));
        line[at..]
            .split("  ")
            .next()
            .expect("a cell")
            .trim()
            .to_owned()
    };
    (cell("STORES"), cell("REDACTORS"))
}

#[test]
fn the_table_shows_the_secret_store_and_redactor_a_plugin_contributes() {
    let rows = rows_of(&PluginSettings::default());
    let secrets = row(&rows, "secrets");
    assert!(!secrets.secret_stores.is_empty() && !secrets.redactors.is_empty());
    assert_eq!(
        store_cells(&rows, "secrets"),
        (
            secrets.secret_stores.join(", "),
            secrets.redactors.join(", ")
        )
    );
}

#[test]
fn the_table_shows_no_store_or_redactor_for_a_plugin_without_one() {
    let none = ("-".to_owned(), "-".to_owned());
    assert_eq!(
        store_cells(&rows_of(&PluginSettings::default()), "core"),
        none
    );
    let off = PluginSettings::from([(
        "secrets".to_owned(),
        serde_json::from_str(r#"{"disabled": true}"#).expect("a settings object"),
    )]);
    assert_eq!(store_cells(&rows_of(&off), "secrets"), none);
}

#[test]
fn the_json_line_carries_what_a_script_needs() {
    let line = row(&rows_of(&PluginSettings::default()), "core").json();
    let value: serde_json::Value = serde_json::from_str(&line).expect("one JSON object");
    assert_eq!(value["id"], "core");
    assert_eq!(value["enabled"], true);
    assert_eq!(value["required"], true);
    assert_eq!(
        value["commands"],
        serde_json::json!(["ask-user", "view-image", "wake", "session"])
    );
    assert_eq!(
        value["prompts"],
        serde_json::json!([{ "id": "base", "order": 0 }])
    );
}

/// A plugin the settings turned off contributes nothing, so the only place it
/// can still be named is the installed list. Naming it is the difference
/// between "turn jobs back on" and "this build has no jobs".
#[test]
fn a_disabled_plugin_is_listed_with_nothing_under_it() {
    let plugins: Vec<Arc<dyn Plugin>> = vec![Arc::new(CorePlugin), Arc::new(Hooked)];
    let settings = PluginSettings::from([(
        "hooked".to_owned(),
        serde_json::from_str(r#"{"disabled": true}"#).expect("a settings object"),
    )]);
    let set = crate::blocking::block_on(PluginSet::load(&plugins, &settings, &["core"], "servo"))
        .expect("the list loads");
    let rows = rows(&set);
    let hooked = row(&rows, "hooked");
    assert!(!hooked.enabled);
    assert_eq!(hooked.state(), "off");
    assert!(hooked.hooks.is_empty(), "{hooked:?}");
}

/// A plugin that registers a hook and nothing else, so the hook column has
/// something in it and the phase is not the default one.
struct Hooked;

#[async_trait::async_trait]
impl Plugin for Hooked {
    fn manifest(&self) -> Manifest {
        Manifest::new("hooked", "1.2.3", "Registers one hook")
    }

    async fn register(&self, registry: &mut Registry, _config: &PluginConfig) -> Result<()> {
        registry.hook_tool_before(Arc::new(First));
        Ok(())
    }
}

struct First;

#[async_trait::async_trait]
impl ToolBeforeHook for First {
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        servo_agent_plugin_sdk::HookPhase::Early
    }

    async fn call(
        &self,
        _input: ToolBeforeInput,
        _ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> Result<ToolBeforeAnswer> {
        Ok(ToolBeforeAnswer::unchanged())
    }
}

/// A hook is attributed to its plugin like a command is, and the listing
/// carries the phase: a point name alone cannot say where in the chain the
/// hook runs.
#[test]
fn a_plugin_is_listed_with_the_hooks_it_registered() {
    let plugins: Vec<Arc<dyn Plugin>> = vec![Arc::new(CorePlugin), Arc::new(Hooked)];
    let set = crate::blocking::block_on(PluginSet::load(
        &plugins,
        &PluginSettings::default(),
        &["core"],
        "servo",
    ))
    .expect("the list loads");
    let rows = rows(&set);
    let hooked = row(&rows, "hooked");
    assert_eq!(
        hooked.hooks,
        [("tool_before".to_owned(), "early".to_owned())]
    );
    assert!(
        row(&rows, "core").hooks.is_empty(),
        "a hook belongs to the plugin that registered it"
    );

    let text = render_table(&rows);
    let line = text
        .lines()
        .find(|line| line.starts_with("hooked"))
        .expect("hooked is listed");
    assert!(
        line.split_whitespace().any(|cell| cell == "tool_before"),
        "the hook reads in its own column: {line}"
    );

    let line = hooked.json();
    let value: serde_json::Value = serde_json::from_str(&line).expect("one JSON object");
    assert_eq!(
        value["hooks"],
        serde_json::json!([{ "point": "tool_before", "phase": "early" }])
    );
}

/// A plugin's commands are attributed to it, in registration order.
#[test]
fn a_plugin_is_listed_with_the_commands_it_registered() {
    use async_trait::async_trait;
    use servo_agent_plugin_sdk::{Command, CommandIo, CommandSpec, Invocation};

    struct First;

    #[async_trait::async_trait]
    impl Command for First {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("first", "First", "first")
        }

        async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> Result<i32> {
            Ok(0)
        }
    }

    struct Second;

    #[async_trait::async_trait]
    impl Command for Second {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("second", "Second", "second")
        }

        async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> Result<i32> {
            Ok(0)
        }
    }

    struct Commands;

    #[async_trait]
    impl Plugin for Commands {
        fn manifest(&self) -> Manifest {
            Manifest::new("commands", "1.2.3", "Registers two commands")
        }

        async fn register(&self, registry: &mut Registry, _config: &PluginConfig) -> Result<()> {
            registry.command(Arc::new(First));
            registry.command(Arc::new(Second));
            Ok(())
        }
    }

    let plugins: Vec<Arc<dyn Plugin>> = vec![Arc::new(CorePlugin), Arc::new(Commands)];
    let set = crate::blocking::block_on(PluginSet::load(
        &plugins,
        &PluginSettings::default(),
        &["core"],
        "servo",
    ))
    .expect("the list loads");
    let rows = rows(&set);
    let commands = row(&rows, "commands");
    assert!(!commands.required, "the plugin is optional");
    assert_eq!(commands.commands, ["first", "second"]);
}

#[test]
fn a_listing_row_json_carries_every_contribution_kind() {
    let listing = PluginListing::new("alpha", "1.2.3", "test plugin")
        .with_enabled(true)
        .with_reads_sessions(true)
        .with_contributions(
            servo_agent_plugin_sdk::PluginContributionsListing::default()
                .with_commands(vec!["run".to_owned()])
                .with_hooks(vec![servo_agent_plugin_sdk::HookListing::new(
                    "session.start",
                    "late",
                )])
                .with_prompts(vec![servo_agent_plugin_sdk::PluginPromptListing::new(
                    "block", 10,
                )])
                .with_frontends(vec!["tui".to_owned()])
                .with_slash_commands(vec!["thing".to_owned()])
                .with_prompt_adornments(vec![servo_agent_plugin_sdk::PluginAdornmentListing::new(
                    "jobs",
                    servo_agent_plugin_sdk::PromptAdornmentSlot::AboveRight,
                    5,
                )])
                .with_statuses(vec![servo_agent_plugin_sdk::PluginStatusListing::new(
                    "waiting", 2,
                )])
                .with_secret_stores(vec!["store".to_owned()])
                .with_redactors(vec!["redactor".to_owned()])
                .with_executors(vec!["mode".to_owned()])
                .with_providers(vec!["api".to_owned()])
                .with_context_policies(vec!["policy".to_owned()])
                .with_external_commands(vec!["ext".to_owned()]),
        );
    let row = Row::from(listing.clone());
    let value: serde_json::Value = serde_json::from_str(&row.json()).expect("a JSON object");
    assert_eq!(value["id"], "alpha");
    assert_eq!(value["enabled"], true);
    assert_eq!(value["required"], false);
    assert_eq!(value["commands"], serde_json::json!(["run"]));
    assert_eq!(
        value["hooks"],
        serde_json::json!([{"point": "session.start", "phase": "late"}])
    );
    assert_eq!(
        value["prompts"],
        serde_json::json!([{"id": "block", "order": 10}])
    );
    assert_eq!(value["slash_commands"], serde_json::json!(["thing"]));
    assert_eq!(
        value["prompt_adornments"],
        serde_json::json!([{"id": "jobs", "slot": "above-right", "order": 5}])
    );
    assert_eq!(
        value["statuses"],
        serde_json::json!([{"id": "waiting", "priority": 2}])
    );
    assert_eq!(value["frontends"], serde_json::json!(["tui"]));
    assert_eq!(value["secret_stores"], serde_json::json!(["store"]));
    assert_eq!(value["redactors"], serde_json::json!(["redactor"]));
    assert_eq!(value["executors"], serde_json::json!(["mode"]));
    assert_eq!(value["providers"], serde_json::json!(["api"]));
    assert_eq!(value["context_policies"], serde_json::json!(["policy"]));
    assert_eq!(value["external_commands"], serde_json::json!(["ext"]));
    assert_eq!(value["reads_sessions"], true);
}

#[test]
fn a_toggle_reports_what_changed_where_and_when_it_applies() {
    let listing = PluginListing::new("alpha", "1.2.3", "test");
    let toggle = PluginToggle::new(listing, servo_agent_plugin_sdk::PluginApply::Reload)
        .with_config_path(Some("/home/me/.servo/config.json".to_owned()))
        .with_changed(true);
    let text = render_toggle(&toggle, false);
    assert!(text.contains("disabled alpha"), "{text}");
    assert!(text.contains("/home/me/.servo/config.json"), "{text}");
    assert!(text.contains("after /reload"), "{text}");
    assert!(text.contains("ID"), "the resulting row is printed: {text}");

    let unchanged = toggle.clone().with_changed(false);
    let text = render_toggle(&unchanged, false);
    assert!(text.contains("already disabled"), "{text}");
    assert!(!text.contains("ID"), "no row is repeated: {text}");
    let text = render_toggle(
        &PluginToggle::new(unchanged.plugin.clone().with_enabled(true), unchanged.apply)
            .with_config_path(unchanged.config_path),
        true,
    );
    assert!(text.contains("already enabled"), "{text}");

    let json: serde_json::Value =
        serde_json::from_str(&toggle_json(&toggle)).expect("one JSON object");
    assert_eq!(json["id"], "alpha");
    assert_eq!(json["changed"], true);
    assert_eq!(json["apply"], "after /reload");
    assert_eq!(json["config_path"], "/home/me/.servo/config.json");
}

#[test]
fn listing_works_without_selection_validation_but_set_rejects_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("config.json");
    std::fs::write(
            &path,
            r#"{"model":{"default":"local/gpt"},"providers":{"local":{"api":"unknown_api","base_url":"http://x"}},"sandbox":{"mode":"none"}}"#,
        )
        .expect("write");
    let sources = Sources::new(dir.path()).with_user_config(&path);
    let setup = servo_agent_core::LoadedConfig::read(&sources)
        .expect("structural config loads")
        .prompt_setup();
    let set = register(&setup.plugins, &setup.pricing, &sources, Load::Listing)
        .expect("listing needs no runtime validation");
    assert!(
        admin::listing(&set, REQUIRED)
            .iter()
            .any(|row| row.id == "core")
    );
    let error = load_validated(&sources, true).expect_err("unknown provider api is rejected");
    assert!(error.problem().contains("unknown_api"), "{error}");
    let error = validate_candidate(&sources, "tui", false).expect_err("candidate is invalid too");
    assert!(error.problem().contains("unknown_api"), "{error}");

    std::fs::write(
            &path,
            r#"{"model":{"default":"local/gpt"},"providers":{"local":{"api":"chat_completions","base_url":"http://x","api_key_env":"K"}},"sandbox":{"mode":"none"}}"#,
        )
        .expect("write");
    load_validated(&sources, true).expect("registered ids validate");
    validate_candidate(&sources, "tui", false).expect("disabling tui keeps the build valid");
    validate_candidate(&sources, "tui", true).expect("enabling tui is valid");
}

struct Reported(&'static str);

impl StatusContribution for Reported {
    fn id(&self) -> &'static str {
        self.0
    }

    fn status(&self) -> Option<String> {
        Some(self.0.to_owned())
    }
}

struct Reporter {
    id: &'static str,
    priority: i32,
    states: &'static [&'static str],
}

#[async_trait::async_trait]
impl Plugin for Reporter {
    fn manifest(&self) -> Manifest {
        let mut manifest = Manifest::new(self.id, "1.0.0", "reports a live status");
        manifest.priority = servo_agent_plugin_sdk::PluginPriority::new(self.priority);
        manifest
    }

    async fn register(&self, registry: &mut Registry, _config: &PluginConfig) -> Result<()> {
        for id in self.states {
            registry.status(Arc::new(Reported(id)));
        }
        Ok(())
    }
}

#[test]
fn statuses_are_ordered_by_plugin_priority_then_load_order() {
    let plugins: Vec<Arc<dyn Plugin>> = vec![
        Arc::new(Reporter {
            id: "first",
            priority: 5,
            states: &["first"],
        }),
        Arc::new(Reporter {
            id: "urgent",
            priority: -5,
            states: &["urgent"],
        }),
        Arc::new(Reporter {
            id: "last",
            priority: 5,
            states: &["last"],
        }),
    ];
    let set = crate::blocking::block_on(PluginSet::load(
        &plugins,
        &PluginSettings::default(),
        &[],
        "servo",
    ))
    .expect("the set loads");
    let statuses = statuses(&set);
    let ids: Vec<&str> = statuses.iter().map(|status| status.id()).collect();
    assert_eq!(ids, ["urgent", "first", "last"]);
}

/// A toggle lists, checks what it would leave, writes, and lists again. It reads the config
/// each time, so each time is a decision about the project of its own.
#[test]
fn listing_checking_and_repeating_a_toggle_walk_each_checkout_once_each() {
    let checkouts = crate::checkouts::Checkouts::trusted();
    for (cwd, (main, worktree)) in checkouts.each() {
        let sources = checkouts.sources(&cwd);
        let (walks, ()) = checkouts.walks(|| {
            let (sources, _, _) =
                crate::app::load_from(&sources, Load::Listing).expect("the plugins list");
            validate_candidate(&sources, "tui", false).expect("tui can be turned off");
            load_validated(&sources, false).expect("the set loads again");
        });

        assert_eq!(walks, (3 * main, 3 * worktree), "{}", cwd.display());
    }
}

#[test]
fn a_toggle_of_a_trusted_project_walks_it_once() {
    crate::checkouts::toggled(
        "plugins::tests::a_toggle_of_a_trusted_project_walks_it_once",
        0,
        || toggle("btw", false),
        |toggled| {
            assert!(toggled.result.expect("toggled").changed);
            assert_eq!(toggled.btw, Some(serde_json::json!({ "disabled": true })));
            assert_eq!(toggled.walks, 1);
        },
    );
}

/// The first read is what the person asked about, and the check is made under the config
/// lock, which another process can have held for a while.
#[test]
fn a_toggle_is_refused_when_the_project_changes_before_it_is_checked() {
    crate::checkouts::toggled(
        "plugins::tests::a_toggle_is_refused_when_the_project_changes_before_it_is_checked",
        1,
        || toggle("btw", false),
        |toggled| {
            let refused = toggled.result.expect_err("the project changed");
            assert!(refused.message().contains("is not trusted"), "{refused}");
            assert_eq!(toggled.btw, None, "nothing was written");
        },
    );
}

#[test]
fn a_toggle_does_not_load_a_project_that_changed_after_it_was_checked() {
    crate::checkouts::toggled(
        "plugins::tests::a_toggle_does_not_load_a_project_that_changed_after_it_was_checked",
        2,
        || toggle("btw", false),
        |toggled| {
            let refused = toggled.result.expect_err("the project changed");
            let message = refused.message();
            assert!(message.contains("is not trusted"), "{message}");
            assert!(message.contains("did not load again"), "{message}");
            let written = serde_json::json!({ "disabled": true });
            assert_eq!(toggled.btw, Some(written), "the check had passed");
        },
    );
}

/// The plugins a `--simple` start turns off when `needed` are asked for.
fn off_when_simple(needed: &[&str]) -> Vec<String> {
    super::simple(needed)
        .into_iter()
        .map(|item| {
            assert_eq!(item.key[1..], ["disabled"]);
            assert_eq!(item.value, serde_json::Value::Bool(true));
            item.key[0].clone()
        })
        .collect()
}

#[test]
fn a_simple_start_keeps_the_rules_the_provider_and_what_is_needed() {
    let off = off_when_simple(&[]);
    let kept: Vec<_> = ids()
        .into_iter()
        .filter(|id| !off.iter().any(|off| off == id))
        .collect();
    for id in super::SIMPLE {
        assert!(kept.contains(&id), "{id} stays on");
    }
    for id in ["hooks", "mcp", "skills", "agents", "worktree", "jobs"] {
        assert!(!kept.contains(&id), "{id} is off");
    }
    for id in &kept {
        let builtin = builtins()
            .into_iter()
            .find(|plugin| plugin.manifest().id == *id)
            .expect("a plugin of the build");
        assert!(
            super::SIMPLE.contains(id) || super::registers_provider(builtin.as_ref(), id),
            "{id} is on and is neither listed nor a provider's"
        );
    }
    assert!(!off_when_simple(&["worktree"]).contains(&"worktree".to_owned()));
    // The default permission mode is `auto`, which needs it.
    assert!(kept.contains(&"reviewer"), "commands are still reviewed");
}

#[test]
fn the_build_links_the_copilot_provider() {
    let rows = rows_of(&PluginSettings::default());
    assert_eq!(
        row(&rows, "copilot").providers,
        [servo_agent_plugin_copilot::API]
    );
}

/// The `auto_merge` plugin is linked in every build, and loads after the one that reads GitHub.
#[test]
fn the_build_links_the_auto_merge_plugin() {
    let ids = ids();
    let at = |id: &str| ids.iter().position(|known| *known == id);
    let (reader, own) = (at("github"), at(servo_agent_plugin_auto_merge::ID));
    assert!(own.is_some() && reader < own, "{ids:?}");
}

/// The `reflection` plugin is linked in every build, and loads after the one that keeps memories.
#[test]
fn the_build_links_the_reflection_plugin() {
    let ids = ids();
    let at = |id: &str| ids.iter().position(|known| *known == id);
    let (keeper, own) = (at("memory"), at(servo_agent_plugin_reflection::ID));
    assert!(own.is_some() && keeper < own, "{ids:?}");
}

/// The `plan` plugin is linked in every build.
#[test]
fn the_build_links_the_plan_plugin() {
    assert!(ids().contains(&servo_agent_plugin_plan::ID), "{:?}", ids());
}

/// The `goals` plugin is linked in every build.
#[test]
fn the_build_links_the_goals_plugin() {
    assert!(ids().contains(&servo_agent_plugin_goals::ID), "{:?}", ids());
}

/// The `github` plugin is linked in every build, so its settings are checked and `#123` is known
/// wherever it is not turned off.
#[test]
fn the_build_links_the_github_plugin() {
    assert!(
        ids().contains(&servo_agent_plugin_github::ID),
        "{:?}",
        ids()
    );
}

/// The `automations` plugin is linked in every build, because its service is the program itself.
#[test]
fn the_build_links_the_automations_plugin() {
    let linked = ids();
    assert!(
        linked.contains(&servo_agent_plugin_automations::PLUGIN_ID),
        "{linked:?}"
    );
}

/// A model can only search the web in a build that links the plugin, which `servo plugin`
/// can switch off.
#[test]
fn the_build_links_the_search_plugin() {
    let id = &servo_agent_plugin_search::ID;
    assert!(ids().contains(id), "{:?}", ids());
}

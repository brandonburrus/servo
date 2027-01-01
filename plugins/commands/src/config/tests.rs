use std::sync::Mutex;

use servo_agent_plugin_sdk::palette::Theme;
use servo_agent_plugin_sdk::{
    ConfigAdmin, ConfigApply, ConfigSetting, ConfigSettingKind, CreateOpts, EndReason, ListFilter,
    PageAnswer, PriceTable, ResumeOpts, SessionSurfaces, Sessions, ThemeAdmin, ThemeList,
};

use super::*;
use crate::builtins;
use crate::testing::{Fake, Said, does_its_work, named};

/// A manager over a user config: it lists `entries`, answers a `get` with
/// `value`, answers every write with `change` under the key it was given, or
/// refuses every config call with `refusal`; either way it remembers the call.
pub(crate) struct ConfigManager {
    entries: Vec<ConfigEntry>,
    pub(crate) value: Option<serde_json::Value>,
    change: ConfigChange,
    pub(crate) refusal: Option<String>,
    settings: Vec<ConfigSetting>,
    calls: Mutex<Vec<ConfigCall>>,
}

/// One config call a manager was asked to make, with what it was handed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ConfigCall {
    List,
    Get(String),
    /// A write made for the running session, which is what `/config` must make:
    /// `<plugin>.disabled` is refused for what that session is using.
    Set(String, String),
    Unset(String),
    /// A write that names no session, which the surface must never make.
    PlainSet(String, String),
    PlainUnset(String),
}

impl ConfigManager {
    /// A user config that sets nothing, where a write changes the file and
    /// applies after `/reload`.
    pub(crate) fn new() -> Self {
        Self {
            entries: Vec::new(),
            value: None,
            change: written(ConfigApply::Reload),
            refusal: None,
            settings: Vec::new(),
            calls: Mutex::new(Vec::new()),
        }
    }

    pub(crate) fn calls(&self) -> Vec<ConfigCall> {
        self.calls
            .lock()
            .expect("the record is not poisoned")
            .clone()
    }

    /// Remember `call`, then refuse it when this manager refuses everything.
    fn record(&self, call: ConfigCall) -> Result<()> {
        self.calls
            .lock()
            .expect("the record is not poisoned")
            .push(call);
        match &self.refusal {
            Some(refusal) => Err(Error::Invalid(refusal.clone())),
            None => Ok(()),
        }
    }

    fn changed(&self, key: &str) -> ConfigChange {
        let mut change = self.change.clone();
        change.key = key.to_owned();
        change
    }
}

#[async_trait]
impl Sessions for ConfigManager {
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

impl SessionSurfaces for ConfigManager {}

#[async_trait]
impl ThemeAdmin for ConfigManager {
    async fn themes(&self) -> Result<ThemeList> {
        Err(Error::Invalid("this manager has no themes".into()))
    }

    async fn theme(&self, name: &str) -> Result<Theme> {
        Err(Error::Invalid(format!("no theme is named `{name}`")))
    }
}

#[async_trait]
impl ConfigAdmin for ConfigManager {
    async fn config_list(&self) -> Result<Vec<ConfigEntry>> {
        self.record(ConfigCall::List)?;
        Ok(self.entries.clone())
    }

    async fn config_settings(&self, _: &Arc<dyn SessionHandle>) -> Result<Vec<ConfigSetting>> {
        Ok(self.settings.clone())
    }

    async fn config_get(&self, key: &str) -> Result<Option<serde_json::Value>> {
        self.record(ConfigCall::Get(key.to_owned()))?;
        Ok(self.value.clone())
    }

    async fn config_set(&self, key: &str, value: &str) -> Result<ConfigChange> {
        self.record(ConfigCall::PlainSet(key.to_owned(), value.to_owned()))?;
        Ok(self.changed(key))
    }

    async fn config_unset(&self, key: &str) -> Result<ConfigChange> {
        self.record(ConfigCall::PlainUnset(key.to_owned()))?;
        Ok(self.changed(key))
    }

    async fn config_set_for_session(
        &self,
        _: &Arc<dyn SessionHandle>,
        key: &str,
        value: &str,
    ) -> Result<ConfigChange> {
        self.record(ConfigCall::Set(key.to_owned(), value.to_owned()))?;
        if value == "13" {
            return Err(Error::Invalid(format!("`{key}` is\nbad luck")));
        }
        Ok(self.changed(key))
    }

    async fn config_unset_for_session(
        &self,
        _: &Arc<dyn SessionHandle>,
        key: &str,
    ) -> Result<ConfigChange> {
        self.record(ConfigCall::Unset(key.to_owned()))?;
        Ok(self.changed(key))
    }
}

/// A write that changed the user config at its usual path.
fn written(apply: ConfigApply) -> ConfigChange {
    ConfigChange::new("", apply)
        .with_config_path(Some("/home/me/.servo/config.json".to_owned()))
        .with_changed(true)
}

fn entry(key: &str, value: serde_json::Value) -> ConfigEntry {
    ConfigEntry::new(key.to_owned(), value)
}

/// `/config ls` lists every leaf the user config file
/// sets: the key as it is typed and the value as compact JSON, both as code.
#[tokio::test]
async fn config_lists_each_key_the_user_config_sets_with_its_value() {
    let manager = Arc::new(ConfigManager {
        entries: vec![
            entry("model.default", serde_json::json!("a/b")),
            entry("bash.env_strip", serde_json::json!(["A", "B"])),
            entry(
                r#"providers.o.models."gpt-4.1".context_window"#,
                serde_json::json!(1000),
            ),
        ],
        ..ConfigManager::new()
    });
    let surface = Said::config(manager.clone());
    let commands = builtins(PriceTable::default());
    let config = named(&commands, "config").expect("`/config` is a command");

    config
        .run("ls", &surface, Fake::ready())
        .await
        .expect("the listing runs");

    assert_eq!(
        surface.said(),
        vec![
            "| Key | Value |\n| - | - |\n\
                 | `model.default` | `\"a/b\"` |\n\
                 | `bash.env_strip` | `[\"A\",\"B\"]` |\n\
                 | `providers.o.models.\"gpt-4.1\".context_window` | `1000` |\n"
                .to_owned()
        ]
    );
    assert_eq!(manager.calls(), vec![ConfigCall::List]);
}

/// `ls` and `list` are two ways to ask for the same listing.
#[tokio::test]
async fn config_ls_and_list_list_the_same_keys() {
    let manager = Arc::new(ConfigManager {
        entries: vec![entry("model.default", serde_json::json!("a/b"))],
        ..ConfigManager::new()
    });
    let surface = Said::config(manager.clone());
    let commands = builtins(PriceTable::default());
    let config = named(&commands, "config").expect("`/config` is a command");

    for args in ["ls", "  list  "] {
        config
            .run(args, &surface, Fake::ready())
            .await
            .unwrap_or_else(|error| panic!("`/config {args}` lists: {error}"));
    }

    let said = surface.said();
    assert_eq!(said.len(), 2, "{said:?}");
    assert_eq!(said[1], said[0]);
    assert_eq!(manager.calls(), vec![ConfigCall::List, ConfigCall::List]);
}

/// A user config that cannot be read is the command's failure, said in the
/// manager's words, and no listing is drawn in its place.
#[tokio::test]
async fn config_list_surfaces_a_user_config_that_cannot_be_read() {
    let surface = Said::config(Arc::new(ConfigManager {
        refusal: Some("the user config is not valid JSON".to_owned()),
        ..ConfigManager::new()
    }));
    let commands = builtins(PriceTable::default());
    let config = named(&commands, "config").expect("`/config` is a command");

    let error = config
        .run("ls", &surface, Fake::ready())
        .await
        .expect_err("an unreadable config is an error");

    assert!(
        error
            .to_string()
            .contains("the user config is not valid JSON"),
        "{error}"
    );
    assert!(surface.said().is_empty(), "{:?}", surface.said());
}

/// A user config that sets nothing is said in a sentence rather than drawn
/// as a table with no rows. No path is known from a listing, so none is named.
#[tokio::test]
async fn config_list_of_a_user_config_that_sets_nothing_says_so() {
    let surface = Said::config(Arc::new(ConfigManager::new()));
    let commands = builtins(PriceTable::default());
    let config = named(&commands, "config").expect("`/config` is a command");

    config
        .run("ls", &surface, Fake::ready())
        .await
        .expect("an empty listing is not an error");

    assert_eq!(
        surface.said(),
        vec!["The user config sets nothing".to_owned()]
    );
}

/// A `|` in a value is part of its cell, not the border after it, so a value
/// that holds one does not split the row into a third column.
#[tokio::test]
async fn config_list_keeps_a_pipe_in_a_value_inside_its_cell() {
    let surface = Said::config(Arc::new(ConfigManager {
        entries: vec![entry("tui.separator", serde_json::json!("a|b"))],
        ..ConfigManager::new()
    }));
    let commands = builtins(PriceTable::default());
    let config = named(&commands, "config").expect("`/config` is a command");

    config
        .run("ls", &surface, Fake::ready())
        .await
        .expect("the listing runs");

    let said = surface.said();
    assert!(
        said[0].contains("\n| `tui.separator` | `\"a\\|b\"` |\n"),
        "the value stays whole in its cell: {said:?}"
    );
}

/// `/config` says how it is typed, and that it touches no file but the user's.
#[test]
fn config_names_the_one_file_it_writes() {
    assert_eq!(Config.usage(), "[command]");
    for part in ["~/.servo/config.json", "never a project's `.servo.json`"] {
        assert!(Config.details().contains(part), "{part}");
    }
}

/// `get` says the value the user config holds at a key, a string as the text
/// it is rather than with JSON's quotes around it.
#[tokio::test]
async fn config_get_says_a_string_value_without_its_quotes() {
    let manager = Arc::new(ConfigManager {
        value: Some(serde_json::json!("a/b")),
        ..ConfigManager::new()
    });
    let surface = Said::config(manager.clone());
    let commands = builtins(PriceTable::default());
    let config = named(&commands, "config").expect("`/config` is a command");

    config
        .run("get model.default", &surface, Fake::ready())
        .await
        .expect("reading a key is not an error");

    assert_eq!(
        surface.said(),
        vec!["model.default is set to a/b".to_owned()]
    );
    assert_eq!(
        manager.calls(),
        vec![ConfigCall::Get("model.default".to_owned())]
    );
}

/// Any value that is not a string is said as compact JSON, so a list or a
/// number reads the way it would be typed back to `set`.
#[tokio::test]
async fn config_get_says_any_other_value_as_compact_json() {
    let surface = Said::config(Arc::new(ConfigManager {
        value: Some(serde_json::json!({"on": true, "strip": ["A", "B"]})),
        ..ConfigManager::new()
    }));
    let commands = builtins(PriceTable::default());
    let config = named(&commands, "config").expect("`/config` is a command");

    config
        .run("get bash", &surface, Fake::ready())
        .await
        .expect("reading a key is not an error");

    assert_eq!(
        surface.said(),
        vec!["bash is set to {\"on\":true,\"strip\":[\"A\",\"B\"]}".to_owned()]
    );
}

/// A key the user config file does not set is said to be unset there rather
/// than shown as `null`: the merged config may still give it a value.
#[tokio::test]
async fn config_get_of_a_key_the_user_config_does_not_set_says_so() {
    let surface = Said::config(Arc::new(ConfigManager::new()));
    let commands = builtins(PriceTable::default());
    let config = named(&commands, "config").expect("`/config` is a command");

    config
        .run("get model.default", &surface, Fake::ready())
        .await
        .expect("an unset key is not an error");

    assert_eq!(
        surface.said(),
        vec!["The user config does not set model.default".to_owned()]
    );
}

/// A key the manager refuses to read, such as one this build does not
/// know, is the command's failure in the manager's words.
#[tokio::test]
async fn config_get_surfaces_the_managers_refusal() {
    let surface = Said::config(Arc::new(ConfigManager {
        refusal: Some("`nope.key` is not a config key this build reads".to_owned()),
        ..ConfigManager::new()
    }));
    let commands = builtins(PriceTable::default());
    let config = named(&commands, "config").expect("`/config` is a command");

    let error = config
        .run("get nope.key", &surface, Fake::ready())
        .await
        .expect_err("an unknown key is refused");

    assert!(
        error
            .to_string()
            .contains("`nope.key` is not a config key this build reads"),
        "{error}"
    );
    assert!(surface.said().is_empty(), "{:?}", surface.said());
}

/// `set` takes the key as the first word after it and the value as the rest
/// of the line, so JSON with spaces in it reaches the manager whole.
#[tokio::test]
async fn config_set_hands_the_manager_the_key_and_the_rest_of_the_line() {
    let manager = Arc::new(ConfigManager::new());
    let surface = Said::config(manager.clone());
    let commands = builtins(PriceTable::default());
    let config = named(&commands, "config").expect("`/config` is a command");

    config
        .run(r#"set bash.env_strip ["A", "B"]"#, &surface, Fake::ready())
        .await
        .expect("setting a key is not an error");

    assert_eq!(
        manager.calls(),
        vec![ConfigCall::Set(
            "bash.env_strip".to_owned(),
            r#"["A", "B"]"#.to_owned()
        )]
    );
}

/// The spaces around the key and the value are the line's, not the value's,
/// while the spaces inside the value are kept as they were typed.
#[tokio::test]
async fn config_set_trims_the_value_but_keeps_the_spaces_inside_it() {
    let manager = Arc::new(ConfigManager::new());
    let surface = Said::config(manager.clone());
    let commands = builtins(PriceTable::default());
    let config = named(&commands, "config").expect("`/config` is a command");

    config
        .run(
            "  set   model.default    a   spaced  value   ",
            &surface,
            Fake::ready(),
        )
        .await
        .expect("setting a key is not an error");

    assert_eq!(
        manager.calls(),
        vec![ConfigCall::Set(
            "model.default".to_owned(),
            "a   spaced  value".to_owned()
        )]
    );
}

/// A write says when it counts, and the session takes one that it can at once.
#[tokio::test]
async fn a_set_says_when_it_counts() {
    for (apply, says) in [
        (ConfigApply::Reload, "Saved voice.record"),
        (
            ConfigApply::NextSession,
            "Saved voice.record, for your next session",
        ),
        (
            ConfigApply::Restart,
            "Saved voice.record, for when you start Servo again",
        ),
    ] {
        let surface = Said::config(Arc::new(ConfigManager {
            change: written(apply),
            ..ConfigManager::new()
        }));

        assert!(does_its_work("config", "set voice.record hold", &surface, Fake::ready()).await);

        assert_eq!(surface.said(), [says]);
        assert_eq!(surface.warnings().is_empty(), apply != ConfigApply::Reload);
    }
}

/// What was written stays written when the session cannot take it.
#[tokio::test]
async fn a_set_the_session_cannot_take_is_still_saved() {
    let surface = Said::config(Arc::new(ConfigManager::new()));

    does_its_work(
        "config",
        "set voice.record hold",
        &surface,
        Fake::reload_failing(),
    )
    .await;

    assert_eq!(
        surface.said(),
        ["Saved voice.record, but this session goes on without it: the config could not be read"]
    );
}

/// A key that already held the value leaves the file as it was, says so,
/// and offers no step to pick up a change that did not happen.
#[tokio::test]
async fn a_set_that_changed_nothing_says_the_file_was_already_up_to_date() {
    let surface = Said::config(Arc::new(ConfigManager {
        change: written(ConfigApply::Reload).with_changed(false),
        ..ConfigManager::new()
    }));
    let commands = builtins(PriceTable::default());
    let config = named(&commands, "config").expect("`/config` is a command");

    config
        .run("set model.default a/b", &surface, Fake::ready())
        .await
        .expect("setting a key to what it holds is not an error");

    assert_eq!(
        surface.said(),
        vec!["model.default already is that".to_owned()]
    );
}

/// A value the user config would not validate with is refused in the
/// manager's words, and nothing is reported as written.
#[tokio::test]
async fn config_set_surfaces_a_value_the_manager_refuses() {
    let surface = Said::config(Arc::new(ConfigManager {
        refusal: Some("`sandbox.mode` must be a string; the file was not changed".to_owned()),
        ..ConfigManager::new()
    }));
    let commands = builtins(PriceTable::default());
    let config = named(&commands, "config").expect("`/config` is a command");

    let error = config
        .run("set sandbox.mode 42", &surface, Fake::ready())
        .await
        .expect_err("an invalid value is refused");

    assert!(
        error
            .to_string()
            .contains("`sandbox.mode` must be a string; the file was not changed"),
        "{error}"
    );
    assert!(surface.said().is_empty(), "{:?}", surface.said());
}

/// `unset` removes the key from the user config and reports the write the
/// way `set` does.
#[tokio::test]
async fn config_unset_removes_the_key_and_says_when_that_applies() {
    let manager = Arc::new(ConfigManager::new());
    let surface = Said::config(manager.clone());
    let commands = builtins(PriceTable::default());
    let config = named(&commands, "config").expect("`/config` is a command");

    config
        .run("unset model.default", &surface, Fake::ready())
        .await
        .expect("removing a key is not an error");

    assert_eq!(
        manager.calls(),
        vec![ConfigCall::Unset("model.default".to_owned())]
    );
    assert_eq!(
        surface.said(),
        vec!["model.default is back to its default".to_owned()]
    );
}

/// Removing a key the user config did not set changes nothing, and the
/// report says the key was not set rather than offering a step to apply it.
#[tokio::test]
async fn config_unset_of_a_key_that_was_not_set_says_so() {
    let surface = Said::config(Arc::new(ConfigManager {
        change: written(ConfigApply::NextSession).with_changed(false),
        ..ConfigManager::new()
    }));
    let commands = builtins(PriceTable::default());
    let config = named(&commands, "config").expect("`/config` is a command");

    config
        .run("unset tui.bash_verbosity", &surface, Fake::ready())
        .await
        .expect("removing an unset key is not an error");

    assert_eq!(
        surface.said(),
        vec!["tui.bash_verbosity already is its default".to_owned()]
    );
}

/// A removal the user config would not validate without is refused in the
/// manager's words, and nothing is reported as written.
#[tokio::test]
async fn config_unset_surfaces_a_removal_the_manager_refuses() {
    let surface = Said::config(Arc::new(ConfigManager {
        refusal: Some("`nope.key` is not a config key this build reads".to_owned()),
        ..ConfigManager::new()
    }));
    let commands = builtins(PriceTable::default());
    let config = named(&commands, "config").expect("`/config` is a command");

    let error = config
        .run("unset nope.key", &surface, Fake::ready())
        .await
        .expect_err("an unknown key is refused");

    assert!(
        error
            .to_string()
            .contains("`nope.key` is not a config key this build reads"),
        "{error}"
    );
    assert!(surface.said().is_empty(), "{:?}", surface.said());
}

/// A write only touches the file and says when it applies, so it is not
/// held back by a turn in flight the way `/model` is.
#[tokio::test]
async fn config_set_writes_while_a_turn_is_running() {
    let manager = Arc::new(ConfigManager::new());
    let surface = Said::config(manager.clone());
    let commands = builtins(PriceTable::default());
    let config = named(&commands, "config").expect("`/config` is a command");

    config
        .run("set model.default a/b", &surface, Fake::mid_turn())
        .await
        .expect("a running turn does not refuse a write");

    assert_eq!(
        manager.calls(),
        vec![ConfigCall::Set(
            "model.default".to_owned(),
            "a/b".to_owned()
        )]
    );
    assert!(
        surface.said()[0] == "Saved model.default, for when this turn ends",
        "{:?}",
        surface.said()
    );
}

/// A line the command cannot read is refused with the ways it can be said,
/// before the user config is read or written.
#[tokio::test]
async fn config_refuses_a_line_it_cannot_read_with_its_usage() {
    let manager = Arc::new(ConfigManager::new());
    let surface = Said::config(manager.clone());
    let commands = builtins(PriceTable::default());
    let config = named(&commands, "config").expect("`/config` is a command");

    for args in [
        "frob",
        "get",
        "get a b",
        "set",
        "set k",
        "set k   ",
        "unset",
        "unset a b",
        "ls extra",
    ] {
        let error = config
            .run(args, &surface, Fake::ready())
            .await
            .expect_err("a line the command cannot read is refused");
        assert!(
            error
                .to_string()
                .contains("usage: /config, /config ls, /config get <key>"),
            "`/config {args}`: {error}"
        );
    }
    assert_eq!(manager.calls(), Vec::new(), "the user config was not asked");
    assert!(surface.said().is_empty(), "{:?}", surface.said());
}

#[test]
fn a_config_key_ends_at_a_space_outside_its_quotes() {
    for (text, key, rest) in [
        ("tui.theme dark", "tui.theme", "dark"),
        (
            "permissions.commands.\"git push\"  ask ",
            "permissions.commands.\"git push\"",
            "ask",
        ),
        (
            r#"permissions.commands."say \"a b\" c" deny"#,
            r#"permissions.commands."say \"a b\" c""#,
            "deny",
        ),
        ("a.\"unclosed b", "a.\"unclosed b", ""),
        ("", "", ""),
    ] {
        assert_eq!(super::first_key(text), (key, rest), "{text}");
    }
}

/// A value that was read is said in a line, and so is a write the file already held.
#[tokio::test]
async fn a_value_read_or_already_as_asked_is_work_done() {
    let unchanged = ConfigManager {
        change: written(ConfigApply::NextSession).with_changed(false),
        ..ConfigManager::new()
    };
    for (args, manager) in [
        ("get model.default", ConfigManager::new()),
        ("unset tui.bash_verbosity", unchanged),
    ] {
        let surface = Said::config(Arc::new(manager));
        assert!(
            does_its_work("config", args, &surface, Fake::ready()).await,
            "/config {args}: {:?}",
            surface.said()
        );
    }
}

/// What the manager refuses is an error, and nothing was done before it.
#[tokio::test]
async fn a_value_the_manager_refuses_is_not_work_done() {
    let commands = builtins(PriceTable::default());
    let command = named(&commands, "config").expect("a command");
    for args in ["get model.default", "set a b", "unset a"] {
        let surface = Said::config(Arc::new(ConfigManager {
            refusal: Some("the user config is not valid JSON".to_owned()),
            ..ConfigManager::new()
        }));
        command
            .run(args, &surface, Fake::ready())
            .await
            .expect_err("the manager refuses");
        assert!(!surface.heard_done(), "/config {args}");
    }
}

/// A page over a recording key that the person set to `hold`, and a depth nobody set.
fn page() -> (Arc<ConfigManager>, Said) {
    let setting = |key: &str, kind| ConfigSetting::new(key, "About it.", kind, ConfigApply::Reload);
    let record = ConfigSettingKind::Choice(vec!["toggle".into(), "hold".into()]);
    let manager = Arc::new(ConfigManager {
        settings: vec![
            setting("agents.max_depth", ConfigSettingKind::Number)
                .with_default(Some(serde_json::json!(2))),
            setting("voice.record", record)
                .with_default(Some(serde_json::json!("toggle")))
                .with_set(Some(serde_json::json!("hold"))),
        ],
        ..ConfigManager::new()
    });
    (Arc::clone(&manager), Said::config(manager))
}

async fn run(surface: &Said) {
    let commands = builtins(PriceTable::default());
    let config = named(&commands, "config").expect("`/config` is a command");
    config.run("", surface, Fake::ready()).await.expect("runs");
}

#[tokio::test]
async fn a_bare_config_opens_the_settings() {
    let (manager, surface) = page();

    run(&surface).await;

    let shown = surface.shown();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].title, "Settings");
    assert_eq!(manager.calls(), [], "looking changes nothing");
}

#[tokio::test]
async fn a_choice_is_saved_and_the_page_shown_anew() {
    let (manager, surface) = page();
    let surface = surface
        .acting(&[Some(("change", "yours:voice.record"))])
        .answering(vec![PageAnswer::Chosen(1)]);

    run(&surface).await;

    let asked = &surface.asked()[0];
    assert_eq!(asked.title, "voice.record");
    assert_eq!(asked.start, 1, "it starts on what is set");
    assert_eq!(asked.choices[0].note, "default");
    assert_eq!(asked.choices[1].note, "");
    assert_eq!(
        manager.calls(),
        [ConfigCall::Set("voice.record".into(), "\"hold\"".into())]
    );
    assert_eq!(surface.told(), ["Saved voice.record"]);
    assert_eq!(surface.shown().len(), 2);
}

#[tokio::test]
async fn going_back_to_the_default_takes_the_key_out() {
    for (action, answers) in [
        ("default", Vec::new()),
        ("change", vec![PageAnswer::Chosen(0)]),
    ] {
        let (manager, surface) = page();
        let surface = surface
            .acting(&[Some((action, "voice.record"))])
            .answering(answers);

        run(&surface).await;

        assert_eq!(manager.calls(), [ConfigCall::Unset("voice.record".into())]);
        assert_eq!(surface.told(), ["voice.record is back to its default"]);
    }
}

#[tokio::test]
async fn a_wrong_value_keeps_the_field_open_with_the_reason() {
    let (manager, surface) = page();
    let typed = |text: &str| PageAnswer::Typed(text.to_owned());
    let surface = surface
        .acting(&[Some(("change", "agents.max_depth"))])
        .answering(vec![typed("deep"), typed("13"), typed("3")]);

    run(&surface).await;

    let asked = surface.asked();
    let held = |at: usize| asked[at].field.as_ref().unwrap().text.as_str();
    assert_eq!((held(0), &asked[0].error), ("2", &None));
    assert_eq!(held(1), "deep");
    assert_eq!(asked[1].error.as_deref(), Some("This has to be a number"));
    assert_eq!(held(2), "13");
    assert!(
        asked[2]
            .error
            .as_deref()
            .unwrap()
            .ends_with("agents.max_depth is bad luck"),
        "{:?}",
        asked[2].error
    );
    assert_eq!(surface.told(), ["Saved agents.max_depth"]);
    assert_eq!(manager.calls().len(), 2, "what is no number is not tried");
}

#[tokio::test]
async fn going_back_from_the_question_changes_nothing() {
    let (manager, surface) = page();
    let surface = surface.acting(&[
        Some(("change", "voice.record")),
        Some(("change", "nowhere")),
        Some(("dance", "voice.record")),
    ]);

    run(&surface).await;

    assert_eq!(manager.calls(), []);
    assert_eq!(surface.shown().len(), 1);
    assert_eq!(surface.told(), [""; 0]);
}

#[tokio::test]
async fn a_default_that_cannot_be_gone_back_to_says_why() {
    let manager = ConfigManager {
        refusal: Some("the file is locked".into()),
        ..ConfigManager::new()
    };
    let manager = Arc::new(ConfigManager {
        settings: page().0.settings.clone(),
        ..manager
    });
    let surface = Said::config(manager).acting(&[Some(("default", "voice.record"))]);

    run(&surface).await;

    assert!(surface.told()[0].ends_with("the file is locked"));
    assert_eq!(surface.shown().len(), 1);
}

//! `servo config`: read and write the user config file.
//!
//! The operations are shared with the terminal surface's `/config`, which reaches
//! them through the session manager, so both surfaces refuse, validate, and
//! report the same way. Only the user file is read or written, because it is the
//! file a `set` changes. `--resolved` alone reads more: every layer, `-c` and the
//! environment among them, to say what is in force here and what set it.

use servo_agent_plugin_sdk::json::sorted;
use std::collections::BTreeMap;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;

use serde_json::Value;
use servo_agent_core::{
    ConfigKeyOwner, ConfigLayerRule, ConfigOverride, LoadedConfig, ProjectTrustGate,
    ResolvedSetting, Sources,
};
use servo_agent_plugin_sdk::{ConfigApply, ConfigChange, ConfigEntry, ConfigSetting, PluginToggle};

use crate::app;
use crate::args::{ConfigArgs, Fail};
use crate::out::Out;
use crate::plugins;
use crate::table::printable_json;
use crate::table::{Gives, column};
use crate::verbs::Needs;

/// What `servo config edit` opens when there is no config file yet: the line naming
/// the schema an editor checks it against, as core's writers start a new file.
const NEW_CONFIG_FILE: &str = "{\n  \"$schema\": \"https://getservo.dev/config.json\"\n}\n";

/// The plugin keys whose plugin reads each file on its own, so that the merged value
/// is one no plugin uses: an MCP server is one file's whole, and every file's hooks run.
const LAYER_RULES: &[ConfigLayerRule] = &[
    ConfigLayerRule::NearestWhole(&["mcp", "servers"]),
    ConfigLayerRule::Together(&["hooks", "handlers"]),
];

/// Run one `servo config` command and return the exit code.
pub(crate) fn run(
    args: ConfigArgs,
    needs: Needs,
    overrides: &[ConfigOverride],
) -> Result<u8, Fail> {
    match args {
        ConfigArgs::Get {
            key,
            resolved: true,
        } => return get_resolved(&app::sources_for(needs, overrides)?, &key),
        ConfigArgs::List {
            json,
            resolved: true,
        } => return list_resolved(&app::sources_for(needs, overrides)?, json),
        _ => {}
    }
    let sources = app::process_sources()?;
    let toggle = |id: &str, enabled: bool| plugins::toggle(id, enabled);
    let mut out = Out::stdout();
    match args {
        ConfigArgs::Get { key, .. } => Ok(match get(&sources, &key)? {
            Some(value) => {
                out.line(plain(&value))?;
                0
            }
            // Nothing on stdout, as `servo secret get` does for a missing name:
            // a script reads the exit code.
            None => 1,
        }),
        ConfigArgs::List { json, .. } => {
            let entries = entries(&sources)?;
            if json {
                for entry in &entries {
                    out.line(
                        sorted(serde_json::json!({ "key": entry.key, "value": entry.value }))
                            .to_string(),
                    )?;
                    if out.is_closed() {
                        break;
                    }
                }
            } else if entries.is_empty() {
                out.line(crate::style::stdout(format_args!(
                    "{} sets nothing",
                    user_path(&sources)?.display()
                )))?;
            } else {
                out.text(table(&entries))?;
            }
            Ok(0)
        }
        ConfigArgs::Set { key, value } => {
            let change = set(&sources, &key, &value, toggle)?;
            out.text(crate::style::stdout(report(&change, true)))?;
            Ok(0)
        }
        ConfigArgs::Unset { key } => {
            let change = unset(&sources, &key, toggle)?;
            out.text(crate::style::stdout(report(&change, false)))?;
            Ok(0)
        }
        ConfigArgs::Edit => {
            let editor = editor(&sources.env).ok_or_else(|| {
                Fail::new(
                    "neither $VISUAL nor $EDITOR names an editor",
                    "set one, such as EDITOR=vi, or use servo config set",
                )
            })?;
            out.text(crate::style::stdout(edit(&sources, &editor)?))?;
            Ok(0)
        }
    }
}

/// Every setting the layers `sources` names come to, and what was left out of them
/// until its project is trusted.
fn resolved(sources: &Sources) -> Result<(Vec<ResolvedSetting>, Vec<ProjectTrustGate>), Fail> {
    let loaded = LoadedConfig::read(sources)?;
    let settings = loaded.resolved_settings(LAYER_RULES);
    Ok((settings, loaded.skipped().to_vec()))
}

/// `servo config ls --resolved`.
fn list_resolved(sources: &Sources, json: bool) -> Result<u8, Fail> {
    let (settings, skipped) = resolved(sources)?;
    let mut out = Out::stdout();
    if json {
        for setting in &settings {
            out.line(printable_json(sorted(resolved_json(setting)).to_string()))?;
            if out.is_closed() {
                break;
            }
        }
    } else if settings.is_empty() {
        out.line("No file, variable, or -c sets a key here")?;
    } else {
        out.text(resolved_table(&settings))?;
    }
    for gate in &skipped {
        crate::style::say(crate::style::hint(format_args!(
            "run servo trust grant in {} to put its settings in force",
            gate.root()
        )));
    }
    Ok(0)
}

/// `servo config get --resolved <key>`: the value alone on stdout, for a script, and
/// what set it on stderr.
fn get_resolved(sources: &Sources, key: &str) -> Result<u8, Fail> {
    let key = servo_agent_core::parse_config_key(key)?;
    let (settings, _) = resolved(sources)?;
    let value = servo_agent_core::resolved_config_value(&settings, &key);
    let about: Vec<&ResolvedSetting> = settings
        .iter()
        .filter(|setting| setting.key.starts_with(&key))
        .collect();
    if about.is_empty() {
        locate(&key)?;
    }
    if let Some(value) = &value {
        Out::stdout().line(plain(value))?;
    }
    for source in sources_of(&about) {
        crate::style::say(crate::style::stderr(source));
    }
    Ok(u8::from(value.is_none()))
}

/// What set `settings`, a line for each source.
fn sources_of(settings: &[&ResolvedSetting]) -> Vec<String> {
    let mut lines = Vec::new();
    for waits in [false, true] {
        for setting in settings.iter().filter(|it| it.waits_for_trust == waits) {
            let line = match waits {
                false => format!("Set by {}", setting.source),
                true => format!("Waits for trust: {}", setting.source),
            };
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
    }
    lines
}

fn resolved_json(setting: &ResolvedSetting) -> Value {
    serde_json::json!({
        "key": servo_agent_core::config_key_text(&setting.key),
        "value": setting.value,
        "source": setting.source,
        "waits_for_trust": setting.waits_for_trust,
    })
}

/// The value comes last, because it can be long and nothing is aligned after it.
fn resolved_table(settings: &[ResolvedSetting]) -> String {
    let source = |setting: &ResolvedSetting| match setting.waits_for_trust {
        true => format!("{} (waits for trust)", setting.source),
        false => setting.source.clone(),
    };
    crate::table::render(
        vec![
            column("KEY", Gives::Nothing),
            column("SOURCE", Gives::Start),
            column("VALUE", Gives::TwoLines),
        ],
        settings
            .iter()
            .map(|setting| {
                vec![
                    servo_agent_core::config_key_text(&setting.key),
                    source(setting),
                    setting.value.to_string(),
                ]
            })
            .collect(),
    )
}

/// Every leaf the user config sets, in key order.
pub(crate) fn entries(sources: &Sources) -> Result<Vec<ConfigEntry>, Fail> {
    let user = servo_agent_core::read_user_config(sources)?;
    Ok(user
        .entries()
        .into_iter()
        .map(|(key, value)| ConfigEntry::new(servo_agent_core::config_key_text(&key), value))
        .collect())
}

/// The published config schema. A release build cannot generate it, because the plugins
/// state their settings for one only where the tests run.
const SCHEMA: &str = include_str!("config/schema.json");

/// Every setting this build reads, with what the user config and what wins over it say.
///
/// A project file that cannot be read says nothing here, so that it does not stand in the
/// way of the person's own settings.
pub(crate) fn settings(sources: &Sources) -> Result<Vec<ConfigSetting>, Fail> {
    let user = servo_agent_core::read_user_config(sources)?;
    let in_force = LoadedConfig::read(sources)
        .map(|loaded| loaded.resolved_settings(LAYER_RULES))
        .unwrap_or_default();
    let schema = serde_json::from_str(SCHEMA).expect("a test holds it to the code");
    Ok(servo_agent_core::config_settings(&schema, &user, &in_force))
}

/// The value the user config sets at `key`, or `None` when it sets nothing
/// there. A key this build does not read is refused, so a typo is not mistaken
/// for a key that is merely unset.
pub(crate) fn get(sources: &Sources, key: &str) -> Result<Option<Value>, Fail> {
    let key = servo_agent_core::parse_config_key(key)?;
    let user = servo_agent_core::read_user_config(sources)?;
    if let Some(value) = user.get(&key) {
        return Ok(Some(value.clone()));
    }
    locate(&key)?;
    Ok(None)
}

/// Set `key` to `value` in the user config and say when it applies.
///
/// `<plugin>.disabled` goes through `toggle`, the same path as
/// `plugin enable|disable`, so it is refused for the same reasons.
pub(crate) fn set(
    sources: &Sources,
    key: &str,
    value: &str,
    toggle: impl FnOnce(&str, bool) -> Result<PluginToggle, Fail>,
) -> Result<ConfigChange, Fail> {
    let path = servo_agent_core::parse_config_key(key)?;
    let value = servo_agent_core::parse_config_value(value);
    if let Some(id) = plugin_switch(&path) {
        let Value::Bool(disabled) = value else {
            return Err(Fail::new(
                format!("{id}.disabled takes true or false, not {value}"),
                format!("pass true to turn {id} off, or false to turn it on"),
            ));
        };
        return toggle(&id, !disabled).map(|toggled| switched(&path, toggled));
    }
    locate(&path)?;
    let edit = servo_agent_core::set_user_config_key_if(sources, &path, &value, |candidate| {
        validate(sources, &user_path(sources)?, candidate)
    })?;
    Ok(change(&path, edit))
}

/// Remove `key` from the user config and say when that applies.
pub(crate) fn unset(
    sources: &Sources,
    key: &str,
    toggle: impl FnOnce(&str, bool) -> Result<PluginToggle, Fail>,
) -> Result<ConfigChange, Fail> {
    let path = servo_agent_core::parse_config_key(key)?;
    if let Some(id) = plugin_switch(&path) {
        return toggle(&id, true).map(|toggled| switched(&path, toggled));
    }
    let user = servo_agent_core::read_user_config(sources)?;
    if user.get(&path).is_none() {
        // Refused only when absent: a key this build no longer reads is still
        // one the person can remove.
        locate(&path)?;
    }
    let edit = servo_agent_core::unset_user_config_key_if(sources, &path, |candidate| {
        validate(sources, &user_path(sources)?, candidate)
    })?;
    Ok(change(&path, edit))
}

/// Edit the whole user config in `editor` and say when each changed key applies.
///
/// The editor works on a draft beside the config rather than on the config: a
/// half-written file must never be what the next `servo` reads, and a draft that
/// does not validate is kept for the person to fix rather than thrown away. No
/// lock is held while the editor is open; the write checks that the config is
/// still what the draft was made from.
pub(crate) fn edit(sources: &Sources, editor: &str) -> Result<String, Fail> {
    let path = user_path(sources)?;
    // A config that no longer parses is exactly the one a person opens an editor
    // to fix, so a parse failure falls back to the text alone.
    let (before, earlier) = match servo_agent_core::read_user_config(sources) {
        Ok(user) => (user.text, user.settings),
        Err(_) => match std::fs::read_to_string(&path) {
            Ok(text) => (Some(text), Value::Object(serde_json::Map::new())),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                (None, Value::Object(serde_json::Map::new()))
            }
            Err(error) => {
                return Err(Fail::new(
                    format!("{} could not be read: {error}", path.display()),
                    "check the file's permissions",
                ));
            }
        },
    };
    let seed = before.clone().unwrap_or_else(|| NEW_CONFIG_FILE.to_owned());
    let draft = draft_path(&path);
    write_draft(&draft, &seed)?;
    let status = open_editor(editor, &draft);
    let status = match status {
        Ok(status) => status,
        Err(error) => {
            let _ = std::fs::remove_file(&draft);
            return Err(Fail::new(
                format!("the editor {editor} could not be started: {error}"),
                "check $VISUAL or $EDITOR",
            ));
        }
    };
    if !status.success() {
        let _ = std::fs::remove_file(&draft);
        return Err(Fail::new(
            format!(
                "the editor exited with {}; {} was not changed",
                exit(status),
                path.display()
            ),
            "save and quit the editor normally to keep your edits",
        ));
    }
    let edited = std::fs::read_to_string(&draft).map_err(|error| {
        Fail::new(
            format!("the draft {} could not be read: {error}", draft.display()),
            format!("{} was not changed", path.display()),
        )
    })?;
    if edited == seed {
        let _ = std::fs::remove_file(&draft);
        return Ok(format!("No changes to {}\n", path.display()));
    }
    let kept = format!("; your edit is kept in {}", draft.display());
    let mut after = Value::Null;
    let written = servo_agent_core::replace_user_config_if(
        sources,
        before.as_deref(),
        &edited,
        &draft,
        |candidate| {
            after = candidate.clone();
            validate(sources, &draft, candidate)
        },
    )
    .map_err(|fail| fail.hint_more(&kept))?;
    let _ = std::fs::remove_file(&draft);
    let mut text = format!("Wrote {}\n", written.path.display());
    let mut by_timing: BTreeMap<ConfigApply, Vec<String>> = BTreeMap::new();
    for key in servo_agent_core::changed_config_keys(&earlier, &after) {
        by_timing
            .entry(servo_agent_core::config_applies(&key))
            .or_default()
            .push(servo_agent_core::config_key_text(&key).to_string());
    }
    for (timing, keys) in by_timing {
        text.push_str(&format!(
            "Applies: {} ({})\n",
            timing.as_str(),
            keys.join(", ")
        ));
    }
    Ok(text)
}

/// `$VISUAL`, else `$EDITOR`; an empty value counts as unset.
pub(crate) fn editor(env: &BTreeMap<String, String>) -> Option<String> {
    ["VISUAL", "EDITOR"]
        .iter()
        .filter_map(|name| env.get(*name))
        .find(|value| !value.trim().is_empty())
        .cloned()
}

/// Run `editor` on `file` the way a shell would, so an editor configured with
/// arguments (`code --wait`) works, while the path is passed as an argument and
/// never pasted into the command text.
pub(crate) fn open_editor(editor: &str, file: &Path) -> std::io::Result<ExitStatus> {
    // The editor is the owner's, and runs where they are.
    let here = std::env::current_dir()?;
    std::process::Command::new(servo_agent_plugin_sdk::helpers::program::find("sh", &here)?)
        .env(
            "PATH",
            servo_agent_plugin_sdk::helpers::program::search_path(&here),
        )
        .arg("-c")
        .arg(format!("{editor} \"$1\""))
        .arg("sh")
        .arg(file)
        .status()
}

pub(crate) fn exit(status: ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("status {code}"),
        None => "a signal".to_owned(),
    }
}

/// Where the draft of an edit to `config` goes: beside it, so it lives in the
/// same private directory, with a `.json` extension an editor recognises.
fn draft_path(config: &Path) -> PathBuf {
    let stem = config
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("config");
    config.with_file_name(format!("{stem}.edit-{}.json", std::process::id()))
}

/// Write the draft readable by its owner alone, as the config itself is.
fn write_draft(draft: &Path, text: &str) -> Result<(), Fail> {
    let failed = |error: std::io::Error| {
        Fail::new(
            format!(
                "the draft {} could not be written: {error}",
                draft.display()
            ),
            "check that the config's directory is writable by you",
        )
    };
    if let Some(parent) = draft.parent() {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        builder.create(parent).map_err(failed)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(draft).map_err(failed)?;
    file.write_all(text.as_bytes()).map_err(failed)
}

/// The id of the installed plugin whose `disabled` switch `key` names.
fn plugin_switch(key: &[String]) -> Option<String> {
    match key {
        [id, field] if field == "disabled" && installed(id) => Some(id.clone()),
        _ => None,
    }
}

/// The path of `key`, for the config of a project. One to set has to be a key that this
/// build reads, and one to take out can be left from another.
pub(crate) fn project_key(key: &str, sets: bool) -> Result<Vec<String>, Fail> {
    let path = servo_agent_core::parse_config_key(key)?;
    if sets {
        locate(&path)?;
    }
    Ok(path)
}

/// Refuse a key this build does not read, or one under a plugin it does not have.
fn locate(key: &[String]) -> Result<(), Fail> {
    match servo_agent_core::locate_config_key(key)? {
        ConfigKeyOwner::Core => Ok(()),
        ConfigKeyOwner::Plugin(id) if installed(&id) => Ok(()),
        ConfigKeyOwner::Plugin(id) => {
            let ids: Vec<String> = plugins::builtins()
                .iter()
                .map(|plugin| plugin.manifest().id.to_string())
                .collect();
            Err(Fail::new(
                format!("{id} is neither a config key nor a plugin this build has"),
                format!("check its spelling; the plugins are {}", ids.join(", ")),
            ))
        }
    }
}

fn installed(id: &str) -> bool {
    plugins::builtins()
        .iter()
        .any(|plugin| plugin.manifest().id == id)
}

/// Validate a candidate user file as the next `servo` would read it, alone: its
/// shape and values, then the plugins against it.
pub(crate) fn validate(sources: &Sources, source: &Path, candidate: &Value) -> Result<(), Fail> {
    let unwritten = |fail: Fail| fail.hint_more("; nothing was written");
    let setup = servo_agent_core::check_user_settings(sources, source, candidate)
        .map_err(|error| unwritten(error.into()))?;
    plugins::check_settings(&setup.plugins, &setup.runtime, &setup.pricing, sources)
        .map_err(|error| unwritten(app::fail_plugin(error)))
}

pub(crate) fn user_path(sources: &Sources) -> Result<PathBuf, Fail> {
    sources.user_config.clone().ok_or_else(|| {
        Fail::new(
            "there is no user config file",
            "set SERVO_CONFIG or SERVO_HOME, or make sure HOME is set",
        )
    })
}

pub(crate) fn change(key: &[String], edit: servo_agent_core::ConfigEdit) -> ConfigChange {
    ConfigChange::new(
        servo_agent_core::config_key_text(key),
        servo_agent_core::config_applies(key),
    )
    .with_config_path(Some(edit.path.display().to_string()))
    .with_changed(edit.changed)
}

fn switched(key: &[String], toggle: PluginToggle) -> ConfigChange {
    ConfigChange::new(servo_agent_core::config_key_text(key), toggle.apply.into())
        .with_config_path(toggle.config_path)
        .with_changed(toggle.changed)
}

/// What `set` or `unset` did, in two lines: the change, and when it applies.
fn report(change: &ConfigChange, setting: bool) -> String {
    let file = change
        .config_path
        .as_deref()
        .map(|path| format!(" in {path}"))
        .unwrap_or_default();
    let what = match (setting, change.changed) {
        (true, true) => format!("Set {}{file}", change.key),
        (true, false) => format!("{} already holds that value{file}", change.key),
        (false, true) => format!("Removed {}{file}", change.key),
        (false, false) => format!("{} was not set{file}", change.key),
    };
    if change.changed {
        format!("{what}\nApplies: {}\n", change.apply.as_str())
    } else {
        format!("{what}\n")
    }
}

/// A value as `get` prints it: a string as it is, so a script reads the text,
/// and anything else as JSON.
fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn table(entries: &[ConfigEntry]) -> String {
    crate::table::render(
        vec![
            column("KEY", Gives::Nothing),
            column("VALUE", Gives::TwoLines),
        ],
        entries
            .iter()
            .map(|entry| vec![entry.key.clone(), entry.value.to_string()])
            .collect(),
    )
}

#[cfg(test)]
mod tests;

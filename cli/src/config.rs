//! `servo config`: read and write the user config file.
//!
//! The operations are shared with the terminal surface's `/config`, which reaches
//! them through the session manager, so both surfaces refuse, validate, and
//! report the same way. Only the user file is read or written: a project's
//! `.servo.json` is never touched, and `-c` and the environment are not shown,
//! because this is the file a `set` changes.

use std::collections::BTreeMap;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;

use serde_json::Value;
use servo_agent_core::{ConfigKeyOwner, Sources};
use servo_agent_sdk::{ConfigApply, ConfigChange, ConfigEntry, PluginToggle};

use crate::app;
use crate::args::{ConfigArgs, Fail};
use crate::out::Out;
use crate::plugins;

/// Run one `servo config` command and return the exit code.
pub(crate) fn run(args: ConfigArgs) -> Result<u8, Fail> {
    let sources = Sources::from_process()?;
    let toggle = |id: &str, enabled: bool| plugins::toggle(id, enabled);
    let mut out = Out::stdout();
    match args {
        ConfigArgs::Get { key } => Ok(match get(&sources, &key)? {
            Some(value) => {
                out.line(plain(&value))?;
                0
            }
            // Nothing on stdout, as `servo secret get` does for a missing name:
            // a script reads the exit code.
            None => 1,
        }),
        ConfigArgs::List { json } => {
            let entries = entries(&sources)?;
            if json {
                for entry in &entries {
                    out.line(
                        serde_json::json!({ "key": entry.key, "value": entry.value }).to_string(),
                    )?;
                    if out.is_closed() {
                        break;
                    }
                }
            } else if entries.is_empty() {
                out.line(crate::style::stdout(format_args!(
                    "`{}` sets nothing",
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
                    "neither `$VISUAL` nor `$EDITOR` names an editor",
                    "set one, such as `EDITOR=vi`, or use `servo config set`",
                )
            })?;
            out.text(crate::style::stdout(edit(&sources, &editor)?))?;
            Ok(0)
        }
    }
}

/// Every leaf the user config sets, in key order.
pub(crate) fn entries(sources: &Sources) -> Result<Vec<ConfigEntry>, Fail> {
    let user = servo_agent_core::read_user_config(sources)?;
    Ok(user
        .entries()
        .into_iter()
        .map(|(key, value)| ConfigEntry {
            key: servo_agent_core::config_key_text(&key),
            value,
        })
        .collect())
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
                format!("`{id}.disabled` takes `true` or `false`, not {value}"),
                format!("pass `true` to turn `{id}` off, or `false` to turn it on"),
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
                    format!("`{}` could not be read: {error}", path.display()),
                    "check the file's permissions",
                ));
            }
        },
    };
    let seed = before.clone().unwrap_or_else(|| "{\n}\n".to_owned());
    let draft = draft_path(&path);
    write_draft(&draft, &seed)?;
    let status = open_editor(editor, &draft);
    let status = match status {
        Ok(status) => status,
        Err(error) => {
            let _ = std::fs::remove_file(&draft);
            return Err(Fail::new(
                format!("the editor `{editor}` could not be started: {error}"),
                "check `$VISUAL` or `$EDITOR`",
            ));
        }
    };
    if !status.success() {
        let _ = std::fs::remove_file(&draft);
        return Err(Fail::new(
            format!(
                "the editor exited with {}; `{}` was not changed",
                exit(status),
                path.display()
            ),
            "save and quit the editor normally to keep your edits",
        ));
    }
    let edited = std::fs::read_to_string(&draft).map_err(|error| {
        Fail::new(
            format!("the draft `{}` could not be read: {error}", draft.display()),
            format!("`{}` was not changed", path.display()),
        )
    })?;
    if edited == seed {
        let _ = std::fs::remove_file(&draft);
        return Ok(format!("No changes to `{}`\n", path.display()));
    }
    let kept = format!("; your edit is kept in `{}`", draft.display());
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
    let mut text = format!("Wrote `{}`\n", written.path.display());
    let mut by_timing: BTreeMap<ConfigApply, Vec<String>> = BTreeMap::new();
    for key in servo_agent_core::changed_config_keys(&earlier, &after) {
        by_timing
            .entry(servo_agent_core::config_applies(&key))
            .or_default()
            .push(format!("`{}`", servo_agent_core::config_key_text(&key)));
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
fn editor(env: &BTreeMap<String, String>) -> Option<String> {
    ["VISUAL", "EDITOR"]
        .iter()
        .filter_map(|name| env.get(*name))
        .find(|value| !value.trim().is_empty())
        .cloned()
}

/// Run `editor` on `file` the way a shell would, so an editor configured with
/// arguments (`code --wait`) works, while the path is passed as an argument and
/// never pasted into the command text.
fn open_editor(editor: &str, file: &Path) -> std::io::Result<ExitStatus> {
    std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("{editor} \"$1\""))
        .arg("sh")
        .arg(file)
        .status()
}

fn exit(status: ExitStatus) -> String {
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
                "the draft `{}` could not be written: {error}",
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

/// Refuse a key this build does not read, or one under a plugin it does not have.
fn locate(key: &[String]) -> Result<(), Fail> {
    match servo_agent_core::locate_config_key(key)? {
        ConfigKeyOwner::Core => Ok(()),
        ConfigKeyOwner::Plugin(id) if installed(&id) => Ok(()),
        ConfigKeyOwner::Plugin(id) => {
            let ids: Vec<String> = plugins::builtins()
                .iter()
                .map(|plugin| format!("`{}`", plugin.manifest().id))
                .collect();
            Err(Fail::new(
                format!("`{id}` is neither a config key nor a plugin this build has"),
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
fn validate(sources: &Sources, source: &Path, candidate: &Value) -> Result<(), Fail> {
    let unwritten = |fail: Fail| fail.hint_more("; nothing was written");
    let setup = servo_agent_core::check_user_settings(sources, source, candidate)
        .map_err(|error| unwritten(error.into()))?;
    plugins::check_settings(&setup.plugins, &setup.runtime, &setup.pricing, sources)
        .map_err(|error| unwritten(app::fail_plugin(error)))
}

fn user_path(sources: &Sources) -> Result<PathBuf, Fail> {
    sources.user_config.clone().ok_or_else(|| {
        Fail::new(
            "there is no user config file",
            "set `SERVO_CONFIG` or `SERVO_HOME`, or make sure `HOME` is set",
        )
    })
}

fn change(key: &[String], edit: servo_agent_core::ConfigEdit) -> ConfigChange {
    ConfigChange {
        key: servo_agent_core::config_key_text(key),
        config_path: Some(edit.path.display().to_string()),
        changed: edit.changed,
        apply: servo_agent_core::config_applies(key),
    }
}

fn switched(key: &[String], toggle: PluginToggle) -> ConfigChange {
    ConfigChange {
        key: servo_agent_core::config_key_text(key),
        config_path: toggle.config_path,
        changed: toggle.changed,
        apply: toggle.apply.into(),
    }
}

/// What `set` or `unset` did, in two lines: the change, and when it applies.
fn report(change: &ConfigChange, setting: bool) -> String {
    let file = change
        .config_path
        .as_deref()
        .map(|path| format!(" in `{path}`"))
        .unwrap_or_default();
    let what = match (setting, change.changed) {
        (true, true) => format!("Set `{}`{file}", change.key),
        (true, false) => format!("`{}` already holds that value{file}", change.key),
        (false, true) => format!("Removed `{}`{file}", change.key),
        (false, false) => format!("`{}` was not set{file}", change.key),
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
        vec!["KEY".to_owned(), "VALUE".to_owned()],
        entries
            .iter()
            .map(|entry| vec![entry.key.clone(), entry.value.to_string()])
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use servo_agent_sdk::{PluginApply, PluginContributionsListing, PluginListing};
    use std::cell::RefCell;
    use std::fs;

    /// A home whose user config holds `text`, and the sources that read it.
    fn home(text: Option<&str>) -> (tempfile::TempDir, Sources, PathBuf) {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("home/config.json");
        if let Some(text) = text {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
        }
        let sources = Sources::new(dir.path()).with_user_config(&path);
        (dir, sources, path)
    }

    fn no_toggle(_: &str, _: bool) -> Result<PluginToggle, Fail> {
        panic!("only a plugin's `disabled` key is a toggle")
    }

    fn toggled(id: &str, changed: bool, apply: PluginApply) -> PluginToggle {
        PluginToggle {
            plugin: PluginListing {
                id: id.to_owned(),
                version: "1".to_owned(),
                description: String::new(),
                enabled: true,
                required: false,
                owns_frontend: false,
                contributions: PluginContributionsListing::default(),
            },
            config_path: Some("/home/config.json".to_owned()),
            changed,
            apply,
        }
    }

    #[test]
    fn get_reads_a_set_key_and_tells_unset_from_unknown() {
        let (_dir, sources, _) = home(Some(
            r#"{"tui": {"bash_verbosity": "output"}, "compaction": {"auto": true}}"#,
        ));
        assert_eq!(
            get(&sources, "tui.bash_verbosity").unwrap(),
            Some(json!("output"))
        );
        assert_eq!(
            get(&sources, "tui").unwrap(),
            Some(json!({"bash_verbosity": "output"}))
        );
        assert_eq!(get(&sources, "compaction.auto").unwrap(), Some(json!(true)));
        assert_eq!(get(&sources, "tui.transcript_verbosity").unwrap(), None);
        assert_eq!(
            get(&sources, "compaction.auto_threshold_percent").unwrap(),
            None
        );
        let typo = get(&sources, "tui.bash_verbosty").unwrap_err();
        assert!(
            typo.to_string().contains("not a key this build reads"),
            "{typo}"
        );
        let stranger = get(&sources, "nosuch.key").unwrap_err();
        assert!(
            stranger
                .message()
                .contains("neither a config key nor a plugin"),
            "{}",
            stranger.message()
        );
        assert!(
            stranger.message().contains("`compaction`"),
            "{}",
            stranger.message()
        );
        let malformed = get(&sources, "a..b").unwrap_err();
        assert!(
            malformed.to_string().contains("empty key segment"),
            "{malformed}"
        );
    }

    #[test]
    fn entries_list_every_leaf_with_a_dotted_id_quoted() {
        let (_dir, sources, _) = home(Some(
            r#"{"providers": {"o": {"models": {"gpt-4.1": {"context_window": 9}}}}, "bash": {}}"#,
        ));
        let listed = entries(&sources).unwrap();
        assert_eq!(
            listed,
            vec![
                ConfigEntry {
                    key: "bash".to_owned(),
                    value: json!({})
                },
                ConfigEntry {
                    key: r#"providers.o.models."gpt-4.1".context_window"#.to_owned(),
                    value: json!(9)
                },
            ]
        );
        assert!(table(&listed).contains("KEY"));
        let (_dir, missing, _) = home(None);
        assert!(entries(&missing).unwrap().is_empty());
    }

    #[test]
    fn set_writes_the_value_keeping_the_file_and_says_when_it_applies() {
        let (_dir, sources, path) = home(Some("{\n  // mine\n}\n"));
        let change = set(&sources, "tui.bash_verbosity", "output", no_toggle).unwrap();
        assert_eq!(change.key, "tui.bash_verbosity");
        assert!(change.changed);
        assert_eq!(change.apply, ConfigApply::NextSession);
        assert_eq!(
            change.config_path.as_deref(),
            Some(path.display().to_string().as_str())
        );
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("// mine"), "{text}");
        assert_eq!(
            get(&sources, "tui.bash_verbosity").unwrap(),
            Some(json!("output"))
        );
        let again = set(&sources, "tui.bash_verbosity", "output", no_toggle).unwrap();
        assert!(!again.changed);
        let number = set(&sources, "bash.default_timeout_s", "30", no_toggle).unwrap();
        assert_eq!(number.apply, ConfigApply::Reload);
        assert_eq!(
            get(&sources, "bash.default_timeout_s").unwrap(),
            Some(json!(30))
        );
    }

    #[test]
    fn session_auto_title_sets_gets_and_unsets_for_the_next_session() {
        let (_dir, sources, path) = home(Some("{}"));
        let set_change = set(&sources, "session.auto_title", "false", no_toggle).unwrap();
        assert!(set_change.changed);
        assert_eq!(set_change.apply, ConfigApply::NextSession);
        assert_eq!(
            get(&sources, "session.auto_title").unwrap(),
            Some(json!(false))
        );
        let unset_change = unset(&sources, "session.auto_title", no_toggle).unwrap();
        assert!(unset_change.changed);
        assert_eq!(unset_change.apply, ConfigApply::NextSession);
        assert_eq!(get(&sources, "session.auto_title").unwrap(), None);
        assert!(!fs::read_to_string(&path).unwrap().contains("auto_title"));
    }

    #[test]
    fn set_creates_a_missing_file() {
        let (_dir, sources, path) = home(None);
        set(
            &sources,
            "telemetry.otlp.endpoint",
            "http://localhost:4317",
            no_toggle,
        )
        .unwrap();
        assert!(path.exists());
        assert_eq!(
            set(
                &sources,
                "telemetry.otlp.include_content",
                "true",
                no_toggle
            )
            .unwrap()
            .apply,
            ConfigApply::NextSession
        );
    }

    #[test]
    fn a_refused_value_leaves_the_file_and_says_nothing_was_written() {
        let (_dir, sources, path) = home(Some("{ \"bash\": {} }\n"));
        for (key, value, problem) in [
            ("bash.default_timeout_s", "soon", "whole number"),
            ("tui.bash_verbosity", "loud", "tui.bash_verbosity"),
            ("compaction.auto_threshold_percent", "101", "`compaction`"),
            ("tui.bash_verbosty", "output", "not a key this build reads"),
            ("nosuch.key", "1", "neither a config key nor a plugin"),
        ] {
            let fail = set(&sources, key, value, no_toggle).unwrap_err();
            assert!(
                fail.message().contains(problem),
                "{key}: {}",
                fail.message()
            );
        }
        let fail = set(&sources, "bash.default_timeout_s", "soon", no_toggle).unwrap_err();
        assert!(
            fail.message().contains("nothing was written"),
            "{}",
            fail.message()
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "{ \"bash\": {} }\n");
    }

    #[test]
    fn a_plugin_switch_goes_through_the_plugin_toggle() {
        let (_dir, sources, path) = home(Some("{}"));
        let asked = RefCell::new(Vec::new());
        let toggle = |id: &str, enabled: bool| {
            asked.borrow_mut().push((id.to_owned(), enabled));
            Ok(toggled(id, true, PluginApply::NextSession))
        };
        let off = set(&sources, "compaction.disabled", "true", toggle).unwrap();
        assert_eq!(off.apply, ConfigApply::NextSession);
        assert_eq!(off.key, "compaction.disabled");
        set(&sources, "compaction.disabled", "false", |id, enabled| {
            toggle(id, enabled)
        })
        .unwrap();
        unset(&sources, "compaction.disabled", |id, enabled| {
            toggle(id, enabled)
        })
        .unwrap();
        assert_eq!(
            asked.into_inner(),
            vec![
                ("compaction".to_owned(), false),
                ("compaction".to_owned(), true),
                ("compaction".to_owned(), true),
            ]
        );
        let not_bool = set(&sources, "compaction.disabled", "yes", no_toggle).unwrap_err();
        assert!(
            not_bool.message().contains("takes `true` or `false`"),
            "{}",
            not_bool.message()
        );
        let refused = set(&sources, "core.disabled", "true", |_, _| {
            Err(Fail::new("the core plugin cannot be disabled", "leave it"))
        })
        .unwrap_err();
        assert!(refused.message().contains("cannot be disabled"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
    }

    #[test]
    fn a_write_that_disables_the_secret_store_a_provider_reads_its_key_from_is_refused() {
        // `mock` names no key variable, so its key is the keychain secret.
        let (_dir, sources, path) = home(Some(
            r#"{"model": {"default": "mock/m"}, "providers": {"mock": {"base_url": "http://x"}}}"#,
        ));
        let before = fs::read_to_string(&path).unwrap();
        let fail = set(&sources, "secrets", r#"{"disabled": true}"#, no_toggle).unwrap_err();
        assert!(
            fail.message()
                .contains("provider `mock` reads its key from"),
            "{}",
            fail.message()
        );
        assert!(
            fail.message().contains("nothing was written"),
            "{}",
            fail.message()
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), before);
        // With the key in a variable, nothing depends on the store.
        let (_dir, sources, _) = home(Some(
            r#"{"model": {"default": "mock/m"}, "providers": {"mock": {"base_url": "http://x", "api_key_env": "K"}}}"#,
        ));
        set(&sources, "secrets", r#"{"disabled": true}"#, no_toggle).unwrap();
    }

    #[test]
    fn unset_removes_a_key_and_leaves_an_absent_one_alone() {
        let (_dir, sources, path) = home(Some(
            "{ \"tui\": { \"bash_verbosity\": \"output\" } } // end\n",
        ));
        let removed = unset(&sources, "tui.bash_verbosity", no_toggle).unwrap();
        assert!(removed.changed);
        assert_eq!(removed.apply, ConfigApply::NextSession);
        assert!(fs::read_to_string(&path).unwrap().contains("// end"));
        let absent = unset(&sources, "tui.bash_verbosity", no_toggle).unwrap();
        assert!(!absent.changed);
        let typo = unset(&sources, "tui.bash_verbosty", no_toggle).unwrap_err();
        assert!(
            typo.to_string().contains("not a key this build reads"),
            "{typo}"
        );
    }

    #[test]
    fn unset_removes_a_key_this_build_no_longer_reads() {
        let (_dir, sources, _) = home(Some(r#"{"tui": {"commands": "output"}}"#));
        let removed = unset(&sources, "tui.commands", no_toggle).unwrap();
        assert!(removed.changed);
        assert_eq!(entries(&sources).unwrap()[0].value, json!({}));
    }

    #[test]
    fn a_change_reports_what_it_did_and_when_it_applies() {
        let change = |changed| ConfigChange {
            key: "bash.default_timeout_s".to_owned(),
            config_path: Some("/h/config.json".to_owned()),
            changed,
            apply: ConfigApply::Reload,
        };
        assert_eq!(
            report(&change(true), true),
            "Set `bash.default_timeout_s` in `/h/config.json`\nApplies: after /reload\n"
        );
        assert_eq!(
            report(&change(false), true),
            "`bash.default_timeout_s` already holds that value in `/h/config.json`\n"
        );
        assert_eq!(
            report(&change(true), false),
            "Removed `bash.default_timeout_s` in `/h/config.json`\nApplies: after /reload\n"
        );
        assert_eq!(
            report(&change(false), false),
            "`bash.default_timeout_s` was not set in `/h/config.json`\n"
        );
        assert_eq!(plain(&json!("text")), "text");
        assert_eq!(plain(&json!(["a", 1])), r#"["a",1]"#);
    }

    #[test]
    fn the_editor_is_visual_then_editor_skipping_empty_ones() {
        let env = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect::<BTreeMap<String, String>>()
        };
        assert_eq!(
            editor(&env(&[("VISUAL", "code --wait"), ("EDITOR", "vi")])).as_deref(),
            Some("code --wait")
        );
        assert_eq!(
            editor(&env(&[("VISUAL", " "), ("EDITOR", "vi")])).as_deref(),
            Some("vi")
        );
        assert_eq!(editor(&env(&[])), None);
        assert_eq!(
            draft_path(Path::new("/h/config.json")),
            PathBuf::from(format!("/h/config.edit-{}.json", std::process::id()))
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_edit_that_validates_is_written_and_reported_per_key() {
        let (dir, sources, path) = home(Some(
            "{\n  \"tui\": { \"bash_verbosity\": \"output\" }\n}\n",
        ));
        let replacement = dir.path().join("good.json");
        fs::write(
            &replacement,
            "{\n  // edited\n  \"bash\": { \"default_timeout_s\": 9 },\n  \"trust\": { \"deny_behavior\": \"no_config\" }\n}\n",
        )
        .unwrap();
        let said = edit(&sources, &format!("cp {}", replacement.display())).unwrap();
        assert!(said.starts_with("Wrote `"), "{said}");
        assert!(
            said.contains("Applies: after /reload (`bash.default_timeout_s`)"),
            "{said}"
        );
        assert!(
            said.contains("Applies: next session (`tui.bash_verbosity`)"),
            "{said}"
        );
        assert!(
            said.contains("Applies: restart (`trust.deny_behavior`)"),
            "{said}"
        );
        assert!(fs::read_to_string(&path).unwrap().contains("// edited"));
        assert!(!draft_path(&path).exists());
    }

    #[cfg(unix)]
    #[test]
    fn an_edit_left_alone_or_abandoned_changes_nothing() {
        let (_dir, sources, path) = home(Some("{}\n"));
        assert!(edit(&sources, "true").unwrap().starts_with("No changes"));
        let quit = edit(&sources, "false").unwrap_err();
        assert!(
            quit.message().contains("exited with status 1"),
            "{}",
            quit.message()
        );
        assert!(
            quit.message().contains("was not changed"),
            "{}",
            quit.message()
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "{}\n");
        assert!(!draft_path(&path).exists());
        let (_dir, missing, missing_path) = home(None);
        assert!(edit(&missing, "true").unwrap().starts_with("No changes"));
        assert!(!missing_path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn an_edit_that_does_not_validate_keeps_the_draft() {
        let (_dir, sources, path) = home(Some("{ broken\n"));
        let fail = edit(&sources, "printf '{\"tui\": {\"bash_verbosity\": 5}}' >").unwrap_err();
        let draft = draft_path(&path);
        assert!(
            fail.message().contains("your edit is kept in"),
            "{}",
            fail.message()
        );
        assert!(
            fail.message().contains(&draft.display().to_string()),
            "{}",
            fail.message()
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "{ broken\n");
        assert!(draft.exists());
        // A broken config can still be fixed through the editor.
        let fixed = edit(
            &sources,
            "printf '{\"tui\": {\"bash_verbosity\": \"output\"}}' >",
        )
        .unwrap();
        assert!(
            fixed.contains("Applies: next session (`tui.bash_verbosity`)"),
            "{fixed}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_edit_is_refused_when_the_config_changed_meanwhile() {
        let (_dir, sources, path) = home(Some("{}\n"));
        let editor = format!(
            "printf '{{\"a\": 1}}' > {}; printf '{{\"bash\": {{}}}}' >",
            path.display()
        );
        let fail = edit(&sources, &editor).unwrap_err();
        assert!(
            fail.message().contains("changed while it was being edited"),
            "{}",
            fail.message()
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "{\"a\": 1}");
        assert!(draft_path(&path).exists());
        let none = edit(&Sources::new(path.parent().unwrap()), "true").unwrap_err();
        assert!(
            none.message().contains("no user config file"),
            "{}",
            none.message()
        );
        let unstartable = edit(&sources, "/no/such/editor").unwrap_err();
        assert!(
            unstartable.message().contains("exited with status 127"),
            "{}",
            unstartable.message()
        );
    }
}

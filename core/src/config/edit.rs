//! Reading and changing the user's own config file.

use servo_agent_sdk::{CommandHook, ConfigDraft, StricterRule};

use super::*;

/// The user config file as it stands, for reading and editing it as a whole.
#[derive(Clone, Debug, PartialEq)]
pub struct UserConfig {
    /// Where it is.
    pub path: PathBuf,
    /// The text it holds, or `None` when there is no file.
    pub text: Option<String>,
    /// What the text parses to; an empty object when there is no file.
    pub settings: Value,
}

impl UserConfig {
    /// The value the file sets at `key`, if it sets one.
    #[must_use]
    pub fn get(&self, key: &[String]) -> Option<&Value> {
        key.iter()
            .try_fold(&self.settings, |value, segment| value.get(segment))
    }

    /// Every leaf the file sets, in key order. An empty object is a leaf, so a
    /// block the person left empty is still listed.
    #[must_use]
    pub fn entries(&self) -> Vec<(Vec<String>, Value)> {
        let mut entries = Vec::new();
        collect_leaves(&self.settings, &mut Vec::new(), &mut entries);
        entries
    }
}

pub(super) fn collect_leaves(
    value: &Value,
    path: &mut Vec<String>,
    out: &mut Vec<(Vec<String>, Value)>,
) {
    match value {
        Value::Object(map) if !map.is_empty() => {
            for (key, child) in map {
                path.push(key.clone());
                collect_leaves(child, path, out);
                path.pop();
            }
        }
        _ if !path.is_empty() => out.push((path.clone(), value.clone())),
        _ => {}
    }
}

/// The leaf keys whose value differs between two versions of a settings file,
/// in key order: what an edit of the whole file changed.
#[must_use]
pub fn changed_keys(before: &Value, after: &Value) -> Vec<Vec<String>> {
    let leaves = |value: &Value| {
        let mut entries = Vec::new();
        collect_leaves(value, &mut Vec::new(), &mut entries);
        entries.into_iter().collect::<BTreeMap<_, _>>()
    };
    let (before, after) = (leaves(before), leaves(after));
    let keys: BTreeSet<&Vec<String>> = before.keys().chain(after.keys()).collect();
    keys.into_iter()
        .filter(|key| before.get(*key) != after.get(*key))
        .cloned()
        .collect()
}

/// Read the user config file for `sources`.
pub fn read_user_config(sources: &Sources) -> Result<UserConfig, ConfigError> {
    let path = user_file(sources)?;
    let (text, settings) = write::read(path)?;
    Ok(UserConfig {
        path: path.to_path_buf(),
        text,
        settings,
    })
}

/// The nearest of the user's own files that sets `key`, which can be the one tools share.
pub fn user_file_setting(
    sources: &Sources,
    key: &[String],
) -> Result<Option<PathBuf>, ConfigError> {
    for path in sources.user_files().into_iter().rev() {
        let (_, settings) = write::read(&path)?;
        let mut here = Some(&settings);
        for name in key {
            here = here.and_then(|value| value.get(name));
        }
        if here.is_some() {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

/// Set `key` to `value` in the user config, writing only when `check` accepts
/// the whole file the edit produces. Comments, trailing commas, key order, and
/// the file mode are kept; a missing file and its directories are created
/// privately (0600/0700).
pub fn set_user_key_if<E: From<ConfigError>>(
    sources: &Sources,
    key: &[String],
    value: &Value,
    check: impl FnOnce(&Value) -> Result<(), E>,
) -> Result<ConfigEdit, E> {
    write::edit_key_if(user_file(sources)?, key, Some(value), check)
}

/// Remove `key` from the user config, like [`set_user_key_if`]. The block it
/// was in stays, even when it is left empty.
pub fn unset_user_key_if<E: From<ConfigError>>(
    sources: &Sources,
    key: &[String],
    check: impl FnOnce(&Value) -> Result<(), E>,
) -> Result<ConfigEdit, E> {
    write::edit_key_if(user_file(sources)?, key, None, check)
}

/// Set every one of `edits` in the user config in one write, like [`set_user_key_if`].
/// `check` is given what the file sets before and after.
pub fn set_user_keys_if<E: From<ConfigError>>(
    sources: &Sources,
    edits: Vec<(Vec<String>, Value)>,
    check: impl FnOnce(&Value, &Value) -> Result<(), E>,
) -> Result<ConfigEdit, E> {
    let edits: Vec<_> = edits
        .into_iter()
        .map(|(key, value)| (key, Some(value)))
        .collect();
    write::edit_keys_if(user_file(sources)?, &edits, check)
}

/// Replace the whole user config with `text`, as long as the file still holds
/// `expected` (what an editor was started on; `None` for no file) and `check`
/// accepts what `text` parses to. `source` names `text` in a syntax error.
pub fn replace_user_config_if<E: From<ConfigError>>(
    sources: &Sources,
    expected: Option<&str>,
    text: &str,
    source: &Path,
    check: impl FnOnce(&Value) -> Result<(), E>,
) -> Result<ConfigEdit, E> {
    write::replace_if(user_file(sources)?, expected, text, source, check)
}

/// The `SERVO_*` variables that override a setting, which a check of a file on
/// its own leaves out: a bad variable is the environment's problem, and must not
/// stop the file from being written.
pub(super) const ENV_OVERRIDES: &[&str] = &[
    "SERVO_MODEL",
    "SERVO_BASE_URL",
    "SERVO_API_KEY_ENV",
    "SERVO_LOG_LEVEL",
    "SERVO_THEME",
];

/// Validate `settings` as the whole user file at `source`, on its own.
///
/// It is checked as [`LoadedConfig::read`] checks a config, without resolving a
/// model or reading a key, and without the project files: a broken `.servo.json`
/// must not stop the person from fixing their own file. What it returns is what
/// the plugins are then checked against.
pub fn check_user_settings(
    sources: &Sources,
    source: &Path,
    settings: &Value,
) -> Result<PromptSetup, ConfigError> {
    experimental::refuse_unreleased(settings, source)?;
    schema::check_layer(settings, source, false)?;
    // What the shared file sets holds in the file that is checked too.
    let mut below = sources.user_files();
    below.retain(|path| Some(path) != sources.user_config.as_ref());
    let mut layers = read_user_layers(sources, &below)?;
    let applied = experimental::apply(sources, &layers.value, settings.clone(), source);
    layers.add_user(source, false, applied.value, &applied.origins);
    check_layers(sources, layers)
}

/// [`check_user_settings`] of settings whose `experimental` block was applied already.
pub(super) fn check_applied(
    sources: &Sources,
    source: &Path,
    settings: &Value,
) -> Result<PromptSetup, ConfigError> {
    schema::check_layer(settings, source, false)?;
    let mut origins = Origins::new();
    files::collect_origins(settings, &mut Vec::new(), source, &mut origins);
    // The candidate alone: no project layers, so its own block is the only layer.
    let layers = Layers {
        value: settings.clone(),
        origins: origins.clone(),
        sources: vec![files::LayerSource {
            scope: ConfigScope::User,
            shared: false,
            path: source.to_path_buf(),
            value: settings.clone(),
            origins,
        }],
        skipped: Vec::new(),
        waiting: Vec::new(),
    };
    check_layers(sources, layers)
}

fn check_layers(sources: &Sources, layers: Layers) -> Result<PromptSetup, ConfigError> {
    let env: BTreeMap<String, String> = sources
        .env
        .iter()
        .filter(|(name, _)| !ENV_OVERRIDES.contains(&name.as_str()))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    let candidate = Sources {
        env,
        ..sources.clone()
    };
    Ok(LoadedConfig::from_layers(candidate, layers)?.prompt_setup())
}

/// Set or clear `<id>.disabled` in the user config file for `sources`.
///
/// Missing directories and files are created privately (0700/0600); existing
/// comments, formatting, and file modes are preserved.
pub fn set_plugin_disabled(
    sources: &Sources,
    id: &str,
    disabled: bool,
) -> Result<ConfigEdit, ConfigError> {
    files::set_plugin_disabled(user_file(sources)?, id, disabled)
}

/// [`set_plugin_disabled`], refusing when `check` does. `check` runs under the
/// lock the edit is made under.
pub(crate) fn set_plugin_disabled_if<E: From<ConfigError>>(
    sources: &Sources,
    id: &str,
    disabled: bool,
    check: impl FnOnce() -> Result<(), E>,
) -> Result<ConfigEdit, E> {
    files::set_plugin_disabled_if(user_file(sources)?, id, disabled, check)
}

/// Keys inside a plugin's block that a surface may not write: the host owns the
/// first two, and the others are reserved for the subprocess host.
pub(super) const UNEDITABLE_PLUGIN_KEYS: &[&str] =
    &["disabled", "hook_timeout_s", "command", "args"];

/// Change one plugin's settings in the user config, or in the trusted project's.
///
/// `edit.path` is below the plugin's block. The write keeps the file's comments
/// and formatting, like [`set_plugin_disabled`]. A project edit needs a project
/// trust grant and a file the session's configuration reads: the project root's own
/// `.servo.json` when `edit.file` is absent, or one of the discovered files.
pub fn edit_plugin_setting(
    sources: &Sources,
    edit: &SettingEdit,
) -> Result<SettingEditReport, ConfigError> {
    let Some(first) = edit.path.first() else {
        return Err(ConfigError::global(
            "a setting edit names no key",
            "name the key below the plugin's block to change",
        ));
    };
    if UNEDITABLE_PLUGIN_KEYS.contains(&first.as_str()) {
        return Err(ConfigError::global(
            format!("{}.{first} cannot be changed this way", edit.plugin),
            "use servo plugin enable|disable for disabled; the other keys are the host's",
        ));
    }
    // A plugin's block is the only thing this writes. A core root named here would
    // put core settings into a file through the plugin door, and in a project file
    // leave one that the next load refuses.
    if !servo_agent_sdk::Manifest::is_valid_id(&edit.plugin)
        || schema::is_reserved_root(&edit.plugin)
    {
        return Err(ConfigError::global(
            format!(
                "{} is not a plugin whose settings can be edited",
                edit.plugin
            ),
            "name an installed plugin; core settings are changed in the config file directly",
        ));
    }
    let mut keys = vec![edit.plugin.clone()];
    keys.extend(edit.path.iter().cloned());
    let change = match &edit.change {
        SettingChange::Set(value) => files::Change::Set(value.clone()),
        SettingChange::Remove => files::Change::Remove,
        _ => {
            return Err(ConfigError::global(
                "unknown setting change",
                "use set or unset",
            ));
        }
    };
    let edited = match edit.scope {
        ConfigScope::User => {
            if edit.file.is_some() {
                return Err(ConfigError::global(
                    "a user setting edit names a file",
                    "leave the file out; the user config is the file",
                ));
            }
            files::edit_setting(user_file(sources)?, None, &keys, &change)?
        }
        ConfigScope::Project => {
            let store = TrustStore::for_env(&sources.env).map_err(trust_error)?;
            let trust = ProjectTrust::from(&*sources.review().map_err(trust_error)?);
            if !trust.is_trusted() {
                return Err(ConfigError::global(
                    format!(
                        "the project at {} is not trusted, so its config is not written",
                        trust.root().as_path().display()
                    ),
                    "run servo trust grant in the project first",
                ));
            }
            let discovered = files::project_files(&sources.cwd);
            let root_file = files::repository_root(&sources.cwd)
                .unwrap_or_else(|| sources.cwd.clone())
                .join(files::PROJECT_FILE);
            let file = match &edit.file {
                Some(file) if discovered.contains(file) || *file == root_file => file.clone(),
                Some(file) => {
                    return Err(ConfigError::global(
                        format!(
                            "{} is not a project file this session reads",
                            file.display()
                        ),
                        "name a .servo.json from the project root down to the working directory",
                    ));
                }
                None => root_file,
            };
            let lock_dir = store
                .path()
                .parent()
                .map(|home| home.join(servo_agent_sdk::LOCKS_DIR));
            if edit.keep_trust {
                edit_trusted(sources, &file, &keys, &change, |_| Ok(()))?
            } else {
                files::edit_setting(&file, lock_dir.as_deref(), &keys, &change)?
            }
        }
        _ => {
            return Err(ConfigError::global(
                "unknown config scope",
                "use user or project",
            ));
        }
    };
    Ok(SettingEditReport::new(edited.path).with_changed(edited.changed))
}

/// Set `key` to `value` in the `.servo.json` at the root of the project that `sources` is
/// in, or remove it, and keep the project trusted
/// ([ADR-0109](https://github.com/brandonburrus/servo/blob/main/spec/adr/0109-an-edit-in-an-app-keeps-trust.md)).
///
/// Only the person may ask for it. The project has to be trusted as it is. Nothing is
/// written that a session there would refuse to read, or that `check` refuses.
pub fn edit_project_key(
    sources: &Sources,
    key: &[String],
    value: Option<&Value>,
    check: impl Fn(&LoadedConfig) -> Result<(), ConfigError>,
) -> Result<ConfigEdit, ConfigError> {
    let root = files::repository_root(&sources.cwd).unwrap_or_else(|| sources.cwd.clone());
    let file = root.join(files::PROJECT_FILE);
    let change = match value {
        Some(value) => files::Change::Set(value.clone()),
        None => files::Change::Remove,
    };
    let accept = |text: &str| {
        let mut candidate = sources
            .clone()
            .with_project_config(ProjectConfigPolicy::RequireTrust);
        candidate.instead = Some((file.clone(), text.to_owned()));
        check(&LoadedConfig::read(&candidate)?)
    };
    edit_trusted(sources, &file, key, &change, accept)
}

/// What `rule` would write into the `.servo.json` at the root of the project that `sources`
/// is in. `None` when a rule there or of the owner's is as strict for the same commands.
pub fn draft_project_rule(
    sources: &Sources,
    rule: &StricterRule,
) -> Result<Option<ConfigDraft>, ConfigError> {
    let file = unlinked_project_file(sources)?;
    let glob = CommandGlob::parse(&rule.pattern).map_err(|error| {
        ConfigError::file(&file, error.to_string(), "name a command as it is typed")
    })?;
    let verdict = rule.verdict();
    let there = super::load_permissions_config(sources)?.commands;
    let is_as_strict = |one: &CommandRule| one.glob == glob && one.verdict >= verdict;
    if there.iter().any(is_as_strict) {
        return Ok(None);
    }
    let key = ["permissions", "commands", &rule.pattern].map(str::to_owned);
    let change = files::Change::Set(Value::from(verdict.as_str()));
    let holds = |one: &CommandRule| one.verdict != PermissionVerdict::Allow;
    let draft = draft_of(sources, file, &key, &change)?;
    Ok(draft.map(|draft| draft.with_is_first(!there.iter().any(holds))))
}

/// The `.servo.json` at the root of the project that `sources` is in, when it is no link.
fn unlinked_project_file(sources: &Sources) -> Result<PathBuf, ConfigError> {
    let root = files::repository_root(&sources.cwd).unwrap_or_else(|| sources.cwd.clone());
    let file = root.join(files::PROJECT_FILE);
    if file.is_symlink() {
        return Err(ConfigError::file(
            &file,
            "is a link, which is not followed",
            "change the file that it leads to in an editor",
        ));
    }
    Ok(file)
}

/// What `change` at `key` makes of the project's `file`, when a session can read that.
fn draft_of(
    sources: &Sources,
    file: PathBuf,
    key: &[String],
    change: &files::Change,
) -> Result<Option<ConfigDraft>, ConfigError> {
    let Some((old, new)) = files::edited(&file, key, change)? else {
        return Ok(None);
    };
    let mut candidate = sources
        .clone()
        .with_project_config(ProjectConfigPolicy::RequireTrust);
    candidate.instead = Some((file.clone(), new.clone()));
    LoadedConfig::read(&candidate)?;
    Ok(Some(ConfigDraft::new(file, old, new)))
}

/// What `hook` would add to the `.servo.json` at the root of the project that `sources` is in.
/// `None` when it is there.
pub fn draft_project_hook(
    sources: &Sources,
    hook: &CommandHook,
) -> Result<Option<ConfigDraft>, ConfigError> {
    let file = unlinked_project_file(sources)?;
    let mut entry = serde_json::json!({
        "event": hook.event,
        "type": "command",
        "command": hook.command,
    });
    if !hook.args.is_empty() {
        entry["args"] = Value::from(hook.args.clone());
    }
    let key = ["hooks", "handlers"].map(str::to_owned);
    draft_of(sources, file, &key, &files::Change::Add(entry))
}

/// Write `hook` when that changes exactly what `draft` says, as [`add_project_rule`] does.
pub fn add_project_hook(
    sources: &Sources,
    hook: &CommandHook,
    draft: &ConfigDraft,
) -> Result<bool, ConfigError> {
    match draft_project_hook(sources, hook)?.as_ref() == Some(draft) {
        true => write_draft(sources, draft),
        false => Ok(false),
    }
}

/// Write `rule` when that changes exactly what `draft` says, and say whether it did. The
/// project stays trusted, as with [`edit_project_key`]. Only the person may ask for it.
pub fn add_project_rule(
    sources: &Sources,
    rule: &StricterRule,
    draft: &ConfigDraft,
) -> Result<bool, ConfigError> {
    match draft_project_rule(sources, rule)?.as_ref() == Some(draft) {
        true => write_draft(sources, draft),
        false => Ok(false),
    }
}

fn write_draft(sources: &Sources, draft: &ConfigDraft) -> Result<bool, ConfigError> {
    let store = TrustStore::for_env(&sources.env).map_err(trust_error)?;
    let home = store.path().parent().unwrap_or(Path::new("/"));
    let locks = home.join(servo_agent_sdk::LOCKS_DIR);
    replace_file(
        Some(sources),
        &locks,
        &draft.file,
        &draft.old,
        Some(&draft.new),
    )
}

/// Change the agent definition or `SKILL.md` at `file`, which has to be one of the project that
/// `sources` is in, from `old` to `new`, and say whether it still was as `old` says. The project stays
/// trusted, as with [`edit_project_key`]. Only the person may ask for it.
pub fn write_project_part(
    sources: &Sources,
    file: &Path,
    old: &Option<String>,
    new: &str,
) -> Result<bool, ConfigError> {
    let root = files::repository_root(&sources.cwd).unwrap_or_else(|| sources.cwd.clone());
    // The folder that the session is in can be reached through a link, and `file` without it.
    let real = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
    let root = if file.starts_with(&root) { root } else { real };
    let relative = file.strip_prefix(&root).ok().filter(|path| {
        let mut parts = path.components();
        parts.all(|part| matches!(part, std::path::Component::Normal(_)))
            && (crate::trust::is_agent(path) || crate::trust::is_skill(path))
    });
    let Some(relative) = relative else {
        return Err(ConfigError::file(
            file,
            "is not an agent definition or a skill of the project",
            "name a Markdown file in a folder such as .servo/agents, or a SKILL.md such as \
             .servo/skills/<name>/SKILL.md",
        ));
    };
    let mut on_the_way = root.clone();
    for part in relative.components() {
        on_the_way.push(part);
        if on_the_way.is_symlink() {
            return Err(ConfigError::file(
                &on_the_way,
                "is a link, which is not followed",
                "change the file that it leads to in an editor",
            ));
        }
    }
    let store = TrustStore::for_env(&sources.env).map_err(trust_error)?;
    let home = store.path().parent().unwrap_or(Path::new("/"));
    let locks = home.join(servo_agent_sdk::LOCKS_DIR);
    replace_file(Some(sources), &locks, file, old, Some(new))
}

/// Change a project file and keep the project trusted, when it is trusted with the file as it
/// was and nothing else changed meanwhile.
fn edit_trusted(
    sources: &Sources,
    file: &Path,
    keys: &[String],
    change: &files::Change,
    accept: impl Fn(&str) -> Result<(), ConfigError>,
) -> Result<files::ConfigEdit, ConfigError> {
    let store = TrustStore::for_env(&sources.env).map_err(trust_error)?;
    let lock_dir = store.path().parent();
    let lock_dir = lock_dir.map(|home| home.join(servo_agent_sdk::LOCKS_DIR));
    let lock_dir = lock_dir.as_deref();
    let mut before = None;
    let trusted = || {
        before = Some(still_trusted(sources, &store)?);
        Ok(())
    };
    let (edited, replaced) = files::edit_setting_if(file, lock_dir, keys, change, trusted, accept)?;
    let (Some(before), Some(replaced)) = (before, replaced) else {
        return Ok(edited);
    };
    keep_trust(
        sources,
        &store,
        &before,
        file,
        &replaced.old,
        Some(&replaced.new),
    )?;
    Ok(edited)
}

/// The project that `sources` is in, which is trusted as it is now.
fn still_trusted(sources: &Sources, store: &TrustStore) -> Result<ProjectContent, ConfigError> {
    if sources.in_chats() {
        return Err(ConfigError::global(
            "a chat has no project whose config could be written",
            "make it a project first",
        ));
    }
    // Read again, because a review can be older than the files.
    let content = ProjectContent::resolve(&sources.cwd).map_err(trust_error)?;
    match store.status(&content).map_err(trust_error)? {
        true => Ok(content),
        false => Err(ConfigError::global(
            format!(
                "the project at {} changed since it was trusted, so nothing in it is written",
                content.root()
            ),
            "look at the change and run servo trust grant in the project first",
        )),
    }
}

/// Trust the project as it is after `file` was changed from `old` to `new`, when that is all
/// that changed since `before`.
fn keep_trust(
    sources: &Sources,
    store: &TrustStore,
    before: &ProjectContent,
    file: &Path,
    old: &Option<String>,
    new: Option<&str>,
) -> Result<(), ConfigError> {
    let after = ProjectContent::resolve(&sources.cwd).map_err(trust_error)?;
    // The project's root has its links followed. A link at the end is a file of the project.
    let path = file
        .parent()
        .and_then(|dir| std::fs::canonicalize(dir).ok())
        .zip(file.file_name())
        .map_or_else(|| file.to_path_buf(), |(dir, name)| dir.join(name));
    if !before.changed_only(&after, &path, old.as_deref(), new) {
        return Err(ConfigError::global(
            format!(
                "{} was written, and something else in the project changed at the same time, \
                 so the project is no longer trusted",
                file.display()
            ),
            "look at the change and run servo trust grant in the project",
        ));
    }
    store.grant(&after).map_err(trust_error)?;
    Ok(())
}

/// Change the file at `file` from `old` to `new`, where `None` is no file, and say whether
/// it still was as `old` says. Nothing is written when it was not.
///
/// With `sources`, the file is one of the project that they are in, which has to be trusted
/// as it is and stays so, as with [`edit_project_key`]. Only the person may ask for it.
/// `file` is the file itself, never a link to one.
pub fn replace_file(
    sources: Option<&Sources>,
    lock_dir: &Path,
    file: &Path,
    old: &Option<String>,
    new: Option<&str>,
) -> Result<bool, ConfigError> {
    let _lock = files::lock_config(file, Some(lock_dir))?;
    let trusted = match sources {
        Some(sources) => {
            let store = TrustStore::for_env(&sources.env).map_err(trust_error)?;
            let before = still_trusted(sources, &store)?;
            Some((sources, store, before))
        }
        None => None,
    };
    let failed = |what: &str, error: std::io::Error| {
        let problem = format!("could not be {what}: {error}");
        ConfigError::file(
            file,
            problem,
            "check its permissions and those of its folder",
        )
    };
    let is = match std::fs::read_to_string(file) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(failed("read", error)),
    };
    if is != *old {
        return Ok(false);
    }
    match new {
        _ if new == old.as_deref() => return Ok(true),
        Some(new) => files::write_atomic(file, new)?,
        None => std::fs::remove_file(file).map_err(|error| failed("deleted", error))?,
    }
    if let Some((sources, store, before)) = trusted {
        keep_trust(sources, &store, &before, file, old, new)?;
    }
    Ok(true)
}

/// Approve one entry of a plugin's settings for the project `sources` is in, by the digest of
/// its definition. The project has to be trusted as it is now.
pub fn approve_plugin_entry(
    sources: &Sources,
    plugin: &str,
    name: &str,
    definition: &servo_agent_sdk::Sha256Hex,
) -> Result<bool, ConfigError> {
    // Walked again rather than taken from a review: an approval is kept, so a definition
    // that changed since it was read must not get one.
    let content = ProjectContent::resolve(&sources.cwd).map_err(trust_error)?;
    let store = TrustStore::for_env(&sources.env).map_err(trust_error)?;
    store
        .approve(&content, plugin, name, definition)
        .map_err(trust_error)
}

/// The user config file an edit for `sources` writes.
pub(super) fn user_file(sources: &Sources) -> Result<&Path, ConfigError> {
    sources.user_config.as_deref().ok_or_else(|| {
        ConfigError::global(
            "there is no user config file to edit",
            "set SERVO_CONFIG or SERVO_HOME, or make sure HOME is set",
        )
    })
}

#[cfg(feature = "fuzz")]
pub(crate) fn fuzz_jsonc_edit(
    text: &str,
    key: &[String],
    value: Option<&Value>,
) -> Result<String, String> {
    write::edit_text(text, key, value).map_err(|(kind, detail)| format!("{kind}: {detail}"))
}

#[cfg(feature = "fuzz")]
pub(crate) fn fuzz_jsonc_parse(text: &str) -> Result<String, String> {
    match files::parse_jsonc(text)? {
        Some(value) => Ok(value.to_string()),
        None => Ok(String::new()),
    }
}

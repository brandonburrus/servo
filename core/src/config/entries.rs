//! Adding a provider to the user config, and taking one out.

use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::PermissionMode;

use super::extract::{endpoint_for, routing_from};
use super::*;

/// A provider to add to the user config.
#[derive(Clone, Debug, PartialEq)]
pub struct NewProvider {
    /// What the config calls it.
    pub name: String,
    /// The built-in provider it is, which then supplies what is not said here.
    pub preset: Option<&'static Preset>,
    /// The API it is asked over.
    pub api: Option<String>,
    /// Where it is.
    pub base_url: Option<String>,
    /// The variable that holds its key. Without one the key is the secret
    /// `provider/<name>`, or none is needed.
    pub api_key_env: Option<String>,
    /// A model to name in its entry.
    pub model: Option<String>,
    /// Whether `model` is also the one new sessions start on.
    pub default: bool,
    /// The effort `model` is asked for when a session starts on it.
    pub effort: Option<String>,
    /// The model of it that reviews commands.
    pub reviewer: Option<String>,
    /// The permission mode of new sessions, which is written with it.
    pub permissions: Option<PermissionMode>,
}

impl NewProvider {
    /// The built-in provider `preset`, under its own name.
    #[must_use]
    pub fn of(preset: &'static Preset) -> Self {
        Self {
            name: preset.name.to_owned(),
            preset: Some(preset),
            api: None,
            base_url: None,
            api_key_env: None,
            model: None,
            default: false,
            effort: None,
            reviewer: None,
            permissions: None,
        }
    }

    /// What is written under `providers.<name>`.
    fn entry(&self) -> Value {
        let mut entry = Map::new();
        let mut set = |key: &str, value: Option<&str>| {
            if let Some(value) = value {
                entry.insert(key.to_owned(), json!(value));
            }
        };
        set("preset", self.preset.map(|preset| preset.name));
        set("api", self.api.as_deref());
        set("base_url", self.base_url.as_deref());
        set("api_key_env", self.api_key_env.as_deref());
        let effort = self.effort.as_deref();
        if let Some(model) = &self.model
            && (!(self.default || self.reviewer.as_ref() == Some(model)) || effort.is_some())
        {
            let profile = match effort {
                Some(effort) => json!({ "default_reasoning_effort": effort }),
                None => json!({}),
            };
            entry.insert("models".to_owned(), json!({ model: profile }));
        }
        Value::Object(entry)
    }

    /// The entry as an override of the config that is loaded, for what is known of its
    /// models before it is written.
    #[must_use]
    pub fn as_override(&self) -> Override {
        Override {
            key: vec!["providers".to_owned(), self.name.clone()],
            value: self.entry(),
        }
    }

    /// Where it will be asked for its models once it is added.
    ///
    /// # Errors
    ///
    /// The entry is not a provider the config could hold.
    pub fn endpoint(&self) -> Result<Endpoint, ConfigError> {
        let entry = routing_from(&self.name, &self.entry(), &Origins::new())?;
        let entry = ProviderConfig {
            api_key_env: self.api_key_env.clone(),
            ..entry
        };
        let providers = BTreeMap::from([(self.name.clone(), entry)]);
        endpoint_for(
            (&self.name, None),
            &providers,
            &BTreeMap::new(),
            false,
            &BTreeSet::new(),
        )
    }
}

/// Refuse a name that a model could not be written with, or that stands for something
/// else in the config.
///
/// # Errors
///
/// What is wrong with it.
pub fn check_provider_name(name: &str) -> Result<(), ConfigError> {
    let plain = !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-_.".contains(character));
    if plain {
        return Ok(());
    }
    Err(ConfigError::global(
        format!("{name:?} cannot be a provider's name"),
        "use up to 64 letters, digits, dots, dashes, and underscores",
    ))
}

/// Add `provider` to the user config in one write, when `check` accepts the whole file
/// that makes. Comments and order are kept.
///
/// # Errors
///
/// The name is taken or cannot be used, the file cannot be read or written, or
/// `check` refused.
pub fn add_provider<E: From<ConfigError>>(
    sources: &Sources,
    provider: &NewProvider,
    check: impl FnOnce(&Value) -> Result<(), E>,
) -> Result<ConfigEdit, E> {
    check_provider_name(&provider.name)?;
    let path = user_file(sources)?;
    let key = ["providers".to_owned(), provider.name.clone()];
    let taken = || {
        ConfigError::file(
            path,
            format!("already has a provider called {}", provider.name),
            format!(
                "choose another name, or remove it first with servo provider rm {}",
                provider.name
            ),
        )
    };
    let entry = provider.entry();
    let mut edits = vec![(key.to_vec(), Some(entry))];
    let default = provider.model.as_ref().filter(|_| provider.default);
    for (role, chosen) in [
        ("default", default),
        ("permissions", provider.reviewer.as_ref()),
    ] {
        if let Some(model) = chosen {
            edits.push((
                vec!["model".to_owned(), role.to_owned()],
                Some(json!(format!("{}/{model}", provider.name))),
            ));
        }
    }
    if let Some(mode) = provider.permissions {
        edits.push((
            vec!["permissions".to_owned(), "mode".to_owned()],
            Some(json!(mode.as_str())),
        ));
    }
    write::edit_keys_if(path, &edits, |before, after| {
        if before
            .get("providers")
            .and_then(|providers| providers.get(&provider.name))
            .is_some()
        {
            return Err(taken().into());
        }
        check(after)
    })
}

/// Set each of `settings`, a path below the block of `plugin` and its value, in the user
/// config in one write.
///
/// # Errors
///
/// One of them is not a plugin's to set, the file cannot be read or written, or this build
/// would refuse or ignore what the file then says.
pub fn save_plugin_settings(
    sources: &Sources,
    plugin: &str,
    settings: &[(Vec<String>, Value)],
) -> Result<ConfigEdit, ConfigError> {
    let is_plugin =
        servo_agent_plugin_sdk::Manifest::is_valid_id(plugin) && !schema::is_reserved_root(plugin);
    let is_free = |path: &[String]| {
        path.first()
            .is_some_and(|first| !edit::UNEDITABLE_PLUGIN_KEYS.contains(&first.as_str()))
    };
    if !is_plugin || !settings.iter().all(|(path, _)| is_free(path)) {
        return Err(ConfigError::global(
            format!("{plugin} cannot change these settings"),
            "change them in the config file directly",
        ));
    }
    let under = |path: &[String]| -> Vec<String> {
        std::iter::once(plugin.to_owned())
            .chain(path.to_vec())
            .collect()
    };
    let edits: Vec<_> = settings
        .iter()
        .map(|(path, value)| {
            let path = under(path);
            let names: Vec<&str> = path.iter().map(String::as_str).collect();
            (experimental::placed_path(&names), Some(value.clone()))
        })
        .collect();
    let file = user_file(sources)?;
    write::edit_keys_if(file, &edits, |_, after| {
        check_user_settings(sources, file, after)?;
        let none = super::load::Layers::default();
        let applied = experimental::apply(sources, &none, after.clone(), file, false).value;
        let holds = |(path, value): &(Vec<String>, Value)| {
            let found = under(path)
                .iter()
                .try_fold(&applied, |at, name| at.get(name));
            found == Some(value)
        };
        match settings.iter().all(holds) {
            true => Ok(()),
            false => Err(ConfigError::file(
                file,
                format!("would not have the settings of {plugin} apply"),
                "run servo doctor to see what is ignored",
            )),
        }
    })
}

/// Have new sessions start on `model`, which is `provider/model`, in one write, when `check`
/// accepts the whole file that makes. Without an `effort` that is left to the model.
///
/// # Errors
///
/// `model` names no provider, the file cannot be read or written, or `check` refused.
pub fn set_default_model<E: From<ConfigError>>(
    sources: &Sources,
    model: &str,
    effort: Option<&str>,
    check: impl FnOnce(&Value) -> Result<(), E>,
) -> Result<ConfigEdit, E> {
    let Some((provider, id)) = model
        .split_once('/')
        .filter(|(provider, id)| !provider.is_empty() && !id.is_empty())
    else {
        let problem = format!("{model:?} does not say which provider's model it is");
        return Err(ConfigError::global(problem, "write it as provider/model").into());
    };
    let path = [
        "providers",
        provider,
        "models",
        id,
        "default_reasoning_effort",
    ];
    let path: Vec<String> = path.map(str::to_owned).to_vec();
    let mut edits = vec![(
        vec!["model".to_owned(), "default".to_owned()],
        Some(json!(model)),
    )];
    // Taking out what is not there would leave empty blocks behind.
    if effort.is_some() || read_user_config(sources)?.get(&path).is_some() {
        edits.push((path, effort.map(|effort| json!(effort))));
    }
    write::edit_keys_if(user_file(sources)?, &edits, |_, after| check(after))
}

/// Have the provider called `name` take its key from the variable `variable`, or without one
/// from the secret `secret`, when `check` accepts the whole file that makes.
///
/// # Errors
///
/// The file cannot be read or written, or `check` refused.
pub fn set_provider_key<E: From<ConfigError>>(
    sources: &Sources,
    name: &str,
    key: &KeySource,
    check: impl FnOnce(&Value) -> Result<(), E>,
) -> Result<ConfigEdit, E> {
    let (variable, secret) = match key {
        KeySource::Env(variable) => (Some(variable), None),
        KeySource::Secret(secret) => (None, Some(secret)),
        KeySource::Unneeded => (None, None),
    };
    let user = read_user_config(sources)?;
    let mut edits = Vec::new();
    for (field, value) in [("api_key_env", variable), ("api_key_secret", secret)] {
        let path = ["providers", name, field].map(str::to_owned).to_vec();
        // Taking out what is not there would leave empty blocks behind.
        if value.is_some() || user.get(&path).is_some() {
            edits.push((path, value.map(|value| json!(value))));
        }
    }
    write::edit_keys_if(user_file(sources)?, &edits, |_, after| check(after))
}

/// Take the provider called `name` out of the user config, with everything set under
/// it, when `check` accepts the whole file that makes.
///
/// # Errors
///
/// The file has no such provider, a model role is served by it, the file cannot be
/// read or written, or `check` refused.
pub fn remove_provider<E: From<ConfigError>>(
    sources: &Sources,
    name: &str,
    check: impl FnOnce(&Value) -> Result<(), E>,
) -> Result<ConfigEdit, E> {
    let path = user_file(sources)?;
    let user = read_user_config(sources)?;
    let key = vec!["providers".to_owned(), name.to_owned()];
    if user.get(&key).is_none() {
        return Err(ConfigError::file(
            path,
            format!("has no provider called {name}"),
            "servo provider ls shows the ones in use",
        )
        .into());
    }
    write::edit_keys_if(path, &[(key, None)], |before, after| {
        let roles = roles_on(before, name);
        if !roles.is_empty() {
            return Err(ConfigError::file(
                path,
                format!("sets {} to a model of {name}", roles.join(" and ")),
                "choose another model there first, for example with servo config set",
            )
            .into());
        }
        check(after)
    })
}

/// The provider that serves the model `spec` names.
fn served_by(spec: &Value) -> Option<&str> {
    let spec = spec.as_str()?;
    match spec.split_once('/') {
        Some((provider, _)) => Some(provider),
        None => model::family(spec),
    }
}

/// The keys whose model is served by `provider`: those under `model`, and the backup
/// lists of other providers' models.
fn roles_on(settings: &Value, provider: &str) -> Vec<String> {
    let mut leaves = Vec::new();
    collect_leaves(
        settings.get("model").unwrap_or(&Value::Null),
        &mut vec!["model".to_owned()],
        &mut leaves,
    );
    let others = settings.get("providers").and_then(Value::as_object);
    for (name, other) in others.into_iter().flatten() {
        let models = other.get("models").and_then(Value::as_object);
        for (id, model) in models.into_iter().flatten() {
            if name != provider
                && let Some(backup) = model.get("backup")
            {
                let key = ["providers", name, "models", id, "backup"].map(str::to_owned);
                leaves.push((key.to_vec(), backup.clone()));
            }
        }
    }
    let served = |value: &Value| match value {
        Value::Array(specs) => specs.iter().any(|spec| served_by(spec) == Some(provider)),
        spec => served_by(spec) == Some(provider),
    };
    leaves
        .into_iter()
        .filter(|(_, value)| served(value))
        .map(|(key, _)| key_text(&key))
        .collect()
}

#[cfg(test)]
mod tests;

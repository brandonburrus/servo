//! Setting up the providers that sessions ask, for a surface that lets a person do it.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::{Error, OfferedModel, OfferedPrice, PermissionMode, Result, SecretValue};

/// What a surface can do about the providers in the person's config.
///
/// No answer holds a key. A key goes in one way, through [`ProviderSetup::key`], and to
/// the keychain only once the provider is added.
#[async_trait]
pub trait ProviderAdmin: Send + Sync + 'static {
    /// The configured providers, by name. No key is read, and nobody is asked.
    async fn providers(&self) -> Result<Vec<ConfiguredProvider>>;

    /// Whether no session can start before a provider is set up, because no model is
    /// configured that a new one would ask.
    async fn needs_setup(&self) -> Result<bool>;

    /// What can be set up: the built-in providers first, then those the public catalog
    /// knows. It looks for the servers that run on this machine.
    async fn choices(&self) -> Result<ProviderChoices>;

    /// Ask the provider for its models, which is also how its key is checked. It is free,
    /// and writes nothing.
    ///
    /// # Errors
    ///
    /// It did not answer, or refused the key. The text says which, and what to do.
    async fn check(&self, setup: &ProviderSetup) -> Result<ProviderChecked>;

    /// Write `setup` to the user config in one step, and its key to the keychain.
    async fn add(&self, setup: &ProviderSetup) -> Result<ProviderAdded>;

    /// Take a provider out of the user config, and its stored key with it.
    async fn remove(&self, name: &str) -> Result<ProviderRemoved>;

    /// Ask a configured provider for its models, and say what is known about those the
    /// config names, in Markdown.
    async fn test(&self, name: &str) -> Result<String>;

    /// The models that could review commands in the permission mode `auto`: those made for
    /// decisions first, and then the ones the config names.
    ///
    /// `used` names the models that are sent the person's commands today, as
    /// `provider/model`, which is what [`ReviewerChoice::new_to`] goes by. `also` is one
    /// more model to list. The default is a host that cannot say.
    async fn reviewers(&self, used: &[String], also: Option<&str>) -> Result<ReviewerChoices> {
        let _ = (used, also);
        Err(no_setup())
    }

    /// The models that could review commands once `setup` is added, for a person who sets
    /// their first provider up. The one that reviews unless they choose comes first, and is
    /// marked [`fallback`](ReviewerChoice::fallback).
    ///
    /// None are given when there is nothing to choose: the config says already how commands
    /// are allowed, or no enabled plugin can have them reviewed. The default is a host that
    /// has nothing to offer.
    async fn first_reviewers(&self, setup: &ProviderSetup) -> Result<ReviewerChoices> {
        let _ = setup;
        Ok(ReviewerChoices::default())
    }
}

/// One configured provider.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ConfiguredProvider {
    pub name: String,
    /// The API it is asked over, or a word for one that is asked over several.
    pub api: String,
    /// Where its key comes from and whether it is there, in words. Never the key.
    pub key: String,
    /// Whether its key is known not to be there. The keychain is only asked for names, which
    /// opens no prompt.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub key_missing: bool,
    /// The built-in provider it is, if it is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    /// What it calls itself, for a built-in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Where it is asked, without anything that could be a secret.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub base_url: String,
    /// The default model, when this provider serves it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
}

impl ConfiguredProvider {
    #[must_use]
    pub fn new(name: impl Into<String>, api: impl Into<String>, key: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            api: api.into(),
            key: key.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_key_missing => key_missing: bool,
        with_preset => preset: Option<String>,
        with_title => title: Option<String>,
        with_base_url => base_url: String,
        with_default_model => default_model: Option<String>,
    );
}

/// What can be set up, and how.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ProviderChoices {
    pub providers: Vec<ProviderChoice>,
    /// Whether a key that is typed can be stored. Without it a key has to be in a
    /// variable.
    pub keeps_keys: bool,
}

impl ProviderChoices {
    #[must_use]
    pub fn new(providers: Vec<ProviderChoice>, keeps_keys: bool) -> Self {
        Self {
            providers,
            keeps_keys,
        }
    }
}

/// A provider that can be set up.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ProviderChoice {
    /// What the config would call it, which is a name that is free.
    pub name: String,
    /// What it calls itself.
    pub title: String,
    /// The built-in provider it is, if it is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    /// Where it is, or empty when that has to be asked. It can hold blanks to fill in,
    /// such as `https://${ACCOUNT}.example.com`.
    pub base_url: String,
    /// The API to ask it over, for one that is not built in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api: Option<String>,
    /// The variables its key is usually in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub key_env: Vec<String>,
    /// Those of them that are set.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub key_env_set: Vec<String>,
    /// It is a server on this machine, which needs no key.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local: bool,
    /// It is reached through a program that is signed in on its own, so it is asked for
    /// no key.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub signs_in: bool,
    /// It answered just now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub running: bool,
    /// It comes from the public catalog, so nobody has tried it with Servo.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub untested: bool,
}

impl ProviderChoice {
    #[must_use]
    pub fn new(name: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            title: title.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_preset => preset: Option<String>,
        with_base_url => base_url: String,
        with_api => api: Option<String>,
        with_key_env => key_env: Vec<String>,
        with_key_env_set => key_env_set: Vec<String>,
        with_local => local: bool,
        with_signs_in => signs_in: bool,
        with_running => running: bool,
        with_untested => untested: bool,
    );
}

/// The models that could review commands.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReviewerChoices {
    pub choices: Vec<ReviewerChoice>,
    /// The same as [`ProviderChoices::keeps_keys`].
    pub keeps_keys: bool,
    /// Whether a sandbox confines commands here, without which edits are reviewed too.
    pub sandboxed: bool,
}

impl ReviewerChoices {
    #[must_use]
    pub fn new(choices: Vec<ReviewerChoice>, keeps_keys: bool) -> Self {
        Self {
            choices,
            keeps_keys,
            sandboxed: false,
        }
    }

    with_fields!(with_sandboxed => sandboxed: bool);
}

/// A model that could review commands, and who is sent them when it does.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReviewerChoice {
    /// As `provider/model`.
    pub model: String,
    /// What to call it.
    pub title: String,
    /// What its provider calls itself.
    pub provider: String,
    /// It is made for decisions: it answers with probabilities and writes no reasons.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub decides: bool,
    /// It is the one that reviews while the config names no reviewer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fallback: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<OfferedPrice>,
    /// The probability from which a decision model's answer counts as a yes, written as a
    /// number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flag_above: Option<String>,
    /// Who is sent the commands, in the order they go through. Nobody when it runs on this
    /// machine.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub receives: Vec<String>,
    /// Those of them who are sent none today.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new_to: Vec<String>,
    /// The provider to add before it can be asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<ProviderChoice>,
}

impl ReviewerChoice {
    #[must_use]
    pub fn new(model: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            title: title.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_provider => provider: String,
        with_decides => decides: bool,
        with_fallback => fallback: bool,
        with_price => price: Option<OfferedPrice>,
        with_flag_above => flag_above: Option<String>,
        with_receives => receives: Vec<String>,
        with_new_to => new_to: Vec<String>,
        with_setup => setup: Option<ProviderChoice>,
    );
}

/// Where the key of a provider that is being set up comes from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SetupKey {
    /// It needs none.
    #[default]
    None,
    /// The environment variable that holds it.
    Env(String),
    /// The key itself, which is stored in the keychain.
    Given(
        #[serde(with = "in_the_open")]
        #[cfg_attr(feature = "schema", schemars(with = "String"))]
        SecretValue,
    ),
}

impl SetupKey {
    fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }
}

/// A key on its way from an app to the process that stores it, which is the only place
/// where one is written out.
mod in_the_open {
    use serde::{Deserialize, Deserializer, Serializer};

    use crate::SecretValue;

    pub(super) fn serialize<S: Serializer>(key: &SecretValue, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(key.expose_secret())
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<SecretValue, D::Error> {
        String::deserialize(from).map(SecretValue::new)
    }
}

/// A provider to check, and then to add.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ProviderSetup {
    /// What the config calls it.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    /// The API, for one that is not built in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api: Option<String>,
    /// Where it is, when that is not what its preset says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "SetupKey::is_none")]
    pub key: SetupKey,
    /// The model that new sessions start on from now on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    /// The effort that model is asked for, when it is not left to the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<String>,
    /// The model of it that reviews commands from now on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<String>,
    /// The permission mode that new sessions start in from now on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<PermissionMode>,
}

impl ProviderSetup {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_preset => preset: Option<String>,
        with_api => api: Option<String>,
        with_base_url => base_url: Option<String>,
        with_key => key: SetupKey,
        with_default_model => default_model: Option<String>,
        with_default_effort => default_effort: Option<String>,
        with_reviewer => reviewer: Option<String>,
        with_permissions => permissions: Option<PermissionMode>,
    );
}

/// What a provider that answered said.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ProviderChecked {
    /// Its models, newest first, or none when it has no list.
    pub models: Vec<OfferedModel>,
    /// What the person has to know, such as that the key was not checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl ProviderChecked {
    #[must_use]
    pub fn new(models: Vec<OfferedModel>, note: Option<String>) -> Self {
        Self { models, note }
    }
}

/// A provider that was added.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ProviderAdded {
    pub name: String,
    /// The config file that names it now.
    pub path: String,
}

impl ProviderAdded {
    #[must_use]
    pub fn new(name: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            path: path.into(),
        }
    }
}

/// A provider that was removed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ProviderRemoved {
    pub path: String,
    /// The stored key that went with it, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
}

impl ProviderRemoved {
    #[must_use]
    pub fn new(path: impl Into<String>, secret: Option<String>) -> Self {
        Self {
            path: path.into(),
            secret,
        }
    }
}

/// What a person set up through a surface.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProviderSetUp {
    /// What the config calls it.
    pub name: String,
    /// The model to go on with in the session, and its effort, when one was chosen.
    pub model: Option<crate::ModelPick>,
    /// What to say once the session is there.
    pub said: Option<String>,
}

impl ProviderSetUp {
    #[must_use]
    pub fn new(name: impl Into<String>, model: Option<crate::ModelPick>) -> Self {
        Self {
            name: name.into(),
            model,
            said: None,
        }
    }

    with_fields!(with_said => said: Option<String>);
}

/// The refusal of a surface that cannot set a provider up.
pub(crate) fn no_setup() -> Error {
    Error::Invalid("this surface cannot set a provider up".to_owned())
}

//! What `github` is configured with.

#[cfg(feature = "schema")]
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
use servo_agent_plugin_sdk::{Error, PluginConfig, Result};

use crate::repository::Repository;

/// The `github` block of the config, less the keys the host owns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Settings {
    /// The repository the project names, which wins over its remotes.
    pub(crate) repo: Option<Repository>,
    /// Whether the model is given the text of an issue with its title.
    pub(crate) include_body: bool,
}

/// The block as written, so that a value of the wrong type can be refused by key name.
#[derive(Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Raw {
    /// The repository on github.com whose issues and pull requests `#123` names, as
    /// `owner/name`, in place of the one that the git remote names. Only a project may set it.
    #[cfg_attr(feature = "schema", schemars(with = "Option<String>"))]
    repo: Option<Value>,
    /// Whether the model is given the text of an issue or pull request with its title.
    #[cfg_attr(
        feature = "schema",
        schemars(with = "Option<bool>", extend("default" = true))
    )]
    include_body: Option<Value>,
}

impl Settings {
    /// Read and check the plugin's settings.
    ///
    /// # Errors
    ///
    /// A setting the plugin does not have, or a value of the wrong kind. The message names
    /// the key.
    pub(crate) fn read(config: &PluginConfig) -> Result<Self> {
        let raw: Raw = config.parse()?;
        let repo = raw.repo.map(|repo| {
            let named = repo.as_str().and_then(Repository::on_github);
            named.ok_or_else(|| {
                Error::Invalid(format!(
                    "github.repo is {repo}, and has to be the owner and the name of a repository \
                     on github.com, such as \"acme/api\""
                ))
            })
        });
        let include_body = match raw.include_body {
            None => true,
            Some(Value::Bool(include)) => include,
            Some(other) => {
                return Err(Error::Invalid(format!(
                    "github.include_body is {other}, and has to be true or false"
                )));
            }
        };
        Ok(Self {
            repo: repo.transpose()?,
            include_body,
        })
    }
}

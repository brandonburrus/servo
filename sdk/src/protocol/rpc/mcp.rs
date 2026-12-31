//! MCP servers, for the settings of an app.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{ConfigScope, Warning};

/// Ask which MCP servers a session would have. None is started.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListMcpServers {
    /// The project whose servers are listed too, when its owner trusts it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

impl ListMcpServers {
    #[must_use]
    pub fn new(cwd: Option<PathBuf>) -> Self {
        Self { cwd }
    }
}

/// The MCP servers of the owner, and of a project.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct McpServers {
    /// By name. One that a nearer definition is used instead of comes after that one.
    pub servers: Vec<McpServerInfo>,
    /// What the config has that is no server, or not all used.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<Warning>,
    /// The folders of projects whose servers are left out because nobody trusts them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub untrusted: Vec<String>,
}

impl McpServers {
    #[must_use]
    pub fn new(servers: Vec<McpServerInfo>) -> Self {
        Self {
            servers,
            ..Self::default()
        }
    }

    with_fields!(
        with_warnings => warnings: Vec<Warning>,
        with_untrusted => untrusted: Vec<String>,
    );
}

/// Whether a session uses a definition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum McpServerState {
    On,
    /// Its entry turns it off.
    Off,
    /// The project has it, and its owner has not approved it as it is.
    NeedsApproval,
    /// The definition in another file is used.
    Overridden,
}

/// One definition of an MCP server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct McpServerInfo {
    pub name: String,
    pub scope: ConfigScope,
    pub state: McpServerState,
    /// The file that defines it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
    /// The file that is used instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overridden_by: Option<PathBuf>,
    /// The Agent Plugin that brings it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    /// Whether its file is one that Servo only reads, so that it cannot be changed here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fixed: bool,
    /// Whether a sign-in is kept for it. It can have run out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub signed_in: bool,
    /// The variables of Servo's environment that it reads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<String>,
    /// As an entry of `mcp.servers` in the config, `disabled` aside. What looks like a secret
    /// is hidden in it. Absent when another definition is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition: Option<Value>,
    /// What it offered when it last ran. Its tools are not kept.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompts: Vec<McpPrompt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<McpResource>,
}

impl McpServerInfo {
    #[must_use]
    pub fn new(name: impl Into<String>, scope: ConfigScope, state: McpServerState) -> Self {
        Self {
            name: name.into(),
            scope,
            state,
            file: None,
            overridden_by: None,
            package: None,
            fixed: false,
            signed_in: false,
            variables: Vec::new(),
            definition: None,
            prompts: Vec::new(),
            resources: Vec::new(),
        }
    }

    with_fields!(
        with_file => file: Option<PathBuf>,
        with_overridden_by => overridden_by: Option<PathBuf>,
        with_package => package: Option<String>,
        with_fixed => fixed: bool,
        with_signed_in => signed_in: bool,
        with_variables => variables: Vec<String>,
        with_definition => definition: Option<Value>,
        with_prompts => prompts: Vec<McpPrompt>,
        with_resources => resources: Vec<McpResource>,
    );
}

/// A tool of an MCP server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct McpTool {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl McpTool {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            title: None,
            description: None,
        }
    }

    with_fields!(
        with_title => title: Option<String>,
        with_description => description: Option<String>,
    );
}

/// A request that an MCP server words for the person.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct McpPrompt {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub description: String,
    /// What it takes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arguments: Vec<McpArgument>,
}

impl McpPrompt {
    #[must_use]
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            title: None,
            description: description.into(),
            arguments: Vec::new(),
        }
    }

    with_fields!(
        with_title => title: Option<String>,
        with_arguments => arguments: Vec<McpArgument>,
    );
}

/// One thing that an [`McpPrompt`] takes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct McpArgument {
    pub name: String,
    pub description: String,
    pub required: bool,
}

impl McpArgument {
    #[must_use]
    pub fn new(name: impl Into<String>, description: impl Into<String>, required: bool) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            required,
        }
    }
}

/// Something that an MCP server holds and that can be read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct McpResource {
    /// Its address, or for a `template` the pattern of many.
    pub uri: String,
    /// What a person reads for it.
    pub label: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub template: bool,
}

impl McpResource {
    #[must_use]
    pub fn new(
        uri: impl Into<String>,
        label: impl Into<String>,
        description: impl Into<String>,
        template: bool,
    ) -> Self {
        Self {
            uri: uri.into(),
            label: label.into(),
            description: description.into(),
            template,
        }
    }
}

/// Start an MCP server, ask what it offers, and stop it again. Its program runs outside the
/// sandbox, so an app asks this only for what the owner has just seen and clicked.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CheckMcpServer {
    /// A server that is defined, or the name that `definition` would have.
    pub name: String,
    /// One that is not saved, as [`SaveMcpServer::definition`]. Nothing of it is kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

/// Without the definition, which can hold a secret.
impl std::fmt::Debug for CheckMcpServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CheckMcpServer")
            .field("name", &self.name)
            .field("cwd", &self.cwd)
            .finish_non_exhaustive()
    }
}

impl CheckMcpServer {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_definition => definition: Option<Value>,
        with_cwd => cwd: Option<PathBuf>,
    );
}

/// How a look at an MCP server went.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum McpCheckState {
    Ready,
    /// It wants somebody to sign in first.
    NeedsSignIn,
    /// The project has it, and its owner has not approved it, so it was not started.
    NeedsApproval,
    /// It could not be started or reached.
    #[default]
    Failed,
}

/// What an MCP server offers, or why nobody knows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct McpChecked {
    pub state: McpCheckState,
    /// What went wrong, and what to do about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<Warning>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<McpTool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompts: Vec<McpPrompt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<McpResource>,
}

impl McpChecked {
    #[must_use]
    pub fn new(state: McpCheckState) -> Self {
        Self {
            state,
            ..Self::default()
        }
    }

    with_fields!(
        with_problem => problem: Option<Warning>,
        with_tools => tools: Vec<McpTool>,
        with_prompts => prompts: Vec<McpPrompt>,
        with_resources => resources: Vec<McpResource>,
    );
}

/// Write an MCP server into the owner's config, or into that of a project that they trust. It
/// runs outside the sandbox from the next session on, and one of a project is approved as it is.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SaveMcpServer {
    pub name: String,
    #[serde(default)]
    pub scope: ConfigScope,
    /// As an entry of `mcp.servers` in the config. A variable, a header, or the client secret of
    /// a sign-in is also taken as `{"given": value}`, which goes to the keychain. What was
    /// hidden in [`McpServerInfo::definition`] stays as it is when it is sent back.
    pub definition: Value,
    /// Whether one of this name in this scope is written over. Without it that is refused.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replace: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

/// Without the definition, which can hold a secret.
impl std::fmt::Debug for SaveMcpServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SaveMcpServer")
            .field("name", &self.name)
            .field("scope", &self.scope)
            .field("replace", &self.replace)
            .field("cwd", &self.cwd)
            .finish_non_exhaustive()
    }
}

impl SaveMcpServer {
    #[must_use]
    pub fn new(name: impl Into<String>, scope: ConfigScope, definition: Value) -> Self {
        Self {
            name: name.into(),
            scope,
            definition,
            replace: false,
            cwd: None,
        }
    }

    with_fields!(
        with_replace => replace: bool,
        with_cwd => cwd: Option<PathBuf>,
    );
}

/// Take an MCP server out of a config, and forget its sign-in unless another file defines it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RemoveMcpServer {
    pub name: String,
    #[serde(default)]
    pub scope: ConfigScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

impl RemoveMcpServer {
    #[must_use]
    pub fn new(name: impl Into<String>, scope: ConfigScope, cwd: Option<PathBuf>) -> Self {
        Self {
            name: name.into(),
            scope,
            cwd,
        }
    }
}

/// An MCP server is out of the config.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct McpServerRemoved {
    /// Why something of it is still in the keychain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<Warning>,
}

impl McpServerRemoved {
    #[must_use]
    pub fn new(warning: Option<Warning>) -> Self {
        Self { warning }
    }
}

/// Begin to sign in to an MCP server. [`McpSignedIn`] says how it went. One for the same server
/// that is under way ends without it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SignInToMcp {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

impl SignInToMcp {
    #[must_use]
    pub fn new(name: impl Into<String>, cwd: Option<PathBuf>) -> Self {
        Self {
            name: name.into(),
            cwd,
        }
    }
}

/// Where the owner signs in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct McpSignInPage {
    /// An `http` or `https` address, for the app to open in a browser on this computer.
    pub url: String,
}

impl McpSignInPage {
    #[must_use]
    pub fn new(url: impl Into<String>) -> Self {
        Self { url: url.into() }
    }
}

/// Wait for the sign-in to an MCP server no longer, if there is one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CancelMcpSignIn {
    pub name: String,
}

impl CancelMcpSignIn {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

/// Forget the sign-in to an MCP server on this computer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SignOutOfMcp {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

impl SignOutOfMcp {
    #[must_use]
    pub fn new(name: impl Into<String>, cwd: Option<PathBuf>) -> Self {
        Self {
            name: name.into(),
            cwd,
        }
    }
}

/// A sign-in to an MCP server is over. It worked unless there is a `problem`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct McpSignedIn {
    pub name: String,
    /// What the server lets Servo do, in its own words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<Warning>,
}

impl McpSignedIn {
    #[must_use]
    pub fn new(name: impl Into<String>, scopes: Vec<String>) -> Self {
        Self {
            name: name.into(),
            scopes,
            problem: None,
        }
    }

    with_fields!(
        with_problem => problem: Option<Warning>,
    );
}

//! The MCP servers of a session, for a plugin that suggests a change to something outside.
//!
//! The `mcp` plugin knows them and contributes an [`McpSources`]. The others reach it through
//! [`ServiceHandle`](crate::ServiceHandle), which is empty when that plugin is off. The contract is
//! `spec/tech/mcp.md`.

/// A server that is configured and approved.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct KnownServer {
    pub name: String,
    /// The command that calls its tools, such as `mcp-jira`.
    pub command: String,
    /// Its tools as it last listed them, which can have been in another session. Empty for one
    /// that never did.
    pub tools: Vec<KnownTool>,
}

impl KnownServer {
    #[must_use]
    pub fn new(name: impl Into<String>, command: impl Into<String>, tools: Vec<KnownTool>) -> Self {
        Self {
            name: name.into(),
            command: command.into(),
            tools,
        }
    }
}

/// A tool of a [`KnownServer`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct KnownTool {
    pub name: String,
    /// Whether the server says that it only reads.
    pub read_only: bool,
}

impl KnownTool {
    #[must_use]
    pub fn new(name: impl Into<String>, read_only: bool) -> Self {
        Self {
            name: name.into(),
            read_only,
        }
    }
}

/// What knows the MCP servers. It can read files, and it starts and asks no server.
pub trait McpSources: Send + Sync + 'static {
    /// The servers that the config or a trusted project has. One that an editor gives to a single
    /// session is not among them.
    fn find(&self) -> Vec<KnownServer>;
}

crate::service::services!(dyn McpSources => "a finder of MCP servers");

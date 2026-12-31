//! The MCP servers of a session, for a plugin that suggests a change to something outside.
//!
//! The `mcp` plugin knows them and contributes an [`McpSources`]. The others reach it through
//! [`McpSourcesHandle`], which is empty when that plugin is off. The contract is
//! `spec/tech/mcp.md`.

use std::fmt;
use std::sync::{Arc, OnceLock};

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

/// Where a plugin finds the [`McpSources`] once every plugin has registered.
#[derive(Clone, Default)]
pub struct McpSourcesHandle(Arc<OnceLock<Option<Arc<dyn McpSources>>>>);

impl McpSourcesHandle {
    /// A handle that already has `sources` behind it.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn of(sources: Arc<dyn McpSources>) -> Self {
        let handle = Self::default();
        handle.provide(Some(sources));
        handle
    }

    /// The sources, or `None` when no plugin connects MCP servers.
    #[must_use]
    pub fn sources(&self) -> Option<Arc<dyn McpSources>> {
        self.0.get().cloned().flatten()
    }

    /// Fill it. The host does this once, when every plugin has registered.
    #[cfg(any(feature = "host", test))]
    pub fn provide(&self, sources: Option<Arc<dyn McpSources>>) {
        let _ = self.0.set(sources);
    }
}

/// Two handles are the same when they were cloned from one.
impl PartialEq for McpSourcesHandle {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for McpSourcesHandle {}

impl fmt::Debug for McpSourcesHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpSourcesHandle")
            .field("provided", &self.sources().is_some())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct One;

    impl McpSources for One {
        fn find(&self) -> Vec<KnownServer> {
            let tools = vec![KnownTool::new("get_issue", true)];
            vec![KnownServer::new("jira", "mcp-jira", tools)]
        }
    }

    #[test]
    fn a_handle_is_empty_until_the_host_fills_it() {
        let handle = McpSourcesHandle::default();
        assert!(handle.sources().is_none());
        let shown = "McpSourcesHandle { provided: false }";
        assert_eq!(format!("{handle:?}"), shown);
        handle.provide(None);
        assert_eq!(handle, handle.clone());
        assert_ne!(handle, McpSourcesHandle::default());
        let filled = McpSourcesHandle::of(Arc::new(One));
        assert!(filled.sources().expect("sources").find()[0].tools[0].read_only);
    }
}

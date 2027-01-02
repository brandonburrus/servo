//! What a session and the app that shows the views of its MCP servers say to each other.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// A view that stands above the message field: the newest page of one tool.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct McpViewFacts {
    pub id: String,
    /// What the server is called.
    pub server: String,
    /// The tool that it came with.
    pub tool: String,
    pub title: String,
}

impl McpViewFacts {
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        server: impl Into<String>,
        tool: impl Into<String>,
        title: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            server: server.into(),
            tool: tool.into(),
            title: title.into(),
        }
    }
}

/// The views that the owner pinned, in that order. It is also sent whenever they are not what
/// they were.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct McpViews {
    pub pinned: Vec<McpViewFacts>,
}

impl McpViews {
    #[must_use]
    pub fn new(pinned: Vec<McpViewFacts>) -> Self {
        Self { pinned }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListMcpViews {}

/// Read what a view shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadMcpView {
    pub id: String,
}

impl ReadMcpView {
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self { id: id.into() }
    }
}

/// The page of a view and what it is given, as the server sent them. It runs only in a frame that
/// reaches nothing but the sites that the owner allowed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct McpViewPage {
    pub html: String,
    /// What the tool was called with.
    #[serde(default)]
    pub arguments: Map<String, Value>,
    /// The `CallToolResult` of it.
    #[serde(default)]
    pub result: Value,
    /// The `Tool` as the server lists it.
    #[serde(default)]
    pub tool: Value,
    /// Whether the page wants an edge and a ground around it. The app decides when it is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefers_border: Option<bool>,
    /// What it wants to load from elsewhere, when it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sites: Option<McpViewSites>,
}

/// The sites that a view needs, each as a source in a content security policy, such as
/// `https://*.example.com`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct McpViewSites {
    /// Those that its scripts talk to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connect: Vec<String>,
    /// Those that it has pictures, scripts, styles, and fonts from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<String>,
    /// What the owner said, and nothing as long as they have to be asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_allowed: Option<bool>,
}

impl McpViewSites {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.connect.is_empty() && self.resources.is_empty()
    }
}

/// The owner says whether a view may reach its sites. A yes holds for all views of that server,
/// until one wants another site. A no holds for the session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AllowMcpViewSites {
    pub id: String,
    pub is_allowed: bool,
}

impl AllowMcpViewSites {
    #[must_use]
    pub fn new(id: impl Into<String>, is_allowed: bool) -> Self {
        Self {
            id: id.into(),
            is_allowed,
        }
    }
}

/// A view calls a tool of its server. The owner's rules decide it as if the model had called it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CallFromMcpView {
    pub id: String,
    pub tool: String,
    #[serde(default)]
    pub arguments: Map<String, Value>,
}

impl CallFromMcpView {
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        tool: impl Into<String>,
        arguments: Map<String, Value>,
    ) -> Self {
        Self {
            id: id.into(),
            tool: tool.into(),
            arguments,
        }
    }
}

/// A view reads a resource of its server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadForMcpView {
    pub id: String,
    pub uri: String,
}

impl ReadForMcpView {
    #[must_use]
    pub fn new(id: impl Into<String>, uri: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            uri: uri.into(),
        }
    }
}

/// What the server answered a view: a `CallToolResult` or a `ReadResourceResult`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct McpViewAnswered {
    #[serde(default)]
    pub result: Value,
}

impl McpViewAnswered {
    #[must_use]
    pub fn new(result: Value) -> Self {
        Self { result }
    }
}

/// The owner pins a view above the message field, or takes it back. It counts for the tool, so
/// its next page takes the place of this one. The model is told.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PinMcpView {
    pub id: String,
    pub is_pinned: bool,
}

impl PinMcpView {
    #[must_use]
    pub fn new(id: impl Into<String>, is_pinned: bool) -> Self {
        Self {
            id: id.into(),
            is_pinned,
        }
    }
}

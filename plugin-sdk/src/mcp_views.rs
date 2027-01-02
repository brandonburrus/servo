//! The pages that tools of MCP servers bring, which an app shows in the conversation.

use async_trait::async_trait;

use crate::protocol::connection::{
    AllowMcpViewSites, CallFromMcpView, McpViewAnswered, McpViewPage, McpViews, PinMcpView,
    ReadForMcpView, ReadMcpView,
};
use crate::{Result, SessionCtx};

/// Keeps the views of a session's MCP servers, and does what their pages ask.
#[async_trait]
pub trait SessionMcpViews: Send + Sync + 'static {
    /// Those that the owner pinned in the session of `ctx`.
    ///
    /// # Errors
    ///
    /// What was kept of them cannot be read.
    fn list(&self, ctx: &SessionCtx) -> Result<McpViews>;

    /// What one shows.
    ///
    /// # Errors
    ///
    /// It is not kept any more.
    async fn read(&self, ctx: &SessionCtx, asked: ReadMcpView) -> Result<McpViewPage>;

    /// The owner says whether one may reach the sites that it needs.
    ///
    /// # Errors
    ///
    /// It is not kept any more, or the answer cannot be kept.
    fn allow_sites(&self, ctx: &SessionCtx, said: &AllowMcpViewSites) -> Result<()>;

    /// Its page calls a tool of its server, once the owner's rules let it.
    ///
    /// # Errors
    ///
    /// The tool is not for it, or was refused, or could not be called.
    async fn call(&self, ctx: &SessionCtx, call: CallFromMcpView) -> Result<McpViewAnswered>;

    /// Its page reads a resource of its server.
    ///
    /// # Errors
    ///
    /// The server has none at that address, or is gone.
    async fn fetch(&self, ctx: &SessionCtx, asked: ReadForMcpView) -> Result<McpViewAnswered>;

    /// The owner pins one, or takes that back.
    ///
    /// # Errors
    ///
    /// It is not kept any more.
    fn pin(&self, ctx: &SessionCtx, asked: &PinMcpView) -> Result<()>;
}

crate::service::services!(dyn SessionMcpViews => "what keeps the views of MCP servers");

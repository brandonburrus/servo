//! What a client that shows the views of MCP servers asks.

use std::sync::Arc;

use servo_agent_plugin_sdk::protocol::connection::{
    AllowMcpViewSites, CallFromMcpView, McpViewAnswered, McpViewPage, McpViews, PinMcpView,
    ReadForMcpView, ReadMcpView,
};
use servo_agent_plugin_sdk::{
    EmptyResult, Error, FrontendHost, Result, SessionCtx, SessionHandle, SessionMcpViews,
};

/// The plugin that keeps them, by whose state they are found.
const PLUGIN: &str = "mcp";

/// The views of one session.
pub(super) struct Views {
    views: Arc<dyn SessionMcpViews>,
    ctx: SessionCtx,
}

impl Views {
    pub(super) fn of(frontend: &FrontendHost, session: &Arc<dyn SessionHandle>) -> Result<Self> {
        let surfaces = frontend.surfaces();
        let views = surfaces.and_then(|surfaces| surfaces.mcp_views(session));
        let found = views.zip(session.plugin_ctx(PLUGIN));
        let (views, ctx) = found
            .ok_or_else(|| Error::Invalid("this session has no views of MCP servers".to_owned()))?;
        Ok(Self { views, ctx })
    }

    pub(super) fn list(&self) -> Result<McpViews> {
        self.views.list(&self.ctx)
    }

    pub(super) async fn read(&self, asked: ReadMcpView) -> Result<McpViewPage> {
        self.views.read(&self.ctx, asked).await
    }

    pub(super) fn allow_sites(&self, said: &AllowMcpViewSites) -> Result<EmptyResult> {
        self.views.allow_sites(&self.ctx, said)?;
        Ok(EmptyResult::default())
    }

    pub(super) async fn call(&self, call: CallFromMcpView) -> Result<McpViewAnswered> {
        self.views.call(&self.ctx, call).await
    }

    pub(super) async fn fetch(&self, asked: ReadForMcpView) -> Result<McpViewAnswered> {
        self.views.fetch(&self.ctx, asked).await
    }

    pub(super) fn pin(&self, asked: &PinMcpView) -> Result<EmptyResult> {
        self.views.pin(&self.ctx, asked)?;
        Ok(EmptyResult::default())
    }
}

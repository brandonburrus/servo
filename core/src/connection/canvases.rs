//! What a client that shows canvases hears and asks.

use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use serde_json::json;
use servo_agent_plugin_sdk::protocol::connection::{
    AllowCanvasSite, CallCanvas, CanvasCalled, CanvasData, CanvasDrawn, CanvasPage, CanvasSeen,
    Canvases, CloseCanvas, DrawCanvas, KeepDrawing, KeepForCanvas, LookAtCanvas, McpViews,
    OfferCanvases, OpenCanvas, ReadCanvas, SetCanvasIcon,
};
use servo_agent_plugin_sdk::{
    CanvasSurface, CanvasesAttached, EmptyResult, Error, FrontendHost, Result, SessionCanvases,
    SessionCtx, SessionHandle,
};

use super::link::{Link, Unanswered};

/// The plugin that keeps canvases, by whose state they are found.
const PLUGIN: &str = "canvas";

fn unanswered(unanswered: Unanswered) -> Error {
    match unanswered {
        Unanswered::Left => Error::Other("the app that showed it was closed".to_owned()),
        Unanswered::Refused(error) => error,
    }
}

#[async_trait]
impl CanvasSurface for Link {
    async fn draw(&self, draw: DrawCanvas) -> Result<CanvasDrawn> {
        self.ask(&draw).await.map_err(unanswered)
    }

    async fn look(&self, look: LookAtCanvas) -> Result<CanvasSeen> {
        self.ask(&look).await.map_err(unanswered)
    }

    fn changed(&self, canvases: &Canvases) {
        self.tell(canvases);
    }

    fn data(&self, data: &CanvasData) {
        self.tell(data);
    }

    fn mcp_views(&self, views: &McpViews) {
        self.tell(views);
    }
}

/// What one client offered, which goes with the client.
#[derive(Default)]
pub(super) struct Shows(Mutex<Option<CanvasesAttached>>);

impl Shows {
    /// Have the client behind `link` show the session's canvases, or no longer.
    pub(super) fn make(
        &self,
        offer: &OfferCanvases,
        frontend: &FrontendHost,
        link: Arc<Link>,
    ) -> Result<EmptyResult> {
        let canvases = frontend
            .canvases()
            .ok_or_else(|| Error::Invalid("this session shows no canvases".to_owned()))?;
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if offer.is_withdrawn {
            *held = None;
        } else {
            held.get_or_insert_with(|| canvases.attach(link));
        }
        Ok(EmptyResult::default())
    }
}

/// The canvases of one session.
pub(super) struct Kept {
    canvases: Arc<dyn SessionCanvases>,
    ctx: SessionCtx,
}

impl Kept {
    pub(super) fn of(frontend: &FrontendHost, session: &Arc<dyn SessionHandle>) -> Result<Self> {
        let surfaces = frontend.surfaces();
        let canvases = surfaces.and_then(|surfaces| surfaces.canvases(session));
        let kept = canvases.zip(session.plugin_ctx(PLUGIN));
        let (canvases, ctx) =
            kept.ok_or_else(|| Error::Invalid("this session has no canvases".to_owned()))?;
        Ok(Self { canvases, ctx })
    }

    pub(super) fn list(&self) -> Result<Canvases> {
        self.canvases.list(&self.ctx)
    }

    pub(super) async fn read(&self, asked: ReadCanvas) -> Result<CanvasPage> {
        self.canvases.read(&self.ctx, asked).await
    }

    pub(super) fn keep(&self, kept: KeepForCanvas) -> Result<EmptyResult> {
        self.canvases.keep(&self.ctx, kept)?;
        Ok(EmptyResult::default())
    }

    pub(super) fn keep_drawing(&self, kept: KeepDrawing) -> Result<EmptyResult> {
        self.canvases.keep_drawing(&self.ctx, kept)?;
        Ok(EmptyResult::default())
    }

    pub(super) fn set_icon(&self, asked: SetCanvasIcon) -> Result<EmptyResult> {
        self.canvases.set_icon(&self.ctx, asked)?;
        Ok(EmptyResult::default())
    }

    pub(super) fn allow(&self, asked: AllowCanvasSite) -> Result<EmptyResult> {
        self.canvases.allow(&self.ctx, asked)?;
        Ok(EmptyResult::default())
    }

    pub(super) async fn call(&self, call: CallCanvas) -> Result<CanvasCalled> {
        self.canvases.call(&self.ctx, call).await
    }

    pub(super) async fn open(&self, asked: OpenCanvas) -> Result<EmptyResult> {
        self.canvases
            .open(&self.ctx, &asked.name, json!({}))
            .await?;
        Ok(EmptyResult::default())
    }

    pub(super) fn close(&self, asked: &CloseCanvas) -> Result<EmptyResult> {
        self.canvases.close(&self.ctx, &asked.name)?;
        Ok(EmptyResult::default())
    }
}

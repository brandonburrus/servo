//! The canvases of each session, and the apps that show them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use servo_agent_plugin_sdk::protocol::SessionId;
use servo_agent_plugin_sdk::protocol::connection::{
    CallCanvas, CanvasCalled, CanvasData, CanvasDrawn, CanvasFacts, CanvasKind, CanvasPage,
    CanvasSeen, Canvases, DrawCanvas, KeepForCanvas, LookAtCanvas, ReadCanvas,
};
use servo_agent_plugin_sdk::view::CanvasNote;
use servo_agent_plugin_sdk::{
    Canvas, CanvasLink, CanvasSpec, Error, Result, SessionCanvases, SessionCtx,
};

use crate::store::Store;

/// How long an app has to draw one.
const TO_DRAW: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(crate) struct Hub {
    link: CanvasLink,
    stores: Mutex<HashMap<SessionId, Arc<Mutex<Store>>>>,
}

pub(crate) fn locked<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn no_canvas(name: &str) -> Error {
    Error::Invalid(format!("there is no canvas {name}"))
}

impl Hub {
    pub(crate) fn new(link: CanvasLink) -> Self {
        Self {
            link,
            ..Self::default()
        }
    }

    pub(crate) fn is_shown_somewhere(&self) -> bool {
        self.link.is_offered()
    }

    pub(crate) fn store(&self, ctx: &SessionCtx) -> Result<Arc<Mutex<Store>>> {
        let mut stores = locked(&self.stores);
        if let Some(store) = stores.get(ctx.session_id()) {
            return Ok(Arc::clone(store));
        }
        let none = || Error::Invalid("this session keeps nothing, so it has no canvases".into());
        let store = Store::open(ctx.plugin_dir().ok_or_else(none)?)?;
        let store = Arc::new(Mutex::new(store));
        stores.insert(ctx.session_id().clone(), Arc::clone(&store));
        Ok(store)
    }

    /// The one of a plugin that is called `name`, with what it says of itself.
    pub(crate) fn offered(&self, name: &str) -> Option<(Arc<dyn Canvas>, CanvasSpec)> {
        let offered = self.link.offered().into_iter();
        let all = offered.map(|it| {
            let spec = it.spec();
            (it, spec)
        });
        all.into_iter().find(|(_, spec)| spec.name == name)
    }

    pub(crate) fn specs(&self) -> Vec<CanvasSpec> {
        self.link.offered().iter().map(|it| it.spec()).collect()
    }

    /// Have the apps know what there is now.
    pub(crate) fn changed(&self, ctx: &SessionCtx) {
        if let Ok(canvases) = self.list(ctx) {
            for surface in self.link.surfaces() {
                surface.changed(&canvases);
            }
        }
    }

    /// Show `name`, and say what came of it. `None` when nothing that can show it is open.
    pub(crate) async fn draw(&self, name: &str, version: u64) -> Option<CanvasDrawn> {
        for surface in self.link.surfaces() {
            let drawn = surface.draw(DrawCanvas::new(name, version));
            if let Ok(Ok(drawn)) = tokio::time::timeout(TO_DRAW, drawn).await
                && drawn.is_shown
            {
                return Some(drawn);
            }
        }
        None
    }

    /// What the owner sees in `name`.
    pub(crate) async fn look(&self, name: &str) -> Option<CanvasSeen> {
        for surface in self.link.surfaces() {
            let seen = surface.look(LookAtCanvas::new(name));
            if let Ok(Ok(seen)) = tokio::time::timeout(TO_DRAW, seen).await
                && seen.text.is_some()
            {
                return Some(seen);
            }
        }
        None
    }

    /// Say in the conversation that `name` was shown.
    pub(crate) fn record(ctx: &SessionCtx, name: &str, title: &str, version: u64) {
        ctx.record(
            CanvasNote::KIND,
            json!(CanvasNote::new(name, title, version)),
        );
    }

    /// Open `name` with `input`, when a plugin has it, or else again as it was.
    pub(crate) async fn opened(&self, ctx: &SessionCtx, name: &str, input: Value) -> Result<u64> {
        let store = self.store(ctx)?;
        let Some((canvas, spec)) = self.offered(name) else {
            let version = {
                let mut store = locked(&store);
                let kept = store.get(name);
                let version = kept.ok_or_else(|| no_canvas(name))?.version;
                store.change(name, |it| it.is_open = true)?;
                version
            };
            self.changed(ctx);
            return Ok(version);
        };
        let data = canvas.open(ctx, input).await?;
        let version = {
            let mut store = locked(&store);
            let version = store.get(name).map_or(0, |it| it.version) + 1;
            store.change(name, |it| {
                it.title.clone_from(&spec.title);
                it.kind = CanvasKind::Plugin;
                it.version = version;
                it.is_open = true;
                it.data = Some(data);
            })?;
            version
        };
        Self::record(ctx, name, &spec.title, version);
        self.changed(ctx);
        Ok(version)
    }

    /// Run `action` of the canvas `name`, for its page or for the model.
    pub(crate) async fn act(
        &self,
        ctx: &SessionCtx,
        name: &str,
        action: &str,
        input: Value,
    ) -> Result<Value> {
        let (canvas, spec) = self.offered(name).ok_or_else(|| no_canvas(name))?;
        if !spec.actions.iter().any(|it| it.name == action) {
            return Err(Error::Invalid(format!("{name} has no action {action}")));
        }
        canvas.act(ctx, action, input).await
    }
}

#[async_trait]
impl SessionCanvases for Hub {
    fn list(&self, ctx: &SessionCtx) -> Result<Canvases> {
        let store = self.store(ctx)?;
        let specs = self.specs();
        let of = |name: &str| specs.iter().find(|spec| spec.name == name);
        let store = locked(&store);
        // What a plugin had that is not there any more cannot be shown.
        let kept = store
            .all()
            .iter()
            .filter(|it| it.kind == CanvasKind::Page || of(&it.name).is_some());
        let mut canvases: Vec<CanvasFacts> = kept
            .map(|it| {
                let mut facts = it.facts();
                facts.about = of(&it.name).map(|spec| spec.about.clone());
                facts
            })
            .collect();
        for spec in &specs {
            if canvases.iter().all(|it| it.name != spec.name) {
                let mut facts = CanvasFacts::default();
                facts.name.clone_from(&spec.name);
                facts.kind = CanvasKind::Plugin;
                facts.title.clone_from(&spec.title);
                facts.about = Some(spec.about.clone());
                canvases.push(facts);
            }
        }
        Ok(Canvases::new(canvases))
    }

    async fn read(&self, ctx: &SessionCtx, asked: ReadCanvas) -> Result<CanvasPage> {
        let store = self.store(ctx)?;
        let kept = locked(&store).get(&asked.name).cloned();
        let kept = kept.ok_or_else(|| no_canvas(&asked.name))?;
        let mut page = CanvasPage::default();
        page.version = asked.version.unwrap_or(kept.version);
        page.html = match kept.kind {
            CanvasKind::Plugin => {
                let (canvas, _) = self
                    .offered(&asked.name)
                    .ok_or_else(|| Error::Invalid("the plugin of this canvas is gone".into()))?;
                canvas.page().await?
            }
            _ => locked(&store).html(&asked.name, page.version)?,
        };
        page.saved = kept.saved;
        page.data = kept.data;
        Ok(page)
    }

    fn keep(&self, ctx: &SessionCtx, kept: KeepForCanvas) -> Result<()> {
        let store = self.store(ctx)?;
        let mut store = locked(&store);
        store.get(&kept.name).ok_or_else(|| no_canvas(&kept.name))?;
        store.keep(&kept.name, kept.saved)
    }

    async fn call(&self, ctx: &SessionCtx, call: CallCanvas) -> Result<CanvasCalled> {
        let done = self.act(ctx, &call.name, &call.action, call.input).await?;
        Ok(CanvasCalled::new(done))
    }

    async fn open(&self, ctx: &SessionCtx, name: &str, input: Value) -> Result<()> {
        let version = self.opened(ctx, name, input).await?;
        self.draw(name, version).await;
        Ok(())
    }

    fn close(&self, ctx: &SessionCtx, name: &str) -> Result<()> {
        let store = self.store(ctx)?;
        {
            let mut store = locked(&store);
            store.get(name).ok_or_else(|| no_canvas(name))?;
            store.change(name, |it| it.is_open = false)?;
        }
        self.changed(ctx);
        Ok(())
    }

    fn update(&self, ctx: &SessionCtx, name: &str, data: Value) -> Result<()> {
        let store = self.store(ctx)?;
        {
            let mut store = locked(&store);
            let kept = store.get(name).filter(|it| it.kind == CanvasKind::Plugin);
            if !kept.is_some_and(|it| it.is_open) {
                return Err(Error::Invalid(format!("the canvas {name} is not open")));
            }
            store.change(name, |it| it.data = Some(data.clone()))?;
        }
        let data = CanvasData::new(name, data);
        for surface in self.link.surfaces() {
            surface.data(&data);
        }
        Ok(())
    }
}

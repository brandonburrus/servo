//! The canvases of each session, and the apps that show them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use servo_agent_plugin_sdk::protocol::SessionId;
use servo_agent_plugin_sdk::protocol::connection::{
    AllowCanvasSite, CallCanvas, CanvasCalled, CanvasData, CanvasDrawn, CanvasFacts, CanvasKind,
    CanvasPage, CanvasSeen, Canvases, DrawCanvas, KeepDrawing, KeepForCanvas, LookAtCanvas,
    ReadCanvas, SetCanvasIcon,
};
use servo_agent_plugin_sdk::view::CanvasNote;
use servo_agent_plugin_sdk::{
    Canvas, CanvasLink, CanvasOpened, CanvasSpec, Error, Result, SessionCanvases, SessionCtx,
};

use crate::gate::{Gate, Place};
use crate::sites::{Sites, site_of};
use crate::store::{Store, is_name};

/// How long an app has to draw one.
const TO_DRAW: Duration = Duration::from_secs(5);

/// The ways to the servers of plugins, for the canvases of each session that have their page
/// from one.
pub(crate) type Gates = Mutex<HashMap<(SessionId, String), Gate>>;

#[derive(Default)]
pub(crate) struct Hub {
    link: CanvasLink,
    stores: Mutex<HashMap<SessionId, Arc<Mutex<Store>>>>,
    gates: Arc<Gates>,
    /// What the config says of the sites of pages.
    pub(crate) sites: Sites,
    /// Held while one is opened again because somebody wants to see it.
    reviving: tokio::sync::Mutex<()>,
}

pub(crate) fn locked<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn no_canvas(name: &str) -> Error {
    Error::Invalid(format!("there is no canvas {name}"))
}

fn gone(name: &str) -> Error {
    Error::Invalid(format!("the plugin of the canvas {name} is gone"))
}

impl Hub {
    pub(crate) fn new(link: CanvasLink, gates: Arc<Gates>, sites: Sites) -> Self {
        Self {
            link,
            gates,
            sites,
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

    /// Say in the log that the owner lets the page `name` load from `site`.
    pub(crate) fn record_site(ctx: &SessionCtx, name: &str, site: &str) {
        ctx.record("site", json!({"name": name, "site": site}));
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
        // The owner opens one again as it was, and has nothing to say what with.
        let before = locked(&store).get(name).and_then(|it| it.input.clone());
        let input = before.filter(|_| input.is_null()).unwrap_or(input);
        let opened = self.start(ctx, &*canvas, name, input.clone()).await?;
        let title = opened.title.unwrap_or(spec.title);
        let version = {
            let mut store = locked(&store);
            let version = store.get(name).map_or(0, |it| it.version) + 1;
            store.change(name, |it| {
                it.title.clone_from(&title);
                it.icon = spec.icon;
                it.kind = CanvasKind::Plugin;
                it.version = version;
                it.is_open = true;
                it.data = Some(opened.data);
                it.input = Some(input);
                it.is_live = opened.address.is_some();
            })?;
            version
        };
        Self::record(ctx, name, &title, version);
        self.changed(ctx);
        Ok(version)
    }

    /// Have the plugin open `name`, and lead its page to the server that it says, if it does.
    async fn start(
        &self,
        ctx: &SessionCtx,
        canvas: &dyn Canvas,
        name: &str,
        input: Value,
    ) -> Result<CanvasOpened> {
        let opened = canvas.open(ctx, input).await?;
        let key = (ctx.session_id().clone(), name.to_owned());
        let Some(address) = &opened.address else {
            locked(&self.gates).remove(&key);
            return Ok(opened);
        };
        let place = Place::of(address)?;
        if let Some(gate) = locked(&self.gates).get(&key) {
            gate.leads_to(place);
            return Ok(opened);
        }
        let gate = Gate::to(place).await?;
        locked(&self.gates).insert(key, gate);
        Ok(opened)
    }

    fn gate(&self, ctx: &SessionCtx, name: &str) -> Option<String> {
        let gates = locked(&self.gates);
        let gate = gates.get(&(ctx.session_id().clone(), name.to_owned()));
        gate.map(Gate::address)
    }

    /// Where the page of `name` is, which its plugin opens again when nobody saw it since the
    /// session was there the last time.
    async fn address(&self, ctx: &SessionCtx, name: &str, input: Option<Value>) -> Result<String> {
        let _one = self.reviving.lock().await;
        if let Some(address) = self.gate(ctx, name) {
            return Ok(address);
        }
        let (canvas, _) = self.offered(name).ok_or_else(|| gone(name))?;
        let input = input.unwrap_or_default();
        self.start(ctx, &*canvas, name, input).await?;
        self.gate(ctx, name).ok_or_else(|| {
            Error::Invalid(format!("the plugin gave no address for the canvas {name}"))
        })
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
                // One that the config took back since is not waited for.
                facts
                    .sites
                    .retain(|site| self.sites.says(site) != Some(false));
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
                facts.icon.clone_from(&spec.icon);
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
        match kept.kind {
            CanvasKind::Plugin if kept.is_live => {
                page.address = Some(self.address(ctx, &asked.name, kept.input).await?);
            }
            CanvasKind::Plugin => {
                let (canvas, _) = self.offered(&asked.name).ok_or_else(|| gone(&asked.name))?;
                page.html = canvas.page().await?;
            }
            _ => {
                let store = locked(&store);
                page.html = store.html(&asked.name, page.version)?;
                page.styles = store.styles_of(&asked.name, page.version)?;
                page.sites = self.sites.reached(&kept.sites);
            }
        }
        if page.address.is_none() {
            // Without them the page is still there, and the app draws them again.
            let drawings = locked(&store).drawings(&asked.name).unwrap_or_default();
            page.drawings = drawings.into_iter().collect();
        }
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

    fn keep_drawing(&self, ctx: &SessionCtx, kept: KeepDrawing) -> Result<()> {
        let store = self.store(ctx)?;
        let store = locked(&store);
        // Its name is that of a folder here.
        let known = store.get(&kept.name).filter(|it| is_name(&it.name));
        known.ok_or_else(|| no_canvas(&kept.name))?;
        store.keep_drawing(&kept.name, kept.text, kept.svg)
    }

    fn set_icon(&self, ctx: &SessionCtx, asked: SetCanvasIcon) -> Result<()> {
        if let Some(icon) = asked.icon.as_deref().filter(|icon| !is_name(icon)) {
            return Err(Error::Invalid(format!("{icon:?} is no name of an icon")));
        }
        let store = self.store(ctx)?;
        {
            let mut store = locked(&store);
            store
                .get(&asked.name)
                .ok_or_else(|| no_canvas(&asked.name))?;
            store.change(&asked.name, |it| it.own_icon = asked.icon)?;
        }
        self.changed(ctx);
        Ok(())
    }

    fn allow(&self, ctx: &SessionCtx, asked: AllowCanvasSite) -> Result<()> {
        let none = || Error::Invalid(format!("{:?} is no site", asked.site));
        let site = site_of(&asked.site).ok_or_else(none)?;
        if self.sites.says(&site) == Some(false) {
            return Err(Error::Invalid(format!("your settings do not allow {site}")));
        }
        let store = self.store(ctx)?;
        {
            let mut store = locked(&store);
            let kept = store.get(&asked.name);
            let kept = kept.filter(|it| it.kind == CanvasKind::Page);
            kept.ok_or_else(|| no_canvas(&asked.name))?;
            store.allow(&asked.name, std::slice::from_ref(&site))?;
        }
        Self::record_site(ctx, &asked.name, &site);
        self.changed(ctx);
        Ok(())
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
        let key = (ctx.session_id().clone(), name.to_owned());
        locked(&self.gates).remove(&key);
        if let Some((canvas, _)) = self.offered(name) {
            canvas.closed(ctx);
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

    async fn started_again(&self, ctx: &SessionCtx, names: &[String]) {
        for name in names {
            let (Some(_), Some((canvas, _)), Ok(store)) =
                (self.gate(ctx, name), self.offered(name), self.store(ctx))
            else {
                continue;
            };
            let input = locked(&store).get(name).and_then(|it| it.input.clone());
            let input = input.unwrap_or_default();
            let opened = match self.start(ctx, &*canvas, name, input).await {
                Ok(opened) => opened,
                Err(error) => {
                    let why = format!("the canvas {name} did not open again: {}", error.message());
                    ctx.warn(&why, "close its tab and open it again");
                    continue;
                }
            };
            let changed = locked(&store).change(name, |it| {
                it.version += 1;
                it.data = Some(opened.data);
                it.is_live = opened.address.is_some();
            });
            if changed.is_ok() {
                self.changed(ctx);
            }
        }
    }
}

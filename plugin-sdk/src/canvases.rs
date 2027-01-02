//! Canvases: pages beside the conversation, and the apps that show them.
//!
//! One plugin keeps them and contributes [`SessionCanvases`]. The pages that the model wrote
//! are its own, and other plugins [offer](CanvasLink::offer) theirs.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::protocol::connection::{
    AllowCanvasSite, CallCanvas, CanvasCalled, CanvasData, CanvasDrawn, CanvasPage, CanvasSeen,
    Canvases, DrawCanvas, KeepDrawing, KeepForCanvas, LookAtCanvas, McpViews, ReadCanvas,
    SetCanvasIcon,
};
use crate::{Result, SessionCtx};

/// An app that shows canvases.
#[async_trait]
pub trait CanvasSurface: Send + Sync {
    /// Show one, and answer once it is drawn.
    async fn draw(&self, draw: DrawCanvas) -> Result<CanvasDrawn>;

    /// What the owner sees in one.
    async fn look(&self, look: LookAtCanvas) -> Result<CanvasSeen>;

    /// The canvases of the session are not what they were.
    fn changed(&self, canvases: &Canvases);

    /// The plugin of one has something new for its page.
    fn data(&self, data: &CanvasData);

    /// The owner pinned another view of an MCP server, or one of those shows something new.
    fn mcp_views(&self, _views: &McpViews) {}
}

/// The apps that show the canvases of this process's sessions, and the canvases that plugins
/// have, shared by whatever builds the plugins and whatever reaches the apps. Clones are the
/// same one, and a plugin finds it on its [`HostContext`](crate::HostContext).
///
/// It is serialized as whether one is offered, for the process that starts a host.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(from = "bool", into = "bool")]
pub struct CanvasLink(Arc<Mutex<Linked>>);

#[derive(Default)]
struct Linked {
    is_offered: bool,
    surfaces: Vec<(u64, Arc<dyn CanvasSurface>)>,
    offered: Vec<(String, Vec<Arc<dyn Canvas>>)>,
    last: u64,
}

/// Keeps an app there until it is dropped.
#[derive(Debug)]
#[must_use = "the app is gone as soon as this is dropped"]
pub struct CanvasesAttached {
    link: CanvasLink,
    id: u64,
}

impl CanvasLink {
    /// Whether an app that shows canvases is there, or is about to be.
    #[must_use]
    pub fn is_offered(&self) -> bool {
        self.lock().is_offered
    }

    /// Have canvases shown by `surface`.
    pub fn attach(&self, surface: Arc<dyn CanvasSurface>) -> CanvasesAttached {
        let mut linked = self.lock();
        linked.last += 1;
        let id = linked.last;
        linked.surfaces.push((id, surface));
        linked.is_offered = true;
        CanvasesAttached {
            link: self.clone(),
            id,
        }
    }

    /// The apps that are there, the last to come first.
    #[must_use]
    pub fn surfaces(&self) -> Vec<Arc<dyn CanvasSurface>> {
        let linked = self.lock();
        let all = linked.surfaces.iter().rev();
        all.map(|(_, surface)| Arc::clone(surface)).collect()
    }

    /// Have `canvases` be those of `plugin`, in place of what it had before.
    pub fn offer(&self, plugin: &str, canvases: Vec<Arc<dyn Canvas>>) {
        let offered = &mut self.lock().offered;
        match offered.iter_mut().find(|(id, _)| id == plugin) {
            Some((_, before)) => *before = canvases,
            None => offered.push((plugin.to_owned(), canvases)),
        }
    }

    /// The canvases that plugins have.
    #[must_use]
    pub fn offered(&self) -> Vec<Arc<dyn Canvas>> {
        let linked = self.lock();
        let all = linked.offered.iter().flat_map(|(_, canvases)| canvases);
        all.map(Arc::clone).collect()
    }

    fn lock(&self) -> MutexGuard<'_, Linked> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for CanvasesAttached {
    fn drop(&mut self) {
        let mut linked = self.link.lock();
        linked.surfaces.retain(|(id, _)| *id != self.id);
        linked.is_offered = !linked.surfaces.is_empty();
    }
}

impl From<bool> for CanvasLink {
    fn from(is_offered: bool) -> Self {
        let link = Self::default();
        link.lock().is_offered = is_offered;
        link
    }
}

impl From<CanvasLink> for bool {
    fn from(link: CanvasLink) -> Self {
        link.is_offered()
    }
}

impl PartialEq for CanvasLink {
    fn eq(&self, other: &Self) -> bool {
        // Not both locked at once, since they can be the same one.
        self.is_offered() == other.is_offered()
    }
}

impl Eq for CanvasLink {}

impl fmt::Debug for CanvasLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("CanvasLink")
            .field(&self.is_offered())
            .finish()
    }
}

/// What a plugin's canvas is called, and what the model can do with it.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct CanvasSpec {
    /// Lower-case letters, digits, and hyphens.
    pub name: String,
    pub title: String,
    /// One line on what it is for, for the owner and the model.
    pub about: String,
    /// The icon of its tab, by its name in <https://lucide.dev/icons>, such as `rocket`. The app has
    /// some three hundred of them, and its usual one for any other name.
    pub icon: Option<String>,
    /// The JSON Schema of what it can be opened with, which is an object.
    pub input: Map<String, Value>,
    pub actions: Vec<CanvasAction>,
}

/// Something that the page and the model can have a canvas do.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct CanvasAction {
    pub name: String,
    pub about: String,
    /// The JSON Schema of its input, which is an object.
    pub input: Map<String, Value>,
    /// Whether it changes nothing, so that the model's use of it is not asked about.
    pub reads: bool,
}

impl CanvasSpec {
    #[must_use]
    pub fn new(name: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            title: title.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_about => about: String,
        with_icon => icon: Option<String>,
        with_input => input: Map<String, Value>,
        with_actions => actions: Vec<CanvasAction>,
    );
}

impl CanvasAction {
    #[must_use]
    pub fn new(name: impl Into<String>, about: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            about: about.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_input => input: Map<String, Value>,
        with_reads => reads: bool,
    );
}

/// What came of opening a canvas.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct CanvasOpened {
    /// What its page is given to show.
    pub data: Value,
    /// Where a server of the plugin has the page, such as `http://127.0.0.1:4000/?team=web`. It
    /// has to be on this computer. The page then reaches that server and nothing else, and
    /// [`Canvas::page`] is not asked.
    pub address: Option<String>,
    /// What it is called from now on, in place of [`CanvasSpec::title`].
    pub title: Option<String>,
}

impl CanvasOpened {
    /// It shows `data` in the page that the plugin brought.
    #[must_use]
    pub fn with(data: Value) -> Self {
        Self {
            data,
            ..Self::default()
        }
    }

    /// Its page comes from `address`.
    #[must_use]
    pub fn at(address: impl Into<String>) -> Self {
        Self {
            address: Some(address.into()),
            ..Self::default()
        }
    }

    with_fields!(with_title => title: Option<String>);
}

/// A canvas that came with a plugin. Its page runs in a frame that reaches nothing but the
/// actions here, or nothing but the plugin's own server.
#[async_trait]
pub trait Canvas: Send + Sync {
    fn spec(&self) -> CanvasSpec;

    /// Its page, as one HTML file.
    async fn page(&self) -> Result<String>;

    /// It is opened with `input`, also when it is open already, and again with the same after a
    /// restart of the session or the plugin, when its page comes from a server.
    async fn open(&self, ctx: &SessionCtx, input: Value) -> Result<CanvasOpened>;

    /// Its page, or the model, runs `action`.
    async fn act(&self, ctx: &SessionCtx, action: &str, input: Value) -> Result<Value>;

    /// Its tab was closed, so nobody needs a server that it has.
    fn closed(&self, _ctx: &SessionCtx) {}
}

/// Keeps the canvases of sessions.
#[async_trait]
pub trait SessionCanvases: Send + Sync + 'static {
    /// Those of the session of `ctx`, and what plugins have.
    ///
    /// # Errors
    ///
    /// What was kept of them cannot be read.
    fn list(&self, ctx: &SessionCtx) -> Result<Canvases>;

    /// What one shows.
    ///
    /// # Errors
    ///
    /// There is none of that name, or not in that version.
    async fn read(&self, ctx: &SessionCtx, asked: ReadCanvas) -> Result<CanvasPage>;

    /// Keep what a page wants to have the next time.
    ///
    /// # Errors
    ///
    /// There is none of that name, or it is too much.
    fn keep(&self, ctx: &SessionCtx, kept: KeepForCanvas) -> Result<()>;

    /// Keep a diagram that was drawn for one.
    ///
    /// # Errors
    ///
    /// There is none of that name, or it is too much.
    fn keep_drawing(&self, ctx: &SessionCtx, kept: KeepDrawing) -> Result<()>;

    /// The owner gives one another icon, or takes theirs away.
    ///
    /// # Errors
    ///
    /// There is none of that name, or the icon has no name that could be one.
    fn set_icon(&self, ctx: &SessionCtx, asked: SetCanvasIcon) -> Result<()>;

    /// The owner lets one of the model's pages load from a site.
    ///
    /// # Errors
    ///
    /// There is no such page, that is no site, or the config denies it.
    fn allow(&self, ctx: &SessionCtx, asked: AllowCanvasSite) -> Result<()>;

    /// Its page runs an action.
    ///
    /// # Errors
    ///
    /// It has no such action, or the plugin could not do it.
    async fn call(&self, ctx: &SessionCtx, call: CallCanvas) -> Result<CanvasCalled>;

    /// Open the one of a plugin with `input`, or one that was closed.
    ///
    /// # Errors
    ///
    /// There is none of that name, or the plugin could not open it.
    async fn open(&self, ctx: &SessionCtx, name: &str, input: Value) -> Result<()>;

    /// Take away its tab.
    ///
    /// # Errors
    ///
    /// There is none of that name.
    fn close(&self, ctx: &SessionCtx, name: &str) -> Result<()>;

    /// The page of a plugin's canvas is to show `data`.
    ///
    /// # Errors
    ///
    /// It is not open.
    fn update(&self, ctx: &SessionCtx, name: &str, data: Value) -> Result<()>;

    /// The plugin of `names` started again. Those that were open and have their page from its
    /// server are opened once more, because that server is another one.
    async fn started_again(&self, ctx: &SessionCtx, names: &[String]);
}

crate::service::services!(dyn SessionCanvases => "what keeps canvases");

#[cfg(test)]
mod tests {
    use super::*;

    struct App;

    #[async_trait]
    impl CanvasSurface for App {
        async fn draw(&self, _: DrawCanvas) -> Result<CanvasDrawn> {
            Ok(CanvasDrawn::default())
        }

        async fn look(&self, _: LookAtCanvas) -> Result<CanvasSeen> {
            Ok(CanvasSeen::default())
        }

        fn changed(&self, _: &Canvases) {}

        fn data(&self, _: &CanvasData) {}
    }

    #[test]
    fn an_app_is_there_until_it_goes() {
        let link = CanvasLink::from(true);
        assert!(link.is_offered() && link.surfaces().is_empty());
        let first = link.clone().attach(Arc::new(App));
        let second = link.attach(Arc::new(App));
        assert_eq!(link.surfaces().len(), 2);
        drop(first);
        assert!(link.is_offered());
        drop(second);
        assert!(!link.is_offered());
        assert_eq!(serde_json::to_string(&link).unwrap(), "false");
    }
}

//! Widgets: small programs of the owner's that add something to the interface.
//!
//! One plugin runs them and contributes [`Widgets`], which the host asks what to show. It
//! starts them through a [`WidgetHost`], which the composition root implements.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;

use crate::protocol::{ShownWidget, WidgetAnswer, WidgetPage};
use crate::{ExecChild, Executor, Result, SessionHandle};

/// Runs the owner's widgets for the sessions that are on a screen.
#[async_trait]
pub trait Widgets: Send + Sync + 'static {
    /// What the widgets show in `session` now, in the order in which they were turned on.
    ///
    /// The host asks several times a second for as long as a person has the session open, and
    /// not otherwise, so this hands out what it holds. Being asked is also how the widgets
    /// learn that somebody looks.
    fn shown(&self, session: &Arc<dyn SessionHandle>) -> Vec<ShownWidget>;

    /// Tell `widget` that its button `id` was pressed.
    ///
    /// # Errors
    ///
    /// The widget is not on, or did not answer. The error says so for the person.
    async fn press(
        &self,
        session: Arc<dyn SessionHandle>,
        widget: &str,
        id: &str,
    ) -> Result<WidgetAnswer>;

    /// What is on the page of `widget` now.
    ///
    /// # Errors
    ///
    /// The widget is not on, or has no page.
    fn page(&self, session: &dyn SessionHandle, widget: &str) -> Result<WidgetPage>;
}

crate::service::services!(dyn Widgets => "what runs widgets");

/// What the plugin that runs widgets asks of its host.
#[async_trait]
pub trait WidgetHost: Send + Sync {
    /// Servo's own folder.
    fn servo_home(&self) -> Result<PathBuf>;

    /// Whether something here would hold a widget. Without it none runs.
    ///
    /// # Errors
    ///
    /// Why not, for the person.
    async fn holds(&self) -> Result<()>;

    /// Start the program of a widget in a sandbox of its own.
    ///
    /// # Errors
    ///
    /// Nothing would hold it here, or it could not be started. The error says why.
    async fn start(&self, run: WidgetRun) -> Result<WidgetChild>;

    /// What the sessions of this Servo home cost.
    async fn costs(&self) -> Result<WidgetCosts>;

    /// How many bytes of memory each of `pids` takes, together with everything it started. One
    /// that cannot be measured is left out.
    async fn memory(&self, pids: &[u32]) -> Vec<(u32, u64)>;
}

/// What starts for a widget.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct WidgetRun {
    /// The name of a program on the owner's `PATH`, or its whole path.
    pub program: String,
    pub args: Vec<String>,
    /// The folder with everything that is the widget's. `files` and `state` are in it.
    pub whole: PathBuf,
    /// The widget's files, which it can read and starts in.
    pub files: PathBuf,
    /// The only folder that it can write.
    pub state: PathBuf,
    /// Where the session works. It is empty when there is none, as for a widget that the owner
    /// looks at in an app.
    pub cwd: PathBuf,
    /// The project, when the widget may read it.
    pub project: Option<PathBuf>,
    /// What is below the project and stays closed.
    pub closed: Vec<PathBuf>,
    /// The hosts that it reaches over HTTPS.
    pub sites: Vec<String>,
}

impl WidgetRun {
    #[must_use]
    pub fn new(
        program: impl Into<String>,
        whole: impl Into<PathBuf>,
        files: impl Into<PathBuf>,
        state: impl Into<PathBuf>,
        cwd: impl Into<PathBuf>,
    ) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            whole: whole.into(),
            files: files.into(),
            state: state.into(),
            cwd: cwd.into(),
            project: None,
            closed: Vec::new(),
            sites: Vec::new(),
        }
    }

    with_fields!(
        with_args => args: Vec<String>,
        with_project => project: Option<PathBuf>,
        with_closed => closed: Vec<PathBuf>,
        with_sites => sites: Vec<String>,
    );
}

/// A widget that runs. Its input is open, and what it says on standard error comes apart.
#[non_exhaustive]
pub struct WidgetChild {
    pub child: Box<dyn ExecChild>,
    /// What holds it. It has to live for as long as the child does.
    pub executor: Arc<dyn Executor>,
}

impl WidgetChild {
    #[must_use]
    pub fn new(child: Box<dyn ExecChild>, executor: Arc<dyn Executor>) -> Self {
        Self { child, executor }
    }
}

impl fmt::Debug for WidgetChild {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WidgetChild")
            .field("process", &self.child.process_id())
            .finish_non_exhaustive()
    }
}

/// What all sessions together cost, in US dollars. A number is absent when the price of some
/// of it is not known.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct WidgetCosts {
    pub today: Option<f64>,
    /// Since Monday.
    pub week: Option<f64>,
    pub month: Option<f64>,
}

impl WidgetCosts {
    #[must_use]
    pub fn new(today: Option<f64>, week: Option<f64>, month: Option<f64>) -> Self {
        Self { today, week, month }
    }
}

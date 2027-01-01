//! Plugins that are programs of their own.
//!
//! The person names the folder of one with `--plugin`, or installs one in an Agent Plugin.
//! Servo starts its program once for a session and its agents, and makes of what the program
//! says the registrations that a built-in plugin makes. It runs with the rights of the person, outside the sandbox.

pub(crate) mod author;
mod calls;
mod canvases;
mod folder;
mod installed;
mod program;
mod providers;
mod sandboxes;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak, mpsc};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use servo_agent_plugin_sdk::protocol::plugins::{
    Ask, Done, FillPrompt, HAPPENED, Happened, JoinSession, Joined, JoinedSession, OfferedCommand,
    PROTOCOL, PROVIDER_TOLD, Pick, Picked, ProviderPart, RunSlashCommand, SetStatus, ShowPage,
    ShowText, Uses,
};
use servo_agent_plugin_sdk::{
    Canvas, CanvasLink, CommandActivity, Error, FrontendServices, Manifest, Page, PickItem, Plugin,
    PluginConfig, ProgramAttached, ProgramLink, PromptAdornment, PromptAdornmentEnv,
    PromptAdornmentSlot, PromptAdornmentSpan, PromptBlock, PromptContribution, PromptEnv,
    RegisteredHook, Registering, Registry, Result, ServiceHandle, SessionCanvases, SessionCtx,
    SessionEndAnswer, SessionEndHook, SessionEndInput, SessionHandle, SessionOps,
    SessionStartAnswer, SessionStartHook, SessionStartInput, Sha256Hex, SlashCommand,
    StatusContribution, TurnEndAnswer, TurnEndHook, TurnEndInput, TurnStartAnswer, TurnStartHook,
    TurnStartInput, UserMessageAnswer, UserMessageHook, UserMessageInput, display_safe,
};
use tokio::sync::mpsc as tasks;

use crate::args::Fail;
use crate::described::{hooks, tools};
use calls::Calls;
use folder::Folder;
use installed::Installed;
pub(crate) use installed::{Reading, installed_adds};
use program::{Running, Said};

/// How long a program has to say what it adds.
const TO_JOIN: Duration = Duration::from_secs(20);

/// How long one with sandboxes has to take them down once the session is over.
const TO_CLOSE: Duration = Duration::from_secs(20);

/// How often a program that ended is started again in one session.
const AGAIN_MOST: usize = 2;

/// Where in the prompt the text of a plugin is.
const PROMPT_ORDER: i32 = 300;

/// The plugins that the person named, by their folders. Every copy of this has the same ones,
/// so that the agents of a session share its programs.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(from = "Vec<PathBuf>", into = "Vec<PathBuf>")]
pub(crate) struct GivenPlugins(Arc<Given>);

#[derive(Default)]
struct Given {
    folders: Vec<PathBuf>,
    made: Mutex<Vec<Arc<dyn Plugin>>>,
    installed: Mutex<Installed>,
}

impl std::fmt::Debug for GivenPlugins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.folders.fmt(f)
    }
}

impl PartialEq for GivenPlugins {
    fn eq(&self, other: &Self) -> bool {
        self.0.folders == other.0.folders
    }
}

impl From<Vec<PathBuf>> for GivenPlugins {
    fn from(folders: Vec<PathBuf>) -> Self {
        Self(Arc::new(Given {
            folders,
            ..Given::default()
        }))
    }
}

impl From<GivenPlugins> for Vec<PathBuf> {
    fn from(plugins: GivenPlugins) -> Self {
        plugins.0.folders.clone()
    }
}

impl GivenPlugins {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.folders.is_empty()
    }

    /// Put them after the plugins in `all`, and after them those that are installed.
    pub(crate) fn add_to(
        &self,
        all: &mut Vec<Arc<dyn Plugin>>,
        reading: &Reading<'_>,
    ) -> Result<(), Fail> {
        let mut made = locked(&self.0.made);
        if made.is_empty() {
            let mut ids = ids_of(all);
            let mut plugins: Vec<Arc<dyn Plugin>> = Vec::new();
            for path in &self.0.folders {
                let folder = Folder::read(path)?;
                if !ids.insert(folder.id.clone()) {
                    return Err(Fail::new(
                        format!("there is a plugin named {} already", folder.id),
                        format!("give the one in {} another name", path.display()),
                    ));
                }
                plugins.push(Arc::new(Outside(Arc::new(Held::of(folder)))));
            }
            *made = plugins;
        }
        all.extend(made.iter().cloned());
        locked(&self.0.installed).add_to(all, reading);
        Ok(())
    }

    /// The plugins of a session after a reload, which had `linked`: those that are installed
    /// are the ones of now. They take the place of the ones before with
    /// [`settle`](Self::settle).
    pub(crate) fn again(
        &self,
        linked: Vec<Arc<dyn Plugin>>,
        reading: &Reading<'_>,
    ) -> Vec<Arc<dyn Plugin>> {
        locked(&self.0.installed).again(linked, reading)
    }

    /// The session goes by its reload.
    pub(crate) fn settle(&self) {
        locked(&self.0.installed).settle();
    }

    /// The values of the variables that the installed ones were given, which are secrets.
    pub(crate) fn granted(&self) -> Vec<String> {
        locked(&self.0.installed).granted()
    }
}

fn ids_of(plugins: &[Arc<dyn Plugin>]) -> BTreeSet<String> {
    let ids = plugins.iter().map(|it| it.manifest().id.into_owned());
    ids.collect()
}

fn locked<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Outside(Arc<Held>);

/// What one plugin is made of, from the first registration to the end of the session.
struct Held {
    folder: Folder,
    /// The way to its tools and hooks.
    link: ProgramLink,
    current: Mutex<Option<Current>>,
    /// What it added last, for what is registered while it does not run.
    joined: Mutex<Option<JoinSession>>,
    opened: Mutex<Option<Opened>>,
    status: Mutex<Option<String>>,
    /// Who shows what the slash command with this number says.
    slash: Mutex<HashMap<u64, tasks::UnboundedSender<Said>>>,
    /// Who waits for the answer of a model with this number.
    answers: Mutex<HashMap<u64, tasks::UnboundedSender<ProviderPart>>>,
    /// The sandboxes that there are, each by what it was asked for with.
    sandboxes: Mutex<Vec<sandboxes::Shared>>,
    /// The pages of its canvases by their names, as they were when it was started.
    pages: Mutex<BTreeMap<String, String>>,
    /// What keeps the canvases of the session.
    canvases: Mutex<Option<ServiceHandle<dyn SessionCanvases>>>,
    last: AtomicU64,
    /// The registration that the session goes by, 0 for its first.
    used: AtomicU64,
    /// Whether the session goes on without it.
    is_left_out: AtomicBool,
}

/// The program that runs now.
struct Current {
    number: u64,
    running: Arc<Running>,
    joined: JoinSession,
    pages: BTreeMap<String, String>,
    /// What `joinSession` waits for, until the session is open.
    join: Option<Value>,
    cwd: PathBuf,
    /// What its files were when it was started.
    digest: Option<Sha256Hex>,
    again: usize,
    /// Once it is the one that tools and hooks go to.
    attached: Option<ProgramAttached>,
}

/// The session that is open.
struct Opened {
    calls: Arc<Calls>,
    runtime: tokio::runtime::Handle,
}

impl Held {
    fn of(folder: Folder) -> Self {
        Self {
            link: ProgramLink::named(format!("the plugin {}", folder.id)),
            folder,
            current: Mutex::default(),
            joined: Mutex::default(),
            opened: Mutex::default(),
            status: Mutex::default(),
            slash: Mutex::default(),
            answers: Mutex::default(),
            sandboxes: Mutex::default(),
            pages: Mutex::default(),
            canvases: Mutex::default(),
            last: AtomicU64::new(0),
            used: AtomicU64::new(0),
            is_left_out: AtomicBool::new(false),
        }
    }

    fn id(&self) -> &str {
        &self.folder.id
    }

    fn fail(&self, why: impl std::fmt::Display) -> Error {
        Error::Other(format!("the plugin {} {why}", self.id()))
    }

    /// Start the program in `cwd`, which is to take the place of the one before, and wait until
    /// it said what it adds.
    fn start(self: &Arc<Self>, cwd: &Path, again: usize) -> Result<Current> {
        let command = self
            .folder
            .command(cwd)
            .map_err(crate::args::Fail::into_error)?;
        // With the SDK in place, and before it runs, so that a change while it starts counts.
        let digest = self.folder.digest();
        let number = self.last.fetch_add(1, Ordering::Relaxed) + 1;
        let (tell, joins) = mpsc::channel();
        let held: Weak<Self> = Arc::downgrade(self);
        let mut tell = Some(tell);
        let running = Running::start(self.id(), command, move |heard| match heard {
            Some(said) if said.method.as_deref() == Some(JoinSession::METHOD) => {
                if let Some(tell) = tell.take() {
                    let _ = tell.send(said);
                }
            }
            Some(said) => {
                if let Some(held) = held.upgrade() {
                    held.asked(number, said);
                }
            }
            None => {
                tell.take();
                if let Some(held) = held.upgrade() {
                    held.ended(number);
                }
            }
        })
        .map_err(|error| self.fail(format!("did not start: {error}")))?;
        let said = joins.recv_timeout(TO_JOIN).map_err(|_| {
            let over = running.over();
            over.map_or_else(
                || self.fail("did not call joinSession within 20 seconds"),
                |why| Error::Other(format!("{why} (before it called joinSession)")),
            )
        })?;
        let joined: JoinSession = calls::read(said.params)?;
        if joined.protocol != PROTOCOL {
            return Err(self.fail(format!(
                "speaks version {} of the plugin protocol, and this Servo speaks {PROTOCOL}",
                joined.protocol
            )));
        }
        if !joined.sandboxes.is_empty() {
            running.may_take(TO_CLOSE);
        }
        if let Some(why) = self.folder.beyond(&joined.adds()) {
            return Err(self.fail(why));
        }
        let pages = canvases::pages(&self.folder.path, &joined.canvases)?;
        Ok(Current {
            number,
            running,
            joined,
            pages,
            join: said.id,
            cwd: cwd.to_path_buf(),
            digest,
            again,
            attached: None,
        })
    }

    /// Go on with `current`, and end the one before.
    fn go_on_with(self: &Arc<Self>, mut current: Current) {
        let number = current.number;
        current.attached = Some(self.link.attach(Arc::clone(&current.running) as _));
        *locked(&self.joined) = Some(current.joined.clone());
        *locked(&self.pages) = std::mem::take(&mut current.pages);
        *locked(&self.status) = None;
        let running = Arc::clone(&current.running);
        let before = locked(&self.current).replace(current);
        drop(before);
        self.greet();
        // It can have ended before anybody listened.
        if running.over().is_some() {
            self.ended(number);
        }
    }

    /// The session of `ctx` is there. It can be used before its first turn, which is when it
    /// has its hooks called.
    fn open(&self, ctx: SessionCtx, servo_home: Option<&Path>, project: &Path) {
        {
            let mut opened = locked(&self.opened);
            if opened
                .as_ref()
                .is_some_and(|it| it.calls.ctx.session_id() == ctx.session_id())
            {
                return;
            }
            *opened = Some(Opened {
                calls: Arc::new(Calls {
                    plugin: self.id().to_owned(),
                    ctx,
                    servo_home: servo_home.map(Path::to_path_buf),
                    project: project.to_path_buf(),
                    commands: self.folder.withheld(Uses::Servo).is_none(),
                }),
                runtime: tokio::runtime::Handle::current(),
            });
        }
        self.greet();
    }

    /// Answer `joinSession` once there is a session.
    fn greet(&self) {
        let opened = locked(&self.opened);
        let Some(opened) = &*opened else { return };
        let mut current = locked(&self.current);
        let Some(current) = &mut *current else { return };
        let Some(id) = current.join.take() else {
            return;
        };
        let ctx = &opened.calls.ctx;
        let model = ctx.info().model;
        let model = model.map(|model| format!("{}/{}", model.provider, model.model));
        let cwd = ctx.cwd().to_string_lossy();
        let mut joined = Joined::default();
        joined.session = JoinedSession::new(ctx.session_id(), cwd, model);
        joined.servo = env!("CARGO_PKG_VERSION").to_owned();
        current.running.answer(&id, Ok(json!(joined)));
    }

    fn running(&self) -> Option<Arc<Running>> {
        let current = locked(&self.current);
        current.as_ref().map(|it| Arc::clone(&it.running))
    }

    fn runtime(&self) -> Option<tokio::runtime::Handle> {
        let opened = locked(&self.opened);
        opened.as_ref().map(|it| it.runtime.clone())
    }

    /// Another program has the canvases now, so what was open there is opened in it.
    fn canvases_again(&self) {
        let opened = locked(&self.opened);
        let keeps = locked(&self.canvases).clone().and_then(|it| it.get());
        let (Some(opened), Some(keeps)) = (&*opened, keeps) else {
            return;
        };
        let own = locked(&self.joined).clone().unwrap_or_default().canvases;
        let calls = Arc::clone(&opened.calls);
        opened.runtime.spawn(async move {
            canvases::again(&*keeps, &calls.ctx, own).await;
        });
    }

    fn tell(&self, happened: &Happened) {
        if let Some(running) = self.running() {
            running.tell(HAPPENED, &json!(happened));
        }
    }

    /// The program `number` asked for something.
    fn asked(self: &Arc<Self>, number: u64, said: Said) {
        let running = {
            let current = locked(&self.current);
            let current = current.as_ref().filter(|it| it.number == number);
            current.map(|it| Arc::clone(&it.running))
        };
        // One that is not there any more hears nothing.
        let Some(running) = running else { return };
        let id = said.id.clone().unwrap_or_default();
        let method = said.method.clone().unwrap_or_default();
        if method == PROVIDER_TOLD {
            return providers::told(self, said.params);
        }
        if let Some(why) = Uses::of(&method).and_then(|uses| self.folder.withheld(uses)) {
            return running.answer(&id, Err(Error::Invalid(why)));
        }
        if method == calls::STATUS {
            let set = calls::read::<SetStatus>(said.params);
            let set = set.map(|set| {
                let text = set.text.map(|text| display_safe(text.trim()).into_owned());
                *locked(&self.status) = text.filter(|text| !text.is_empty());
                json!(Done::default())
            });
            return running.answer(&id, set);
        }
        if let Some(call) = said.params.get("call").and_then(Value::as_u64) {
            let shows = locked(&self.slash).get(&call).cloned();
            let over = match shows {
                Some(shows) => shows.send(said).is_err(),
                None => true,
            };
            if over {
                let why = "the slash command that this belongs to is over";
                running.answer(&id, Err(Error::Invalid(why.to_owned())));
            }
            return;
        }
        let opened = locked(&self.opened);
        let Some(opened) = &*opened else {
            let why = "the session is not open";
            return running.answer(&id, Err(Error::Invalid(why.to_owned())));
        };
        let calls = Arc::clone(&opened.calls);
        if canvases::is_of_canvas(&method) {
            let held = Arc::clone(self);
            opened.runtime.spawn(async move {
                let own = locked(&held.joined).clone().unwrap_or_default().canvases;
                let keeps = locked(&held.canvases).clone().and_then(|it| it.get());
                let done = match keeps {
                    Some(it) => {
                        canvases::answer(&*it, &calls.ctx, &own, &method, said.params).await
                    }
                    None => Err(Error::Invalid(
                        "no app that shows canvases is open".to_owned(),
                    )),
                };
                running.answer(&id, done);
            });
            return;
        }
        opened.runtime.spawn(async move {
            running.answer(&id, calls.answer(&method, said.params).await);
        });
    }

    /// The program `number` is over. Start it again, unless it is not wanted any more.
    fn ended(self: &Arc<Self>, number: u64) {
        let ended = {
            let mut current = locked(&self.current);
            match current.as_ref().is_some_and(|it| it.number == number) {
                true => current.take(),
                false => None,
            }
        };
        let Some(ended) = ended else { return };
        *locked(&self.status) = None;
        let why = ended.running.over().unwrap_or_default();
        let is_open = locked(&self.opened).is_some();
        if !is_open {
            return;
        }
        // A command of the model may have written to its files, which the person has not seen.
        let is_same = ended.digest.is_some() && ended.digest == self.folder.digest();
        let why = if !is_same {
            match ended.digest {
                Some(_) => {
                    format!("{why}. Its files changed since, so Servo did not start it again")
                }
                None => format!("{why}. It has too many files to tell whether one changed"),
            }
        } else if ended.again >= AGAIN_MOST {
            format!("{why}. It has ended {} times", ended.again + 1)
        } else {
            match self.start(&ended.cwd, ended.again + 1) {
                Ok(started) if started.joined == ended.joined => {
                    self.go_on_with(started);
                    return self.canvases_again();
                }
                Ok(_) => format!("the plugin {} adds something else than before", self.id()),
                Err(error) => error.message().to_owned(),
            }
        };
        if let Some(opened) = &*locked(&self.opened) {
            let hint = "fix it and run /reload; until then its tools fail, and what it checks \
                        does not run";
            opened.calls.ctx.warn(&why, hint);
        }
    }
}

/// Whether the session of `ctx` is the one at the top.
fn is_top(ctx: &SessionCtx) -> bool {
    ctx.info().depth == 0
}

#[async_trait]
impl Plugin for Outside {
    fn manifest(&self) -> Manifest {
        let about = locked(&self.0.current)
            .as_ref()
            .map(|it| it.joined.about.clone())
            .filter(|about| !about.trim().is_empty());
        let about = about.unwrap_or_else(|| self.0.folder.about());
        let mut manifest = Manifest::new("", "", "").with_hook_timeout_s(hooks::TIMEOUT_S);
        manifest.id = self.0.folder.id.clone().into();
        manifest.version = self.0.folder.version.clone().into();
        manifest.description = about.into();
        manifest
    }

    fn can_be_left_out(&self) -> bool {
        self.0.folder.is_installed()
    }

    fn left_out(&self) {
        // With a session open, this was about a reload of it or an agent.
        if locked(&self.0.opened).is_none() {
            self.0.is_left_out.store(true, Ordering::Relaxed);
            locked(&self.0.joined).take();
            locked(&self.0.current).take();
        }
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;
        let host = config.host();
        let cwd = match host.cwd() {
            Some(cwd) => cwd.to_path_buf(),
            None => std::env::current_dir().map_err(|error| Error::Other(error.to_string()))?,
        };
        // The agents of the session are without it too.
        if self.0.is_left_out.load(Ordering::Relaxed)
            && host.extension() != Some(&Registering::Anew)
        {
            return Ok(());
        }
        // An agent of the session comes here too, and a reload says that it is one. Nothing but
        // a reload may start a program that ended while the session is open, because its files
        // can have changed.
        let goes_on = host.extension() != Some(&Registering::Anew);
        let is_there = locked(&self.0.current).is_some() || locked(&self.0.opened).is_some();
        let kept = locked(&self.0.joined).clone();
        let kept = kept.filter(|_| goes_on && is_there);
        self.0.is_left_out.store(false, Ordering::Relaxed);
        let joined = match kept {
            Some(joined) => joined,
            None => {
                let started = self.0.start(&cwd, 0)?;
                let joined = started.joined.clone();
                let is_open = locked(&self.0.opened).is_some();
                match is_open {
                    // A reload can still fail, and the session goes on as it was then.
                    true => {
                        let (held, next) = (Arc::clone(&self.0), Mutex::new(Some(started)));
                        registry.on_used(move || {
                            if let Some(started) = locked(&next).take() {
                                held.go_on_with(started);
                            }
                        });
                    }
                    false => self.0.go_on_with(started),
                }
                joined
            }
        };
        for tool in &joined.tools {
            let command = tools::ToolCommand::of_a_plugin(tool, self.0.link.clone())?;
            registry.command(Arc::new(command));
        }
        providers::register(registry, &self.0, &joined.providers)?;
        sandboxes::register(registry, &self.0, &joined.sandboxes)?;
        hooks::register(
            registry,
            &joined.hooks,
            &self.0.link,
            &format!("the plugin {}", self.0.id()),
        );
        if let Some(prompt) = joined.prompt.filter(|prompt| !prompt.trim().is_empty()) {
            registry.prompt(Arc::new(Prompt(prompt)));
        }
        registry.status(Arc::new(Status(Arc::clone(&self.0))));
        let number = self.0.last.fetch_add(1, Ordering::Relaxed) + 1;
        let held = Arc::clone(&self.0);
        registry.on_used(move || held.used.store(number, Ordering::Relaxed));
        let offer = {
            let boards = joined.canvases.iter().map(|offered| {
                Arc::new(canvases::Board {
                    held: Arc::downgrade(&self.0),
                    offered: offered.clone(),
                }) as Arc<dyn Canvas>
            });
            let boards: Vec<_> = boards.collect();
            let (held, keeps) = (Arc::clone(&self.0), host.service::<dyn SessionCanvases>());
            let link = host.extension::<CanvasLink>().cloned();
            move || {
                if let Some(link) = &link {
                    link.offer(held.id(), boards.clone());
                }
                *locked(&held.canvases) = Some(keeps.clone());
                let calls = locked(&held.opened)
                    .as_ref()
                    .map(|it| Arc::clone(&it.calls));
                if let (Some(calls), Some(link), Some(keeps)) = (calls, &link, keeps.get()) {
                    canvases::tell(&*keeps, &calls.ctx, link);
                }
                held.canvases_again();
            }
        };
        // The first registration is used by itself, and an agent's never is.
        if locked(&self.0.canvases).is_none() {
            offer();
        }
        registry.on_used(offer);
        let watch = Arc::new(Watch {
            held: Arc::clone(&self.0),
            number,
            servo_home: host.servo_home().map(Path::to_path_buf),
            project: host.project_root().unwrap_or(&cwd).to_path_buf(),
        });
        for command in &joined.commands {
            registry.slash_command(Arc::new(Slash {
                held: Arc::clone(&self.0),
                watch: Arc::clone(&watch),
                command: command.clone(),
            }));
        }
        registry.prompt_adornment(watch.clone());
        registry.hook_session_start(watch.clone());
        registry.hook_session_end(watch.clone());
        registry.hook_turn_start(watch.clone());
        registry.hook_user_message(watch.clone());
        registry.register(RegisteredHook::turn_end(self.0.id(), watch));
        Ok(())
    }
}

struct Prompt(String);

#[async_trait]
impl PromptContribution for Prompt {
    fn id(&self) -> &str {
        "prompt"
    }

    fn order(&self) -> i32 {
        PROMPT_ORDER
    }

    async fn render(&self, _env: &PromptEnv) -> Option<PromptBlock> {
        Some(PromptBlock::new(self.0.trim()))
    }
}

struct Status(Arc<Held>);

impl StatusContribution for Status {
    fn id(&self) -> &str {
        "status"
    }

    fn status(&self) -> Option<String> {
        locked(&self.0.status).clone()
    }
}

/// Tells the program what happens in the session.
struct Watch {
    held: Arc<Held>,
    /// Which registration this is of.
    number: u64,
    servo_home: Option<PathBuf>,
    project: PathBuf,
}

impl Watch {
    fn open(&self, ctx: SessionCtx) {
        self.held
            .open(ctx, self.servo_home.as_deref(), &self.project);
    }
}

/// It draws nothing, and only hears which session is shown.
impl PromptAdornment for Watch {
    fn id(&self) -> &str {
        "opening"
    }

    fn slot(&self) -> PromptAdornmentSlot {
        PromptAdornmentSlot::AboveRight
    }

    fn shown(&self, session: &dyn SessionOps) {
        if session.depth() == 0
            && let Some(ctx) = session.plugin_ctx(self.held.id())
        {
            self.open(ctx);
        }
    }

    fn render(&self, _env: &PromptAdornmentEnv<'_>) -> Option<Vec<PromptAdornmentSpan>> {
        None
    }
}

#[async_trait]
impl SessionStartHook for Watch {
    async fn call(
        &self,
        _input: SessionStartInput,
        ctx: &SessionCtx,
    ) -> Result<SessionStartAnswer> {
        if is_top(ctx) {
            self.open(ctx.clone());
        }
        Ok(SessionStartAnswer::Continue)
    }
}

#[async_trait]
impl SessionEndHook for Watch {
    async fn call(&self, _input: SessionEndInput, ctx: &SessionCtx) -> Result<SessionEndAnswer> {
        // A reload says this to the registration before, and the session goes on.
        if is_top(ctx) && self.number >= self.held.used.load(Ordering::Relaxed) {
            self.held.tell(&Happened::SessionEnded {});
            locked(&self.held.opened).take();
            locked(&self.held.current).take();
        }
        Ok(SessionEndAnswer::Continue)
    }
}

#[async_trait]
impl TurnStartHook for Watch {
    async fn call(&self, _input: TurnStartInput, ctx: &SessionCtx) -> Result<TurnStartAnswer> {
        if is_top(ctx) {
            // One that a reload brought has not heard of the session yet.
            self.open(ctx.clone());
            self.held.tell(&Happened::TurnStarted {});
        }
        Ok(TurnStartAnswer::Continue)
    }
}

#[async_trait]
impl TurnEndHook for Watch {
    async fn call(&self, input: TurnEndInput, ctx: &SessionCtx) -> Result<TurnEndAnswer> {
        if is_top(ctx) {
            let reason = match json!(input.reason) {
                Value::String(reason) => reason,
                other => other.to_string(),
            };
            self.held.tell(&Happened::TurnEnded { reason });
        }
        Ok(TurnEndAnswer::Continue)
    }
}

#[async_trait]
impl UserMessageHook for Watch {
    async fn call(&self, input: UserMessageInput, ctx: &SessionCtx) -> Result<UserMessageAnswer> {
        if is_top(ctx) && self.held.folder.withheld(Uses::Conversation).is_none() {
            self.held.tell(&Happened::Message { text: input.input });
        }
        Ok(UserMessageAnswer::unchanged())
    }
}

/// A slash command that runs in the program.
struct Slash {
    held: Arc<Held>,
    watch: Arc<Watch>,
    command: OfferedCommand,
}

/// Takes the way to a slash command away once it is over.
struct Shown<'a>(&'a Held, u64);

impl Drop for Shown<'_> {
    fn drop(&mut self) {
        locked(&self.0.slash).remove(&self.1);
    }
}

#[async_trait]
impl SlashCommand for Slash {
    fn name(&self) -> &str {
        &self.command.name
    }

    fn summary(&self) -> &str {
        &self.command.about
    }

    fn usage(&self) -> &str {
        self.command.usage.as_deref().unwrap_or_default()
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new(format!("Running {}", self.command.name))
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        if let Some(ctx) = session.plugin_ctx(self.held.id()) {
            self.watch.open(ctx);
        }
        let held = &*self.held;
        let running = held.running().ok_or_else(|| held.fail("is not running"))?;
        let call = held.last.fetch_add(1, Ordering::Relaxed) + 1;
        let (shows, mut asked) = tasks::unbounded_channel();
        locked(&held.slash).insert(call, shows);
        let _shown = Shown(held, call);
        let mut run = RunSlashCommand::default();
        run.call = call;
        run.name.clone_from(&self.command.name);
        args.trim().clone_into(&mut run.args);
        let mut ran = std::pin::pin!(running.call(&run));
        loop {
            tokio::select! {
                // What it said before it was done comes first.
                biased;
                Some(said) = asked.recv() => {
                    let id = said.id.clone().unwrap_or_default();
                    running.answer(&id, show(said, services).await);
                }
                ran = &mut ran => return ran.map(|_| ()),
            }
        }
    }
}

/// Do what a slash command asks of the surface that the person ran it in.
async fn show(said: Said, services: &dyn FrontendServices) -> Result<Value> {
    let done = json!(Done::default());
    match said.method.as_deref().unwrap_or_default() {
        ShowText::METHOD => {
            services.print(&display_safe(&calls::read::<ShowText>(said.params)?.text));
            Ok(done)
        }
        FillPrompt::METHOD => {
            services.fill_prompt(&calls::read::<FillPrompt>(said.params)?.text)?;
            Ok(done)
        }
        Pick::METHOD => {
            let pick = calls::read::<Pick>(said.params)?;
            let items = pick.items.into_iter().map(PickItem::from).collect();
            let mut picked = Picked::default();
            picked.index = services.pick(&pick.title, items).await?;
            Ok(json!(picked))
        }
        ShowPage::METHOD => {
            let page = calls::read::<ShowPage>(said.params)?;
            let (title, text) = (display_safe(&page.title), display_safe(&page.text));
            services.page(Page::text(title, text)).await?;
            Ok(done)
        }
        other => Err(Error::Invalid(format!("Servo has no {other}"))),
    }
}

#[cfg(test)]
mod tests;
